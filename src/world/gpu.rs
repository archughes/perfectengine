//! Thin helpers over WGPU: device selection and compact compute-kernel layouts.

use std::sync::{Arc, Mutex};

use wgpu::util::DeviceExt;

pub struct Gpu {
    pub adapter: wgpu::Adapter,
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    /// 64-bit atomic max on storage buffers: depth and identity in one pass.
    pub atomic64: bool,
    pub timestamps: bool,
    lost: Arc<Mutex<Option<String>>>,
}

impl Gpu {
    pub fn instance() -> wgpu::Instance {
        wgpu::Instance::new(&wgpu::InstanceDescriptor {
            backends: wgpu::Backends::VULKAN,
            ..Default::default()
        })
    }

    /// `allow_atomic64` exists so the 32-bit fallback can be exercised and
    /// compared on hardware that supports both.
    pub async fn new(
        instance: &wgpu::Instance,
        surface: Option<&wgpu::Surface<'_>>,
        allow_atomic64: bool,
    ) -> Result<Self, String> {
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                compatible_surface: surface,
                ..Default::default()
            })
            .await
            .map_err(|error| format!("No Vulkan adapter is available for the surfel world: {error}"))?;
        let wide = wgpu::Features::SHADER_INT64 | wgpu::Features::SHADER_INT64_ATOMIC_MIN_MAX;
        let atomic64 = allow_atomic64 && adapter.features().contains(wide);
        let timestamps = adapter.features().contains(wgpu::Features::TIMESTAMP_QUERY);
        let mut features = wgpu::Features::empty();
        if atomic64 {
            features |= wide;
        }
        if timestamps {
            features |= wgpu::Features::TIMESTAMP_QUERY;
        }
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("Surfel World Device"),
                required_features: features,
                required_limits: adapter.limits(),
                memory_hints: wgpu::MemoryHints::MemoryUsage,
                trace: wgpu::Trace::Off,
            })
            .await
            .map_err(|error| format!("Could not create the surfel world device: {error}"))?;
        // WGPU reports everything else by itself, but a loss only in here.
        let lost = Arc::new(Mutex::new(None));
        let shared = Arc::clone(&lost);
        device.set_device_lost_callback(move |reason, message| {
            if reason != wgpu::DeviceLostReason::Destroyed {
                let message = if message.is_empty() { format!("{reason:?}") } else { message };
                shared.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).get_or_insert(message);
            }
        });
        Ok(Self { adapter, device, queue, atomic64, timestamps, lost })
    }

    /// Why the driver gave up on this device, if it did.
    pub fn lost(&self) -> Option<String> {
        self.lost.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).clone()
    }

    /// Waits for all submitted work. False when the device is lost.
    pub fn finish(&self) -> bool {
        // WGPU panics when the device is lost while waiting.
        let waited = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.device.poll(wgpu::PollType::wait()).is_ok()
        }));
        waited.unwrap_or(false) && self.lost().is_none()
    }

    pub fn buffer(&self, label: &str, size: u64, usage: wgpu::BufferUsages) -> wgpu::Buffer {
        self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size: size.max(16),
            usage,
            mapped_at_creation: false,
        })
    }

    pub fn storage(&self, label: &str, contents: &[u8]) -> wgpu::Buffer {
        // Zero-length bindings are invalid; an empty scene still needs a buffer.
        let padded = [0u8; 48];
        self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some(label),
            contents: if contents.is_empty() { &padded } else { contents },
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        })
    }

    pub fn texture(
        &self,
        label: &str,
        size: [u32; 3],
        format: wgpu::TextureFormat,
        usage: wgpu::TextureUsages,
        contents: Option<&[u8]>,
    ) -> wgpu::TextureView {
        let descriptor = wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d {
                width: size[0],
                height: size[1],
                depth_or_array_layers: size[2],
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: if size[2] > 1 { wgpu::TextureDimension::D3 } else { wgpu::TextureDimension::D2 },
            format,
            usage,
            view_formats: &[],
        };
        let texture = match contents {
            Some(data) => self.device.create_texture_with_data(
                &self.queue,
                &descriptor,
                wgpu::util::TextureDataOrder::LayerMajor,
                data,
            ),
            None => self.device.create_texture(&descriptor),
        };
        texture.create_view(&Default::default())
    }

    pub fn layout(&self, label: &str, slots: &[Slot]) -> wgpu::BindGroupLayout {
        let entries: Vec<wgpu::BindGroupLayoutEntry> = slots
            .iter()
            .enumerate()
            .filter(|(_, slot)| !matches!(slot, Slot::Unused))
            .map(|(binding, slot)| wgpu::BindGroupLayoutEntry {
                binding: binding as u32,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: slot.binding_type(),
                count: None,
            })
            .collect();
        self.device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some(label),
            entries: &entries,
        })
    }

    pub fn bind(
        &self,
        label: &str,
        layout: &wgpu::BindGroupLayout,
        resources: &[(u32, wgpu::BindingResource<'_>)],
    ) -> wgpu::BindGroup {
        let entries: Vec<wgpu::BindGroupEntry> = resources
            .iter()
            .map(|(binding, resource)| wgpu::BindGroupEntry {
                binding: *binding,
                resource: resource.clone(),
            })
            .collect();
        self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(label),
            layout,
            entries: &entries,
        })
    }

    pub fn module(&self, label: &str, source: &str) -> wgpu::ShaderModule {
        let descriptor = wgpu::ShaderModuleDescriptor {
            label: Some(label),
            source: wgpu::ShaderSource::Wgsl(source.into()),
        };
        // SAFETY: every loop in these shaders ends. Counting its rounds, as WGPU
        // does otherwise to be sure of that, costs older GPUs a few percent.
        // Reads and writes stay checked.
        unsafe {
            self.device.create_shader_module_trusted(descriptor, wgpu::ShaderRuntimeChecks {
                bounds_checks: true,
                force_loop_bounding: false,
            })
        }
    }

    pub fn kernel(
        &self,
        module: &wgpu::ShaderModule,
        entry_point: &str,
        layouts: &[&wgpu::BindGroupLayout],
    ) -> wgpu::ComputePipeline {
        self.kernel_with(module, entry_point, layouts, &[])
    }

    /// A kernel with some of its `override` constants set.
    pub fn kernel_with(
        &self,
        module: &wgpu::ShaderModule,
        entry_point: &str,
        layouts: &[&wgpu::BindGroupLayout],
        constants: &[(&str, f64)],
    ) -> wgpu::ComputePipeline {
        let layout = self.device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some(entry_point),
            bind_group_layouts: layouts,
            push_constant_ranges: &[],
        });
        self.device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some(entry_point),
            layout: Some(&layout),
            module,
            entry_point: Some(entry_point),
            compilation_options: wgpu::PipelineCompilationOptions {
                constants,
                // Every workgroup variable here is written before it is read.
                zero_initialize_workgroup_memory: false,
                ..Default::default()
            },
            cache: None,
        })
    }
}

/// Binding kinds used by the world's kernels; the slot index is its position.
#[derive(Clone, Copy)]
pub enum Slot {
    /// Placeholder for a binding this kernel does not use.
    Unused,
    Uniform,
    DynamicUniform,
    Read,
    ReadWrite,
    Texture,
    /// 32-bit float texture, fetched but never filtered.
    RawTexture,
    HdrTarget,
    /// One 32-bit float per pixel, only written.
    DepthTarget,
    Sampler,
}

impl Slot {
    fn binding_type(self) -> wgpu::BindingType {
        let buffer = |ty, has_dynamic_offset| wgpu::BindingType::Buffer {
            ty,
            has_dynamic_offset,
            min_binding_size: None,
        };
        let texture = |filterable| wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        };
        let target = |format| wgpu::BindingType::StorageTexture {
            access: wgpu::StorageTextureAccess::WriteOnly,
            format,
            view_dimension: wgpu::TextureViewDimension::D2,
        };
        match self {
            Self::Unused => unreachable!("unused slots are filtered before layout creation"),
            Self::Uniform => buffer(wgpu::BufferBindingType::Uniform, false),
            Self::DynamicUniform => buffer(wgpu::BufferBindingType::Uniform, true),
            Self::Read => buffer(wgpu::BufferBindingType::Storage { read_only: true }, false),
            Self::ReadWrite => buffer(wgpu::BufferBindingType::Storage { read_only: false }, false),
            Self::Texture => texture(true),
            Self::RawTexture => texture(false),
            Self::HdrTarget => target(wgpu::TextureFormat::Rgba16Float),
            Self::DepthTarget => target(wgpu::TextureFormat::R32Float),
            Self::Sampler => wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
        }
    }
}
