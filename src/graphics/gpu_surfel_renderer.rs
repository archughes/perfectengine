use async_std::task;
use flume;
use sdl2::{
    pixels::PixelFormatEnum,
    render::{Canvas, Texture, TextureCreator},
    video::{Window, WindowContext},
};
use std::mem::size_of;
use std::time::Instant;
use wesl_core::include_wesl;
use wgpu::{Buffer, util::DeviceExt};

use crate::graphics::{
    hud::draw_hud,
    surfel_renderer::{
        MaterialRenderSurfel, RenderSurfel, ResolvedMaterialSurfel, SurfelVec3,
        resolve_material_surfel_records, resolve_material_surfels,
    },
};
use crate::types::{
    hud::HudState,
    light::Light,
    light::LightingModel,
    material::{Material, MaterialTable},
    pixel::Pixel,
    renderer::{Renderer, RendererDiagnostics},
    view_state::ViewState,
};

const WORKGROUP_SIZE: usize = 64;
const MAX_BATCH_WORKGROUPS: usize = 1024;
const GPU_SURFEL_STRIDE: usize = 96;
const TRANSFORMED_SURFEL_STRIDE: usize = 112;
const CLEAR_WORKGROUP_SIZE: u32 = 8;

#[repr(C, align(16))]
#[derive(Clone, Copy, Debug, Default)]
struct GpuSurfel {
    position_radius: [f32; 4],
    normal: [f32; 4],
    tangent: [f32; 4],
    bitangent: [f32; 4],
    color: [f32; 4],
    material_id: [u32; 4],
}

unsafe impl bytemuck::Zeroable for GpuSurfel {}
unsafe impl bytemuck::Pod for GpuSurfel {}

#[repr(C, align(16))]
#[derive(Clone, Copy, Debug, Default)]
struct SurfelUniforms {
    angle_x: f32,
    angle_y: f32,
    angle_z: f32,
    c_angle_x: f32,
    c_angle_y: f32,
    c_angle_z: f32,
    l_angle_x: f32,
    l_angle_y: f32,
    l_angle_z: f32,
    scale: f32,
    canvas_width: f32,
    canvas_height: f32,
    light_x: f32,
    light_y: f32,
    light_z: f32,
    intensity: f32,
    camera_x: f32,
    camera_y: f32,
    camera_z: f32,
    ref_x: f32,
    ref_y: f32,
    ref_z: f32,
    z_offset: f32,
    lighting_model: u32,
    _padding: [u32; 4],
}

unsafe impl bytemuck::Zeroable for SurfelUniforms {}
unsafe impl bytemuck::Pod for SurfelUniforms {}

#[repr(C, align(16))]
#[derive(Clone, Copy, Debug, Default)]
struct BatchParams {
    base_index: u32,
    _padding: [u32; 3],
}

unsafe impl bytemuck::Zeroable for BatchParams {}
unsafe impl bytemuck::Pod for BatchParams {}

#[repr(C, align(16))]
#[derive(Clone, Copy, Debug, Default)]
struct ClearParams {
    width: u32,
    height: u32,
    _padding: [u32; 2],
}

unsafe impl bytemuck::Zeroable for ClearParams {}
unsafe impl bytemuck::Pod for ClearParams {}

impl GpuSurfel {
    fn from_render_surfel(surfel: RenderSurfel) -> Option<Self> {
        Self::from_values(
            surfel.position,
            surfel.normal,
            surfel.radius,
            surfel.color,
            u32::MAX,
        )
    }

    fn from_resolved_material_surfel(
        surfel: ResolvedMaterialSurfel,
        materials: &MaterialTable,
    ) -> Option<Self> {
        let parameters = [
            surfel.base_color[0],
            surfel.base_color[1],
            surfel.base_color[2],
            surfel.opacity,
            surfel.roughness,
            surfel.metallic,
            surfel.specular,
        ];
        if !parameters
            .iter()
            .all(|value| value.is_finite() && (0.0..=1.0).contains(value))
        {
            return None;
        }
        let material_id = if materials.get(surfel.material_id).is_some() {
            surfel.material_id.0
        } else {
            0
        };
        Self::from_values(
            surfel.position,
            surfel.normal,
            surfel.radius,
            [
                surfel.base_color[0],
                surfel.base_color[1],
                surfel.base_color[2],
                surfel.opacity,
            ],
            material_id,
        )
    }

    fn from_values(
        position: SurfelVec3,
        source_normal: SurfelVec3,
        radius: f32,
        color: [f32; 4],
        material_id: u32,
    ) -> Option<Self> {
        if !position.x.is_finite()
            || !position.y.is_finite()
            || !position.z.is_finite()
            || !radius.is_finite()
            || radius <= 0.0
            || !color.iter().all(|value| value.is_finite())
        {
            return None;
        }

        let normal = source_normal.normalized()?;
        let helper = if normal.x.abs() < 0.8 {
            SurfelVec3::new(1.0, 0.0, 0.0)
        } else {
            SurfelVec3::new(0.0, 1.0, 0.0)
        };
        let tangent_unit = cross(normal, helper)?;
        let bitangent_unit = cross(normal, tangent_unit)?;
        let tangent = tangent_unit * radius;
        let bitangent = bitangent_unit * radius;

        Some(Self {
            position_radius: [position.x, position.y, position.z, radius],
            normal: [normal.x, normal.y, normal.z, 0.0],
            tangent: [tangent.x, tangent.y, tangent.z, 0.0],
            bitangent: [bitangent.x, bitangent.y, bitangent.z, 0.0],
            color,
            material_id: [material_id, 0, 0, 0],
        })
    }
}

fn cross(left: SurfelVec3, right: SurfelVec3) -> Option<SurfelVec3> {
    SurfelVec3::new(
        left.y * right.z - left.z * right.y,
        left.z * right.x - left.x * right.z,
        left.x * right.y - left.y * right.x,
    )
    .normalized()
}

struct SurfelPipelines {
    clear: wgpu::ComputePipeline,
    transform: wgpu::ComputePipeline,
    depth: wgpu::ComputePipeline,
    owner: wgpu::ComputePipeline,
    resolve: wgpu::ComputePipeline,
    transparent_depth: wgpu::ComputePipeline,
    transparent_owner: wgpu::ComputePipeline,
    transparent_resolve: wgpu::ComputePipeline,
}

struct FrameBuffers {
    depth: Buffer,
    owners: Buffer,
    transparency: Buffer,
    image: Buffer,
    staging: Buffer,
}

impl FrameBuffers {
    fn new(device: &wgpu::Device, pixel_count: usize) -> Self {
        let byte_count = (pixel_count * size_of::<u32>()) as u64;
        let storage_usage = wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST;
        Self {
            depth: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Surfel Depth Keys"),
                size: byte_count,
                usage: storage_usage,
                mapped_at_creation: false,
            }),
            owners: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Surfel Winning Indices"),
                size: byte_count,
                usage: storage_usage,
                mapped_at_creation: false,
            }),
            // Two u32 lanes per pixel: nearest translucent depth key, then owner index.
            transparency: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Surfel Transparency Depth and Owner"),
                size: byte_count * 2,
                usage: storage_usage,
                mapped_at_creation: false,
            }),
            image: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Surfel Output Image"),
                size: byte_count,
                usage: wgpu::BufferUsages::STORAGE
                    | wgpu::BufferUsages::COPY_DST
                    | wgpu::BufferUsages::COPY_SRC,
                mapped_at_creation: false,
            }),
            staging: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Surfel Readback"),
                size: byte_count,
                usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
        }
    }
}

struct SurfelBatch {
    input: Buffer,
    transformed: Buffer,
    params_buffer: Buffer,
    transform_bind_group: wgpu::BindGroup,
    depth_bind_group: wgpu::BindGroup,
    owner_bind_group: wgpu::BindGroup,
    resolve_bind_group: wgpu::BindGroup,
    transparent_depth_bind_group: wgpu::BindGroup,
    transparent_owner_bind_group: wgpu::BindGroup,
    transparent_resolve_bind_group: wgpu::BindGroup,
    surfel_count: usize,
}

const GPU_PROFILE_QUERY_COUNT: u32 = 16;

struct GpuTimestampProfiler {
    query_set: wgpu::QuerySet,
    resolve_buffer: Buffer,
    staging_buffer: Buffer,
    timestamp_period_ns: f32,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct GpuStageTimings {
    pub clear_ms: f64,
    pub transform_ms: f64,
    pub depth_ms: f64,
    pub owner_ms: f64,
    pub shade_ms: f64,
    pub transparent_depth_ms: f64,
    pub transparent_owner_ms: f64,
    pub transparent_resolve_ms: f64,
}

impl GpuTimestampProfiler {
    fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        let byte_count = GPU_PROFILE_QUERY_COUNT as u64 * size_of::<u64>() as u64;
        Self {
            query_set: device.create_query_set(&wgpu::QuerySetDescriptor {
                label: Some("Native Surfel Stage Timestamps"),
                count: GPU_PROFILE_QUERY_COUNT,
                ty: wgpu::QueryType::Timestamp,
            }),
            resolve_buffer: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Native Surfel Timestamp Resolve"),
                size: byte_count,
                usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
                mapped_at_creation: false,
            }),
            staging_buffer: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Native Surfel Timestamp Readback"),
                size: byte_count,
                usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            timestamp_period_ns: queue.get_timestamp_period(),
        }
    }
}

fn compute_pass_timestamp_writes(
    profiler: Option<&GpuTimestampProfiler>,
    beginning: Option<u32>,
    end: Option<u32>,
) -> Option<wgpu::ComputePassTimestampWrites<'_>> {
    profiler.and_then(|profiler| {
        if beginning.is_none() && end.is_none() {
            None
        } else {
            Some(wgpu::ComputePassTimestampWrites {
                query_set: &profiler.query_set,
                beginning_of_pass_write_index: beginning,
                end_of_pass_write_index: end,
            })
        }
    })
}

pub struct GpuSurfelFrameRenderer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipelines: SurfelPipelines,
    uniforms: Buffer,
    clear_params: Buffer,
    clear_bind_group: wgpu::BindGroup,
    frame_buffers: FrameBuffers,
    material_buffer: Buffer,
    surfels: Vec<GpuSurfel>,
    batches: Vec<SurfelBatch>,
    batch_capacity: usize,
    canvas_width: u32,
    canvas_height: u32,
    diagnostics: RendererDiagnostics,
    frame_bytes: Vec<u8>,
    timestamp_profiler: Option<GpuTimestampProfiler>,
    last_stage_timings: Option<GpuStageTimings>,
    group_batch_dispatches: bool,
    has_translucent_surfels: bool,
    lighting_model: LightingModel,
}

impl GpuSurfelFrameRenderer {
    pub async fn new(surfels: &[RenderSurfel], canvas_width: u32, canvas_height: u32) -> Self {
        Self::new_with_options(surfels, canvas_width, canvas_height, false, true).await
    }

    /// Fallible production constructor used by the application to select a CPU fallback.
    pub async fn try_new(
        surfels: &[RenderSurfel],
        canvas_width: u32,
        canvas_height: u32,
    ) -> Result<Self, String> {
        Self::try_new_with_options(surfels, canvas_width, canvas_height, false, true).await
    }

    pub async fn new_profiled(
        surfels: &[RenderSurfel],
        canvas_width: u32,
        canvas_height: u32,
    ) -> Self {
        Self::new_with_options(surfels, canvas_width, canvas_height, true, true).await
    }

    pub async fn new_profiled_per_batch(
        surfels: &[RenderSurfel],
        canvas_width: u32,
        canvas_height: u32,
    ) -> Self {
        Self::new_with_options(surfels, canvas_width, canvas_height, true, false).await
    }

    async fn new_with_options(
        surfels: &[RenderSurfel],
        canvas_width: u32,
        canvas_height: u32,
        enable_timestamp_profiling: bool,
        group_batch_dispatches: bool,
    ) -> Self {
        Self::try_new_with_options(
            surfels,
            canvas_width,
            canvas_height,
            enable_timestamp_profiling,
            group_batch_dispatches,
        )
        .await
        .unwrap_or_else(|error| panic!("{error}"))
    }

    async fn try_new_with_options(
        surfels: &[RenderSurfel],
        canvas_width: u32,
        canvas_height: u32,
        enable_timestamp_profiling: bool,
        group_batch_dispatches: bool,
    ) -> Result<Self, String> {
        if canvas_width == 0 || canvas_height == 0 {
            return Err("Native surfel renderer requires non-zero render dimensions.".to_string());
        }

        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
            backends: wgpu::Backends::VULKAN,
            ..Default::default()
        });
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                compatible_surface: None,
                ..Default::default()
            })
            .await
            .map_err(|error| {
                format!(
                    "No compatible Vulkan WGPU adapter is available for native surfels: {error}"
                )
            })?;

        let adapter_info = adapter.get_info();
        let timestamp_queries = adapter.features().contains(wgpu::Features::TIMESTAMP_QUERY);
        let (device, queue) = request_device(&adapter, enable_timestamp_profiling).await?;
        let timestamp_profiler = if enable_timestamp_profiling
            && device.features().contains(wgpu::Features::TIMESTAMP_QUERY)
        {
            Some(GpuTimestampProfiler::new(&device, &queue))
        } else {
            None
        };
        let limits = device.limits();

        if !framebuffer_fits_limits(
            canvas_width,
            canvas_height,
            limits.max_texture_dimension_2d,
            limits.max_storage_buffer_binding_size,
            limits.max_buffer_size,
        ) {
            return Err(format!(
                "Native surfel framebuffer {canvas_width}x{canvas_height} exceeds adapter texture/storage limits."
            ));
        }
        if !clear_dispatch_fits_limits(
            canvas_width,
            canvas_height,
            limits.max_compute_workgroups_per_dimension,
        ) {
            return Err(format!(
                "Native surfel framebuffer {canvas_width}x{canvas_height} exceeds adapter clear-dispatch limits."
            ));
        }

        let diagnostics = RendererDiagnostics {
            adapter_name: adapter_info.name,
            backend: format!("{:?}", adapter_info.backend),
            device_type: format!("{:?}", adapter_info.device_type),
            driver: adapter_info.driver,
            driver_info: adapter_info.driver_info,
            vendor_id: adapter_info.vendor,
            device_id: adapter_info.device,
            max_texture_dimension_2d: limits.max_texture_dimension_2d,
            max_storage_buffer_binding_size: limits.max_storage_buffer_binding_size,
            max_buffer_size: limits.max_buffer_size,
            max_compute_workgroups_per_dimension: limits.max_compute_workgroups_per_dimension,
            max_compute_workgroup_size_x: limits.max_compute_workgroup_size_x,
            max_compute_invocations_per_workgroup: limits.max_compute_invocations_per_workgroup,
            enabled_features: format!("{:?}", device.features()),
            adapter_supports_timestamp_queries: timestamp_queries,
        };

        if limits.max_compute_workgroup_size_x < WORKGROUP_SIZE as u32
            || limits.max_compute_workgroup_size_y < CLEAR_WORKGROUP_SIZE
            || limits.max_compute_invocations_per_workgroup < WORKGROUP_SIZE as u32
        {
            return Err(
                "Adapter does not support the native surfel renderer's compute workgroups."
                    .to_string(),
            );
        }
        if limits.max_storage_buffers_per_shader_stage < 4 {
            return Err(
                "Adapter does not support the native surfel pipeline's four storage bindings."
                    .to_string(),
            );
        }

        let batch_capacity = max_surfel_batch_size(
            limits.max_compute_workgroups_per_dimension,
            limits.max_storage_buffer_binding_size,
            limits.max_buffer_size,
        );
        if batch_capacity == 0 {
            return Err("Adapter cannot bind even one native GPU surfel.".to_string());
        }

        device.push_error_scope(wgpu::ErrorFilter::Validation);
        let pipelines = create_pipelines(&device);
        let frame_buffers =
            FrameBuffers::new(&device, canvas_width as usize * canvas_height as usize);
        let uniforms = create_uniform_buffer(&device);
        let clear_params = create_clear_params_buffer(&device, canvas_width, canvas_height, false);
        let default_materials = MaterialTable::new();
        let material_buffer = create_material_buffer(&device, &default_materials);
        let clear_bind_group =
            create_clear_bind_group(&device, &pipelines.clear, &frame_buffers, &clear_params);

        let mut renderer = Self {
            device,
            queue,
            pipelines,
            uniforms,
            clear_params,
            clear_bind_group,
            frame_buffers,
            material_buffer,
            surfels: Vec::new(),
            batches: Vec::new(),
            batch_capacity,
            canvas_width,
            canvas_height,
            diagnostics,
            frame_bytes: Vec::with_capacity(
                canvas_width as usize * canvas_height as usize * size_of::<u32>(),
            ),
            timestamp_profiler,
            last_stage_timings: None,
            group_batch_dispatches,
            has_translucent_surfels: false,
            lighting_model: LightingModel::Legacy,
        };
        renderer.set_surfels(surfels);
        if let Some(error) = renderer.device.pop_error_scope().await {
            return Err(format!(
                "Native surfel WGPU pipeline/resource validation failed: {error}"
            ));
        }
        Ok(renderer)
    }

    /// Replaces the frame's geometry with resolved material-aware surfels.
    /// The table is uploaded once and shared by both opaque and transparent
    /// resolve passes; per-surfel records carry only a stable u32 table index.
    pub fn replace_material_surfels(
        &mut self,
        surfels: &[ResolvedMaterialSurfel],
        materials: &MaterialTable,
    ) -> Result<(), String> {
        let material_bytes = materials
            .as_slice()
            .len()
            .checked_mul(size_of::<Material>())
            .ok_or_else(|| "Native surfel material table size overflowed.".to_string())?;
        let limits = self.device.limits();
        if material_bytes == 0
            || material_bytes > limits.max_storage_buffer_binding_size as usize
            || material_bytes as u64 > limits.max_buffer_size
        {
            return Err("Native surfel material table exceeds adapter storage limits.".to_string());
        }
        self.material_buffer = create_material_buffer(&self.device, materials);
        self.surfels = surfels
            .iter()
            .copied()
            .filter_map(|surfel| GpuSurfel::from_resolved_material_surfel(surfel, materials))
            .collect();
        assert!(
            self.surfels.len() <= u32::MAX as usize,
            "native GPU surfel index space exceeds u32"
        );
        self.has_translucent_surfels = self
            .surfels
            .iter()
            .any(|surfel| surfel.color[3] > 0.0 && surfel.color[3] < 1.0);
        self.write_clear_params();
        self.rebuild_batches();
        Ok(())
    }

    /// Constructs a native frame renderer directly from resolved material records.
    pub async fn try_new_materials(
        surfels: &[ResolvedMaterialSurfel],
        materials: &MaterialTable,
        canvas_width: u32,
        canvas_height: u32,
    ) -> Result<Self, String> {
        let mut renderer = Self::try_new(&[], canvas_width, canvas_height).await?;
        renderer.replace_material_surfels(surfels, materials)?;
        Ok(renderer)
    }

    /// Constructs a material-aware native frame renderer with GPU stage timestamps
    /// enabled when the selected adapter supports timestamp queries.
    pub async fn try_new_profiled_materials(
        surfels: &[ResolvedMaterialSurfel],
        materials: &MaterialTable,
        canvas_width: u32,
        canvas_height: u32,
    ) -> Result<Self, String> {
        let mut renderer =
            Self::try_new_with_options(&[], canvas_width, canvas_height, true, true).await?;
        renderer.replace_material_surfels(surfels, materials)?;
        Ok(renderer)
    }

    pub fn surfel_count(&self) -> usize {
        self.surfels.len()
    }

    pub fn batch_count(&self) -> usize {
        self.batches.len()
    }

    pub fn stage_timings(&self) -> Option<GpuStageTimings> {
        self.last_stage_timings
    }

    pub fn set_lighting_model(&mut self, model: LightingModel) {
        self.lighting_model = model;
    }

    pub fn diagnostics(&self) -> RendererDiagnostics {
        self.diagnostics.clone()
    }

    pub fn append_surfels(&mut self, surfels: &[RenderSurfel]) {
        let valid: Vec<GpuSurfel> = surfels
            .iter()
            .copied()
            .filter_map(GpuSurfel::from_render_surfel)
            .collect();
        assert!(
            self.surfels.len().saturating_add(valid.len()) <= u32::MAX as usize,
            "native GPU surfel index space exceeds u32"
        );
        if valid
            .iter()
            .any(|surfel| surfel.color[3] > 0.0 && surfel.color[3] < 1.0)
        {
            self.has_translucent_surfels = true;
            self.write_clear_params();
        }
        self.surfels.extend(valid);
        self.rebuild_batches();
    }

    pub fn render(&mut self, view_state: &ViewState, light: &Light) -> &[u8] {
        let light_valid = light.validate().is_ok();
        let camera_valid = view_state.camera_x.is_finite()
            && view_state.camera_y.is_finite()
            && view_state.camera_z.is_finite();
        let brdf_light_intensity = if light_valid && camera_valid {
            light.intensity
        } else {
            0.0
        };
        let uniforms = SurfelUniforms {
            angle_x: view_state.angle_x,
            angle_y: view_state.angle_y,
            angle_z: view_state.angle_z,
            c_angle_x: view_state.c_angle_x,
            c_angle_y: view_state.c_angle_y,
            c_angle_z: view_state.c_angle_z,
            l_angle_x: view_state.l_angle_x,
            l_angle_y: view_state.l_angle_y,
            l_angle_z: view_state.l_angle_z,
            scale: view_state.scale,
            canvas_width: self.canvas_width as f32,
            canvas_height: self.canvas_height as f32,
            light_x: if light_valid { light.x } else { 0.0 },
            light_y: if light_valid { light.y } else { 0.0 },
            light_z: if light_valid { light.z } else { 0.0 },
            intensity: brdf_light_intensity,
            camera_x: if view_state.camera_x.is_finite() {
                view_state.camera_x
            } else {
                0.0
            },
            camera_y: if view_state.camera_y.is_finite() {
                view_state.camera_y
            } else {
                0.0
            },
            camera_z: if view_state.camera_z.is_finite() {
                view_state.camera_z
            } else {
                0.0
            },
            ref_x: view_state.ref_x,
            ref_y: view_state.ref_y,
            ref_z: view_state.ref_z,
            z_offset: view_state.z_offset,
            lighting_model: self.lighting_model as u32,
            _padding: [0; 4],
        };
        self.queue
            .write_buffer(&self.uniforms, 0, bytemuck::cast_slice(&[uniforms]));

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("Native Surfel Frame Encoder"),
            });
        let profiler = self.timestamp_profiler.as_ref();

        // One pass per stage batches all surfel dispatches together. The prior
        // implementation opened a separate compute pass for every batch,
        // multiplying pass boundaries and command encoding work at high loads.
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("Clear Surfel Frame"),
                timestamp_writes: compute_pass_timestamp_writes(profiler, Some(0), Some(1)),
            });
            pass.set_pipeline(&self.pipelines.clear);
            pass.set_bind_group(0, &self.clear_bind_group, &[]);
            pass.dispatch_workgroups(
                self.canvas_width.div_ceil(CLEAR_WORKGROUP_SIZE),
                self.canvas_height.div_ceil(CLEAR_WORKGROUP_SIZE),
                1,
            );
        }

        if self.group_batch_dispatches || self.batches.is_empty() {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("Transform Native Surfels"),
                timestamp_writes: compute_pass_timestamp_writes(profiler, Some(2), Some(3)),
            });
            pass.set_pipeline(&self.pipelines.transform);
            for batch in &self.batches {
                pass.set_bind_group(0, &batch.transform_bind_group, &[]);
                pass.dispatch_workgroups(workgroups_for(batch.surfel_count), 1, 1);
            }
        } else {
            let batch_count = self.batches.len();
            for (index, batch) in self.batches.iter().enumerate() {
                let beginning = if index == 0 { Some(2) } else { None };
                let end = if index + 1 == batch_count {
                    Some(3)
                } else {
                    None
                };
                let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                    label: Some("Transform Native Surfels"),
                    timestamp_writes: compute_pass_timestamp_writes(profiler, beginning, end),
                });
                pass.set_pipeline(&self.pipelines.transform);
                pass.set_bind_group(0, &batch.transform_bind_group, &[]);
                pass.dispatch_workgroups(workgroups_for(batch.surfel_count), 1, 1);
            }
        }

        // Atomic max selects nearest depth independently of workgroup scheduling.
        if self.group_batch_dispatches || self.batches.is_empty() {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("Rasterize Native Surfel Depth"),
                timestamp_writes: compute_pass_timestamp_writes(profiler, Some(4), Some(5)),
            });
            pass.set_pipeline(&self.pipelines.depth);
            for batch in &self.batches {
                pass.set_bind_group(0, &batch.depth_bind_group, &[]);
                pass.dispatch_workgroups(workgroups_for(batch.surfel_count), 1, 1);
            }
        } else {
            let batch_count = self.batches.len();
            for (index, batch) in self.batches.iter().enumerate() {
                let beginning = if index == 0 { Some(4) } else { None };
                let end = if index + 1 == batch_count {
                    Some(5)
                } else {
                    None
                };
                let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                    label: Some("Rasterize Native Surfel Depth"),
                    timestamp_writes: compute_pass_timestamp_writes(profiler, beginning, end),
                });
                pass.set_pipeline(&self.pipelines.depth);
                pass.set_bind_group(0, &batch.depth_bind_group, &[]);
                pass.dispatch_workgroups(workgroups_for(batch.surfel_count), 1, 1);
            }
        }

        // Resolve equal-depth ties to the lowest stable global surfel index.
        if self.group_batch_dispatches || self.batches.is_empty() {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("Resolve Native Surfel Ownership"),
                timestamp_writes: compute_pass_timestamp_writes(profiler, Some(6), Some(7)),
            });
            pass.set_pipeline(&self.pipelines.owner);
            for batch in &self.batches {
                pass.set_bind_group(0, &batch.owner_bind_group, &[]);
                pass.dispatch_workgroups(workgroups_for(batch.surfel_count), 1, 1);
            }
        } else {
            let batch_count = self.batches.len();
            for (index, batch) in self.batches.iter().enumerate() {
                let beginning = if index == 0 { Some(6) } else { None };
                let end = if index + 1 == batch_count {
                    Some(7)
                } else {
                    None
                };
                let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                    label: Some("Resolve Native Surfel Ownership"),
                    timestamp_writes: compute_pass_timestamp_writes(profiler, beginning, end),
                });
                pass.set_pipeline(&self.pipelines.owner);
                pass.set_bind_group(0, &batch.owner_bind_group, &[]);
                pass.dispatch_workgroups(workgroups_for(batch.surfel_count), 1, 1);
            }
        }

        // Each pixel has exactly one winning global surfel index, so these
        // resolve writes are disjoint and do not require color atomics.
        if self.group_batch_dispatches || self.batches.is_empty() {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("Shade Native Surfel Pixels"),
                timestamp_writes: compute_pass_timestamp_writes(profiler, Some(8), Some(9)),
            });
            pass.set_pipeline(&self.pipelines.resolve);
            for batch in &self.batches {
                pass.set_bind_group(0, &batch.resolve_bind_group, &[]);
                pass.dispatch_workgroups(workgroups_for(batch.surfel_count), 1, 1);
            }
        } else {
            let batch_count = self.batches.len();
            for (index, batch) in self.batches.iter().enumerate() {
                let beginning = if index == 0 { Some(8) } else { None };
                let end = if index + 1 == batch_count {
                    Some(9)
                } else {
                    None
                };
                let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                    label: Some("Shade Native Surfel Pixels"),
                    timestamp_writes: compute_pass_timestamp_writes(profiler, beginning, end),
                });
                pass.set_pipeline(&self.pipelines.resolve);
                pass.set_bind_group(0, &batch.resolve_bind_group, &[]);
                pass.dispatch_workgroups(workgroups_for(batch.surfel_count), 1, 1);
            }
        }

        // Opaque-only production frames bypass the three transparency passes.
        // Profiled qualification records the empty stages so timestamp indices remain stable.
        if self.has_translucent_surfels || profiler.is_some() {
            // Find the nearest translucent surface in front of the nearest opaque surface.
            if self.group_batch_dispatches || self.batches.is_empty() {
                let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                    label: Some("Rasterize Native Transparent Depth"),
                    timestamp_writes: compute_pass_timestamp_writes(profiler, Some(10), Some(11)),
                });
                if self.has_translucent_surfels {
                    pass.set_pipeline(&self.pipelines.transparent_depth);
                    for batch in &self.batches {
                        pass.set_bind_group(0, &batch.transparent_depth_bind_group, &[]);
                        pass.dispatch_workgroups(workgroups_for(batch.surfel_count), 1, 1);
                    }
                }
            } else {
                let batch_count = self.batches.len();
                for (index, batch) in self.batches.iter().enumerate() {
                    let beginning = if index == 0 { Some(10) } else { None };
                    let end = if index + 1 == batch_count {
                        Some(11)
                    } else {
                        None
                    };
                    let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                        label: Some("Rasterize Native Transparent Depth"),
                        timestamp_writes: compute_pass_timestamp_writes(profiler, beginning, end),
                    });
                    if self.has_translucent_surfels {
                        pass.set_pipeline(&self.pipelines.transparent_depth);
                        pass.set_bind_group(0, &batch.transparent_depth_bind_group, &[]);
                        pass.dispatch_workgroups(workgroups_for(batch.surfel_count), 1, 1);
                    }
                }
            }

            // Resolve exact-depth transparent ties to the earliest global surfel index.
            if self.group_batch_dispatches || self.batches.is_empty() {
                let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                    label: Some("Resolve Native Transparent Ownership"),
                    timestamp_writes: compute_pass_timestamp_writes(profiler, Some(12), Some(13)),
                });
                if self.has_translucent_surfels {
                    pass.set_pipeline(&self.pipelines.transparent_owner);
                    for batch in &self.batches {
                        pass.set_bind_group(0, &batch.transparent_owner_bind_group, &[]);
                        pass.dispatch_workgroups(workgroups_for(batch.surfel_count), 1, 1);
                    }
                }
            } else {
                let batch_count = self.batches.len();
                for (index, batch) in self.batches.iter().enumerate() {
                    let beginning = if index == 0 { Some(12) } else { None };
                    let end = if index + 1 == batch_count {
                        Some(13)
                    } else {
                        None
                    };
                    let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                        label: Some("Resolve Native Transparent Ownership"),
                        timestamp_writes: compute_pass_timestamp_writes(profiler, beginning, end),
                    });
                    if self.has_translucent_surfels {
                        pass.set_pipeline(&self.pipelines.transparent_owner);
                        pass.set_bind_group(0, &batch.transparent_owner_bind_group, &[]);
                        pass.dispatch_workgroups(workgroups_for(batch.surfel_count), 1, 1);
                    }
                }
            }

            // Composite the selected single translucent layer over opaque/background pixels.
            if self.group_batch_dispatches || self.batches.is_empty() {
                let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                    label: Some("Blend Native Transparent Pixels"),
                    timestamp_writes: compute_pass_timestamp_writes(profiler, Some(14), Some(15)),
                });
                if self.has_translucent_surfels {
                    pass.set_pipeline(&self.pipelines.transparent_resolve);
                    for batch in &self.batches {
                        pass.set_bind_group(0, &batch.transparent_resolve_bind_group, &[]);
                        pass.dispatch_workgroups(workgroups_for(batch.surfel_count), 1, 1);
                    }
                }
            } else {
                let batch_count = self.batches.len();
                for (index, batch) in self.batches.iter().enumerate() {
                    let beginning = if index == 0 { Some(14) } else { None };
                    let end = if index + 1 == batch_count {
                        Some(15)
                    } else {
                        None
                    };
                    let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                        label: Some("Blend Native Transparent Pixels"),
                        timestamp_writes: compute_pass_timestamp_writes(profiler, beginning, end),
                    });
                    if self.has_translucent_surfels {
                        pass.set_pipeline(&self.pipelines.transparent_resolve);
                        pass.set_bind_group(0, &batch.transparent_resolve_bind_group, &[]);
                        pass.dispatch_workgroups(workgroups_for(batch.surfel_count), 1, 1);
                    }
                }
            }
        }

        if let Some(profiler) = profiler {
            encoder.resolve_query_set(
                &profiler.query_set,
                0..GPU_PROFILE_QUERY_COUNT,
                &profiler.resolve_buffer,
                0,
            );
            encoder.copy_buffer_to_buffer(
                &profiler.resolve_buffer,
                0,
                &profiler.staging_buffer,
                0,
                GPU_PROFILE_QUERY_COUNT as u64 * size_of::<u64>() as u64,
            );
        }

        let byte_count =
            (self.canvas_width as u64) * (self.canvas_height as u64) * size_of::<u32>() as u64;
        encoder.copy_buffer_to_buffer(
            &self.frame_buffers.image,
            0,
            &self.frame_buffers.staging,
            0,
            byte_count,
        );
        self.queue.submit(Some(encoder.finish()));

        let slice = self.frame_buffers.staging.slice(..);
        let (sender, receiver) = flume::bounded(1);
        slice.map_async(wgpu::MapMode::Read, move |result| {
            let _ = sender.send(result);
        });

        let timestamp_receiver = if let Some(profiler) = profiler {
            let timestamp_slice = profiler.staging_buffer.slice(..);
            let (timestamp_sender, timestamp_receiver) = flume::bounded(1);
            timestamp_slice.map_async(wgpu::MapMode::Read, move |result| {
                let _ = timestamp_sender.send(result);
            });
            Some(timestamp_receiver)
        } else {
            None
        };

        let _ = self.device.poll(wgpu::PollType::wait());
        match task::block_on(receiver.recv_async()) {
            Ok(Ok(())) => {
                let mapped = slice.get_mapped_range();
                self.frame_bytes.clear();
                self.frame_bytes
                    .extend_from_slice(bytemuck::cast_slice(&mapped));
                drop(mapped);
                self.frame_buffers.staging.unmap();
            }
            Ok(Err(error)) => panic!("Native surfel GPU readback failed: {error}"),
            Err(error) => panic!("Native surfel GPU readback callback failed: {error}"),
        }

        self.last_stage_timings = None;
        if let (Some(profiler), Some(timestamp_receiver)) = (profiler, timestamp_receiver) {
            match task::block_on(timestamp_receiver.recv_async()) {
                Ok(Ok(())) => {
                    let mapped = profiler.staging_buffer.slice(..).get_mapped_range();
                    let mut values = [0u64; GPU_PROFILE_QUERY_COUNT as usize];
                    for (index, value) in values.iter_mut().enumerate() {
                        let start = index * size_of::<u64>();
                        let mut bytes = [0u8; size_of::<u64>()];
                        bytes.copy_from_slice(&mapped[start..start + size_of::<u64>()]);
                        *value = u64::from_le_bytes(bytes);
                    }
                    let elapsed_ms = |start: usize| {
                        values[start + 1].wrapping_sub(values[start]) as f64
                            * profiler.timestamp_period_ns as f64
                            / 1_000_000.0
                    };
                    self.last_stage_timings = Some(GpuStageTimings {
                        clear_ms: elapsed_ms(0),
                        transform_ms: elapsed_ms(2),
                        depth_ms: elapsed_ms(4),
                        owner_ms: elapsed_ms(6),
                        shade_ms: elapsed_ms(8),
                        transparent_depth_ms: elapsed_ms(10),
                        transparent_owner_ms: elapsed_ms(12),
                        transparent_resolve_ms: elapsed_ms(14),
                    });
                    drop(mapped);
                    profiler.staging_buffer.unmap();
                }
                Ok(Err(error)) => panic!("Native surfel timestamp readback failed: {error}"),
                Err(error) => panic!("Native surfel timestamp callback failed: {error}"),
            }
        }
        &self.frame_bytes
    }

    pub fn resize(&mut self, width: u32, height: u32) -> bool {
        let limits = self.device.limits();
        if !framebuffer_fits_limits(
            width,
            height,
            limits.max_texture_dimension_2d,
            limits.max_storage_buffer_binding_size,
            limits.max_buffer_size,
        ) || !clear_dispatch_fits_limits(
            width,
            height,
            limits.max_compute_workgroups_per_dimension,
        ) {
            eprintln!(
                "Ignoring native surfel resize to {}x{}: exceeds adapter limits",
                width, height,
            );
            return false;
        }

        self.canvas_width = width;
        self.canvas_height = height;
        self.frame_buffers = FrameBuffers::new(&self.device, width as usize * height as usize);
        self.clear_params =
            create_clear_params_buffer(&self.device, width, height, self.has_translucent_surfels);
        self.clear_bind_group = create_clear_bind_group(
            &self.device,
            &self.pipelines.clear,
            &self.frame_buffers,
            &self.clear_params,
        );
        self.frame_bytes.clear();
        self.frame_bytes
            .reserve(width as usize * height as usize * size_of::<u32>());
        // Rebind the existing, immutable geometry buffers to the new frame buffers.
        // A window resize must not re-upload surfel records or rebuild tangent data.
        self.rebind_batches();
        true
    }

    pub fn replace_surfels(&mut self, surfels: &[RenderSurfel]) {
        self.set_surfels(surfels);
    }

    fn set_surfels(&mut self, surfels: &[RenderSurfel]) {
        self.surfels = surfels
            .iter()
            .copied()
            .filter_map(GpuSurfel::from_render_surfel)
            .collect();
        assert!(
            self.surfels.len() <= u32::MAX as usize,
            "native GPU surfel index space exceeds u32"
        );
        self.has_translucent_surfels = self
            .surfels
            .iter()
            .any(|surfel| surfel.color[3] > 0.0 && surfel.color[3] < 1.0);
        self.write_clear_params();
        self.rebuild_batches();
    }

    fn write_clear_params(&self) {
        let params = ClearParams {
            width: self.canvas_width,
            height: self.canvas_height,
            _padding: [if self.has_translucent_surfels { 1 } else { 0 }, 0],
        };
        self.queue
            .write_buffer(&self.clear_params, 0, bytemuck::cast_slice(&[params]));
    }

    fn rebuild_batches(&mut self) {
        self.batches = build_batches(
            &self.device,
            &self.pipelines,
            &self.uniforms,
            &self.frame_buffers,
            &self.surfels,
            &self.material_buffer,
            self.batch_capacity,
        );
    }

    fn rebind_batches(&mut self) {
        for batch in &mut self.batches {
            let (
                transform,
                depth,
                owner,
                resolve,
                transparent_depth,
                transparent_owner,
                transparent_resolve,
            ) = create_batch_bind_groups(
                &self.device,
                &self.pipelines,
                &self.uniforms,
                &self.frame_buffers,
                &batch.input,
                &batch.transformed,
                &batch.params_buffer,
                &self.material_buffer,
            );
            batch.transform_bind_group = transform;
            batch.depth_bind_group = depth;
            batch.owner_bind_group = owner;
            batch.resolve_bind_group = resolve;
            batch.transparent_depth_bind_group = transparent_depth;
            batch.transparent_owner_bind_group = transparent_owner;
            batch.transparent_resolve_bind_group = transparent_resolve;
        }
    }
}

pub struct GpuSurfelRenderer<'a> {
    frame: GpuSurfelFrameRenderer,
    canvas: Canvas<Window>,
    texture_creator: &'a TextureCreator<WindowContext>,
    texture: Texture<'a>,
    last_presentation_ms: f64,
    hud: HudState,
}

impl GpuSurfelRenderer<'_> {
    /// Replaces the scene using the shared material table on the native GPU path.
    pub fn replace_material_surfels(
        &mut self,
        surfels: &[ResolvedMaterialSurfel],
        materials: &MaterialTable,
    ) -> Result<(), String> {
        self.frame.replace_material_surfels(surfels, materials)
    }

    pub fn set_lighting_model(&mut self, model: LightingModel) {
        self.frame.set_lighting_model(model);
    }

    pub async fn new<'a>(
        canvas: Canvas<Window>,
        texture_creator: &'a TextureCreator<WindowContext>,
        surfels: &[RenderSurfel],
    ) -> GpuSurfelRenderer<'a> {
        match Self::try_new(canvas, texture_creator, surfels).await {
            Ok(renderer) => renderer,
            Err((_canvas, error)) => panic!("{error}"),
        }
    }

    /// Returns the original canvas on initialization failure so callers can
    /// construct a deterministic CPU fallback without losing the SDL window.
    pub async fn try_new<'a>(
        canvas: Canvas<Window>,
        texture_creator: &'a TextureCreator<WindowContext>,
        surfels: &[RenderSurfel],
    ) -> Result<GpuSurfelRenderer<'a>, (Canvas<Window>, String)> {
        let (width, height) = match canvas.output_size() {
            Ok(size) => size,
            Err(error) => {
                return Err((canvas, format!("Could not query SDL output size: {error}")));
            }
        };
        let frame = match GpuSurfelFrameRenderer::try_new(surfels, width, height).await {
            Ok(frame) => frame,
            Err(error) => return Err((canvas, error)),
        };
        let texture = match texture_creator.create_texture_streaming(
            PixelFormatEnum::RGBA8888,
            width,
            height,
        ) {
            Ok(texture) => texture,
            Err(error) => {
                return Err((
                    canvas,
                    format!("Could not create native surfel SDL texture: {error}"),
                ));
            }
        };
        Ok(GpuSurfelRenderer {
            frame,
            canvas,
            texture_creator,
            texture,
            last_presentation_ms: 0.0,
            hud: HudState::default(),
        })
    }
}

impl Renderer<'_> for GpuSurfelRenderer<'_> {
    fn set_lighting_model(&mut self, model: LightingModel) {
        self.frame.set_lighting_model(model);
    }

    fn load_material_surfels(
        &mut self,
        surfels: Vec<MaterialRenderSurfel>,
        materials: MaterialTable,
    ) {
        let resolved = resolve_material_surfel_records(surfels.iter().copied(), &materials);
        if let Err(error) = self.frame.replace_material_surfels(&resolved, &materials) {
            eprintln!(
                "Native GPU material upload failed; retaining legacy RGBA compatibility: {error}"
            );
            self.frame
                .append_surfels(&resolve_material_surfels(surfels, &materials));
        }
    }

    fn render(&mut self, view_state: &ViewState, light: &Light) {
        // Capture the pitch before borrowing the frame's readback slice.
        let pitch = self.frame.canvas_width as usize * 4;
        let bytes = self.frame.render(view_state, light);
        let presentation_started = Instant::now();
        self.texture
            .update(None, bytes, pitch)
            .expect("could not upload native surfel image to SDL texture");
        self.canvas.clear();
        self.canvas
            .copy(&self.texture, None, None)
            .expect("could not present native surfel texture");
        draw_hud(&mut self.canvas, &self.hud);
        self.canvas.present();
        self.last_presentation_ms = presentation_started.elapsed().as_secs_f64() * 1000.0;
    }

    fn load_pixels(&mut self, pixels: Vec<Pixel>) {
        let surfels: Vec<RenderSurfel> = pixels
            .into_iter()
            .map(|pixel| RenderSurfel {
                position: SurfelVec3::new(pixel.x, pixel.y, pixel.z),
                normal: SurfelVec3::new(0.0, 0.0, 1.0),
                radius: pixel.size_factor.abs().max(1.0e-4) * 0.5,
                color: [pixel.r, pixel.g, pixel.b, pixel.a],
            })
            .collect();
        self.frame.append_surfels(&surfels);
    }

    fn clear_scene(&mut self) {
        self.frame.replace_surfels(&[]);
    }

    fn load_surfels(&mut self, surfels: Vec<RenderSurfel>) {
        self.frame.append_surfels(&surfels);
    }

    fn set_hud(&mut self, hud: HudState) {
        self.hud = hud;
    }

    fn diagnostics(&self) -> Option<RendererDiagnostics> {
        Some(self.frame.diagnostics())
    }

    fn resize(&mut self, width: u32, height: u32) {
        if width == 0 || height == 0 {
            return;
        }
        let texture = match self.texture_creator.create_texture_streaming(
            PixelFormatEnum::RGBA8888,
            width,
            height,
        ) {
            Ok(texture) => texture,
            Err(error) => {
                eprintln!(
                    "Ignoring resize to {}x{}: SDL texture creation failed: {error}",
                    width, height
                );
                return;
            }
        };
        if self.frame.resize(width, height) {
            self.texture = texture;
        } else {
            eprintln!(
                "Ignoring resize to {}x{}: exceeds native surfel adapter limits; retaining the previous framebuffer.",
                width, height,
            );
        }
    }

    fn readback_rgba(&self) -> Option<&[u8]> {
        Some(&self.frame.frame_bytes)
    }

    fn last_presentation_time_ms(&self) -> Option<f64> {
        Some(self.last_presentation_ms)
    }
}

fn create_pipelines(device: &wgpu::Device) -> SurfelPipelines {
    let clear_module = create_shader_module(
        "Native Surfel Clear Shader",
        device,
        include_wesl!("surfel_clear_shader"),
    );
    let transform_module = create_shader_module(
        "Native Surfel Transform Shader",
        device,
        include_wesl!("surfel_transform_shader"),
    );
    let raster_module = create_shader_module(
        "Native Surfel Raster Shader",
        device,
        include_wesl!("surfel_raster_shader"),
    );
    let resolve_module = create_shader_module(
        "Native Surfel Resolve Shader",
        device,
        include_wesl!("surfel_resolve_shader"),
    );
    let transparent_resolve_module = create_shader_module(
        "Native Surfel Transparency Resolve Shader",
        device,
        include_wesl!("surfel_transparency_resolve_shader"),
    );

    SurfelPipelines {
        clear: create_pipeline(
            device,
            "Native Surfel Clear Pipeline",
            &clear_module,
            "main",
        ),
        transform: create_pipeline(
            device,
            "Native Surfel Transform Pipeline",
            &transform_module,
            "main",
        ),
        depth: create_pipeline(
            device,
            "Native Surfel Depth Pipeline",
            &raster_module,
            "depth_main",
        ),
        owner: create_pipeline(
            device,
            "Native Surfel Owner Pipeline",
            &raster_module,
            "owner_main",
        ),
        resolve: create_pipeline(
            device,
            "Native Surfel Resolve Pipeline",
            &resolve_module,
            "main",
        ),
        transparent_depth: create_pipeline(
            device,
            "Native Surfel Transparent Depth Pipeline",
            &raster_module,
            "transparent_depth_main",
        ),
        transparent_owner: create_pipeline(
            device,
            "Native Surfel Transparent Owner Pipeline",
            &raster_module,
            "transparent_owner_main",
        ),
        transparent_resolve: create_pipeline(
            device,
            "Native Surfel Transparent Resolve Pipeline",
            &transparent_resolve_module,
            "main",
        ),
    }
}

fn create_pipeline(
    device: &wgpu::Device,
    label: &str,
    module: &wgpu::ShaderModule,
    entry_point: &str,
) -> wgpu::ComputePipeline {
    device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some(label),
        layout: None,
        module,
        entry_point: Some(entry_point),
        compilation_options: Default::default(),
        cache: None,
    })
}

fn create_shader_module(label: &str, device: &wgpu::Device, source: &str) -> wgpu::ShaderModule {
    device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(label),
        source: wgpu::ShaderSource::Wgsl(source.into()),
    })
}

fn create_uniform_buffer(device: &wgpu::Device) -> Buffer {
    let zeroed = SurfelUniforms {
        angle_x: 0.0,
        angle_y: 0.0,
        angle_z: 0.0,
        c_angle_x: 0.0,
        c_angle_y: 0.0,
        c_angle_z: 0.0,
        l_angle_x: 0.0,
        l_angle_y: 0.0,
        l_angle_z: 0.0,
        scale: 1.0,
        canvas_width: 1.0,
        canvas_height: 1.0,
        light_x: 0.0,
        light_y: 0.0,
        light_z: 1.0,
        intensity: 1.0,
        camera_x: 0.0,
        camera_y: 0.0,
        camera_z: 1.0,
        ref_x: 0.0,
        ref_y: 0.0,
        ref_z: 0.0,
        z_offset: 0.0,
        lighting_model: LightingModel::Legacy as u32,
        _padding: [0; 4],
    };
    device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("Native Surfel Uniforms"),
        contents: bytemuck::cast_slice(&[zeroed]),
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
    })
}

fn create_material_buffer(device: &wgpu::Device, materials: &MaterialTable) -> Buffer {
    device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("Native Surfel Material Table"),
        contents: bytemuck::cast_slice(materials.as_slice()),
        usage: wgpu::BufferUsages::STORAGE,
    })
}

fn create_clear_params_buffer(
    device: &wgpu::Device,
    width: u32,
    height: u32,
    has_translucent_surfels: bool,
) -> Buffer {
    let params = ClearParams {
        width,
        height,
        _padding: [if has_translucent_surfels { 1 } else { 0 }, 0],
    };
    device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("Native Surfel Clear Parameters"),
        contents: bytemuck::cast_slice(&[params]),
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
    })
}

fn create_clear_bind_group(
    device: &wgpu::Device,
    pipeline: &wgpu::ComputePipeline,
    buffers: &FrameBuffers,
    params: &Buffer,
) -> wgpu::BindGroup {
    let layout = pipeline.get_bind_group_layout(0);
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("Native Surfel Clear Bind Group"),
        layout: &layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: buffers.depth.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: buffers.owners.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: buffers.image.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: params.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: buffers.transparency.as_entire_binding(),
            },
        ],
    })
}

fn create_batch_bind_groups(
    device: &wgpu::Device,
    pipelines: &SurfelPipelines,
    uniforms: &Buffer,
    frame_buffers: &FrameBuffers,
    input: &Buffer,
    transformed: &Buffer,
    params_buffer: &Buffer,
    material_buffer: &Buffer,
) -> (
    wgpu::BindGroup,
    wgpu::BindGroup,
    wgpu::BindGroup,
    wgpu::BindGroup,
    wgpu::BindGroup,
    wgpu::BindGroup,
    wgpu::BindGroup,
) {
    let transform_layout = pipelines.transform.get_bind_group_layout(0);
    let transform_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("Native Surfel Transform Bind Group"),
        layout: &transform_layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: uniforms.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: input.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: transformed.as_entire_binding(),
            },
        ],
    });

    let make_raster_group = |label: &'static str, pipeline: &wgpu::ComputePipeline| {
        let layout = pipeline.get_bind_group_layout(0);
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(label),
            layout: &layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniforms.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: transformed.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: frame_buffers.depth.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: frame_buffers.owners.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: params_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: frame_buffers.transparency.as_entire_binding(),
                },
            ],
        })
    };
    let depth_bind_group = make_raster_group("Native Surfel Depth Bind Group", &pipelines.depth);
    let owner_bind_group = make_raster_group("Native Surfel Owner Bind Group", &pipelines.owner);
    let transparent_depth_bind_group = make_raster_group(
        "Native Surfel Transparent Depth Bind Group",
        &pipelines.transparent_depth,
    );
    let transparent_owner_bind_group = make_raster_group(
        "Native Surfel Transparent Owner Bind Group",
        &pipelines.transparent_owner,
    );

    let resolve_layout = pipelines.resolve.get_bind_group_layout(0);
    let resolve_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("Native Surfel Resolve Bind Group"),
        layout: &resolve_layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: uniforms.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: transformed.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: frame_buffers.owners.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: frame_buffers.image.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: params_buffer.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 5,
                resource: material_buffer.as_entire_binding(),
            },
        ],
    });

    let transparent_resolve_layout = pipelines.transparent_resolve.get_bind_group_layout(0);
    let transparent_resolve_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("Native Surfel Transparent Resolve Bind Group"),
        layout: &transparent_resolve_layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: uniforms.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: transformed.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: frame_buffers.transparency.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: frame_buffers.image.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: params_buffer.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 5,
                resource: material_buffer.as_entire_binding(),
            },
        ],
    });

    (
        transform_bind_group,
        depth_bind_group,
        owner_bind_group,
        resolve_bind_group,
        transparent_depth_bind_group,
        transparent_owner_bind_group,
        transparent_resolve_bind_group,
    )
}

fn build_batches(
    device: &wgpu::Device,
    pipelines: &SurfelPipelines,
    uniforms: &Buffer,
    frame_buffers: &FrameBuffers,
    surfels: &[GpuSurfel],
    material_buffer: &Buffer,
    batch_capacity: usize,
) -> Vec<SurfelBatch> {
    assert!(
        batch_capacity > 0,
        "native surfel batch capacity must be non-zero"
    );
    assert!(
        surfels.len() <= u32::MAX as usize,
        "native GPU surfel index space exceeds u32"
    );
    let mut batches = Vec::with_capacity(surfels.len().div_ceil(batch_capacity));
    for (batch_number, chunk) in surfels.chunks(batch_capacity).enumerate() {
        let base_index = batch_number * batch_capacity;
        let input = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Native GPU Surfel Records"),
            contents: bytemuck::cast_slice(chunk),
            usage: wgpu::BufferUsages::STORAGE,
        });
        let transformed = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Native GPU Transformed Surfels"),
            size: (chunk.len() * TRANSFORMED_SURFEL_STRIDE) as u64,
            usage: wgpu::BufferUsages::STORAGE,
            mapped_at_creation: false,
        });
        let params = BatchParams {
            base_index: base_index as u32,
            _padding: [0; 3],
        };
        let params_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Native GPU Surfel Batch Parameters"),
            contents: bytemuck::cast_slice(&[params]),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let (
            transform_bind_group,
            depth_bind_group,
            owner_bind_group,
            resolve_bind_group,
            transparent_depth_bind_group,
            transparent_owner_bind_group,
            transparent_resolve_bind_group,
        ) = create_batch_bind_groups(
            device,
            pipelines,
            uniforms,
            frame_buffers,
            &input,
            &transformed,
            &params_buffer,
            material_buffer,
        );

        batches.push(SurfelBatch {
            input,
            transformed,
            params_buffer,
            transform_bind_group,
            depth_bind_group,
            owner_bind_group,
            resolve_bind_group,
            transparent_depth_bind_group,
            transparent_owner_bind_group,
            transparent_resolve_bind_group,
            surfel_count: chunk.len(),
        });
    }
    batches
}

fn max_surfel_batch_size(
    max_workgroups_per_dimension: u32,
    max_storage_buffer_binding_size: u32,
    max_buffer_size: u64,
) -> usize {
    let workgroup_capacity =
        max_workgroups_per_dimension.min(MAX_BATCH_WORKGROUPS as u32) as usize * WORKGROUP_SIZE;
    let binding_bytes = (max_storage_buffer_binding_size as u64).min(max_buffer_size);
    let bytes_per_surfel = GPU_SURFEL_STRIDE.max(TRANSFORMED_SURFEL_STRIDE) as u64;
    let storage_capacity = (binding_bytes / bytes_per_surfel) as usize;
    workgroup_capacity.min(storage_capacity)
}

fn workgroups_for(surfel_count: usize) -> u32 {
    surfel_count.div_ceil(WORKGROUP_SIZE) as u32
}

fn clear_dispatch_fits_limits(width: u32, height: u32, max_workgroups: u32) -> bool {
    width > 0
        && height > 0
        && width.div_ceil(CLEAR_WORKGROUP_SIZE) <= max_workgroups
        && height.div_ceil(CLEAR_WORKGROUP_SIZE) <= max_workgroups
}

#[cfg(test)]
fn ordered_depth_key(value: f32) -> u32 {
    let bits = if value == 0.0 { 0 } else { value.to_bits() };
    if (bits & 0x8000_0000) != 0 {
        !bits
    } else {
        bits ^ 0x8000_0000
    }
}

fn framebuffer_fits_limits(
    width: u32,
    height: u32,
    max_texture_dimension_2d: u32,
    max_storage_buffer_binding_size: u32,
    max_buffer_size: u64,
) -> bool {
    if width == 0
        || height == 0
        || width > max_texture_dimension_2d
        || height > max_texture_dimension_2d
    {
        return false;
    }
    let Some(bytes) = (width as u64)
        .checked_mul(height as u64)
        .and_then(|pixels| pixels.checked_mul(size_of::<u32>() as u64))
    else {
        return false;
    };
    let Some(transparency_bytes) = bytes.checked_mul(2) else {
        return false;
    };
    bytes <= max_storage_buffer_binding_size as u64
        && bytes <= max_buffer_size
        && transparency_bytes <= max_storage_buffer_binding_size as u64
        && transparency_bytes <= max_buffer_size
}

async fn request_device(
    adapter: &wgpu::Adapter,
    enable_timestamp_profiling: bool,
) -> Result<(wgpu::Device, wgpu::Queue), String> {
    // Timestamp queries are enabled only for explicitly profiled benchmark runs.
    // The application path keeps the production device feature set minimal.
    let required_limits = adapter.limits();
    let required_features = if enable_timestamp_profiling
        && adapter.features().contains(wgpu::Features::TIMESTAMP_QUERY)
    {
        wgpu::Features::TIMESTAMP_QUERY
    } else {
        wgpu::Features::default()
    };
    adapter
        .request_device(&wgpu::DeviceDescriptor {
            label: Some("Native Oriented-Surfel Device"),
            required_features,
            required_limits,
            memory_hints: wgpu::MemoryHints::Performance,
            trace: wgpu::Trace::Off,
        })
        .await
        .map_err(|error| format!("Could not create the native surfel WGPU device: {error}"))
}

#[cfg(test)]
mod tests {
    use super::{
        BatchParams, ClearParams, GPU_SURFEL_STRIDE, GpuSurfel, MAX_BATCH_WORKGROUPS,
        SurfelUniforms, TRANSFORMED_SURFEL_STRIDE, WORKGROUP_SIZE, clear_dispatch_fits_limits,
        framebuffer_fits_limits, max_surfel_batch_size, ordered_depth_key, workgroups_for,
    };
    use crate::graphics::surfel_renderer::{RenderSurfel, ResolvedMaterialSurfel, SurfelVec3};
    use crate::types::{
        light::LightingModel,
        material::{Material, MaterialId, MaterialTable},
    };
    use std::mem::{align_of, offset_of, size_of};

    #[test]
    fn gpu_surfel_layout_matches_material_id_vec4_layout() {
        assert_eq!(size_of::<GpuSurfel>(), GPU_SURFEL_STRIDE);
        assert_eq!(align_of::<GpuSurfel>(), 16);
        assert_eq!(offset_of!(GpuSurfel, position_radius), 0);
        assert_eq!(offset_of!(GpuSurfel, normal), 16);
        assert_eq!(offset_of!(GpuSurfel, tangent), 32);
        assert_eq!(offset_of!(GpuSurfel, bitangent), 48);
        assert_eq!(offset_of!(GpuSurfel, color), 64);
        assert_eq!(offset_of!(GpuSurfel, material_id), 80);
        assert_eq!(size_of::<BatchParams>(), 16);
        assert_eq!(offset_of!(BatchParams, base_index), 0);
        assert_eq!(offset_of!(BatchParams, _padding), 4);
        assert_eq!(size_of::<ClearParams>(), 16);
        assert_eq!(offset_of!(ClearParams, width), 0);
        assert_eq!(offset_of!(ClearParams, height), 4);
        assert_eq!(offset_of!(ClearParams, _padding), 8);
        assert_eq!(TRANSFORMED_SURFEL_STRIDE, 7 * 16);
        assert_eq!(TRANSFORMED_SURFEL_STRIDE % 16, 0);
        assert_eq!(
            size_of::<crate::types::uniforms::Uniforms>(),
            23 * size_of::<f32>()
        );
        assert_eq!(
            offset_of!(crate::types::uniforms::Uniforms, z_offset),
            22 * size_of::<f32>()
        );
    }

    #[test]
    fn gpu_material_surfel_uses_stable_table_ids_and_default_fallback() {
        let mut materials = MaterialTable::new();
        let material = Material::new([0.2, 0.4, 0.8], 0.6, 0.3, 0.7, 0.04).unwrap();
        let material_id = materials.insert(material).unwrap();
        let resolved = ResolvedMaterialSurfel {
            material_id,
            position: SurfelVec3::new(1.0, 2.0, 3.0),
            normal: SurfelVec3::new(0.0, 0.0, 1.0),
            radius: 0.5,
            base_color: [0.2, 0.4, 0.8],
            opacity: 0.6,
            roughness: 0.3,
            metallic: 0.7,
            specular: 0.04,
        };
        let gpu = GpuSurfel::from_resolved_material_surfel(resolved, &materials).unwrap();
        assert_eq!(gpu.material_id, [material_id.0, 0, 0, 0]);
        assert_eq!(gpu.color, [0.2, 0.4, 0.8, 0.6]);

        let unknown = ResolvedMaterialSurfel {
            material_id: MaterialId(u32::MAX),
            ..resolved
        };
        let fallback = GpuSurfel::from_resolved_material_surfel(unknown, &materials).unwrap();
        assert_eq!(fallback.material_id, [0, 0, 0, 0]);
    }

    #[test]
    fn gpu_surfel_preparation_builds_an_orthogonal_scaled_frame() {
        let surfel = RenderSurfel {
            position: SurfelVec3::new(1.0, 2.0, 3.0),
            normal: SurfelVec3::new(0.0, 0.0, 2.0),
            radius: 0.25,
            color: [0.2, 0.4, 0.8, 1.0],
        };
        let prepared = GpuSurfel::from_render_surfel(surfel).unwrap();
        assert_eq!(prepared.material_id, [u32::MAX, 0, 0, 0]);
        let tangent = &prepared.tangent;
        let bitangent = &prepared.bitangent;
        let normal = &prepared.normal;
        let dot_tn = tangent[0] * normal[0] + tangent[1] * normal[1] + tangent[2] * normal[2];
        let dot_bn = bitangent[0] * normal[0] + bitangent[1] * normal[1] + bitangent[2] * normal[2];
        let dot_tb =
            tangent[0] * bitangent[0] + tangent[1] * bitangent[1] + tangent[2] * bitangent[2];
        let tangent_length =
            (tangent[0] * tangent[0] + tangent[1] * tangent[1] + tangent[2] * tangent[2]).sqrt();
        assert!(dot_tn.abs() < 1.0e-6);
        assert!(dot_bn.abs() < 1.0e-6);
        assert!(dot_tb.abs() < 1.0e-6);
        assert!((tangent_length - 0.25).abs() < 1.0e-6);
    }

    #[test]
    fn invalid_surfel_records_are_rejected() {
        let invalid = RenderSurfel {
            position: SurfelVec3::new(f32::NAN, 0.0, 0.0),
            normal: SurfelVec3::new(0.0, 0.0, 1.0),
            radius: 0.25,
            color: [1.0; 4],
        };
        assert!(GpuSurfel::from_render_surfel(invalid).is_none());
    }

    #[test]
    fn batches_respect_binding_and_dispatch_limits() {
        let cap = max_surfel_batch_size(65535, 16_000, u64::MAX);
        assert_eq!(cap, 16_000 / TRANSFORMED_SURFEL_STRIDE);
        assert!(cap <= 65535 * WORKGROUP_SIZE);
        let large = max_surfel_batch_size(u32::MAX, u32::MAX, u64::MAX);
        assert_eq!(large, MAX_BATCH_WORKGROUPS * WORKGROUP_SIZE);
        assert_eq!(workgroups_for(large), MAX_BATCH_WORKGROUPS as u32);
    }

    #[test]
    fn framebuffer_validation_catches_overflow_and_limits() {
        assert!(framebuffer_fits_limits(
            800, 600, 4096, 8_000_000, 16_000_000
        ));
        assert!(!framebuffer_fits_limits(
            5000, 600, 4096, 8_000_000, 16_000_000
        ));
        assert!(!framebuffer_fits_limits(
            800, 600, 4096, 1_000_000, 16_000_000
        ));
        // The two-u32-per-pixel transparency surface can exceed the limit
        // even when the one-u32 opaque buffers still fit.
        assert!(!framebuffer_fits_limits(
            800, 600, 4096, 3_000_000, 16_000_000
        ));
        assert!(!framebuffer_fits_limits(
            u32::MAX,
            u32::MAX,
            4096,
            u32::MAX,
            u64::MAX
        ));
        assert!(clear_dispatch_fits_limits(512, 512, 65535));
        assert!(!clear_dispatch_fits_limits(512, 512, 32));
        assert!(!clear_dispatch_fits_limits(0, 512, 65535));
    }

    #[test]
    fn ordered_depth_keys_preserve_numeric_order_for_signed_depths() {
        let values = [-100.0_f32, -1.0, -0.0, 0.0, 1.0, 100.0];
        let keys: Vec<u32> = values.iter().copied().map(ordered_depth_key).collect();
        assert!(keys.windows(2).all(|pair| pair[0] <= pair[1]));
        assert_eq!(ordered_depth_key(-0.0), ordered_depth_key(0.0));
    }

    #[test]
    fn raster_shader_clamps_footprints_and_preserves_edge_on_support() {
        let raster = include_str!("surfel_raster_shader.wesl");
        assert!(raster.contains("minor_radius < 0.5"));
        assert!(raster.contains("max(i32(floor(center_x - extent_x)), 0)"));
        assert!(
            raster.contains("min(i32(ceil(center_x + extent_x)), i32(uniforms.canvas_width) - 1)")
        );
        assert!(raster.contains("dot(error, error) <= 0.25"));
    }

    #[test]
    fn surfel_uniform_layout_matches_the_extended_wesl_contract() {
        assert_eq!(size_of::<SurfelUniforms>(), 112);
        assert_eq!(std::mem::offset_of!(SurfelUniforms, lighting_model), 92);
        assert_eq!(std::mem::offset_of!(SurfelUniforms, _padding), 96);
        assert_eq!(
            SurfelUniforms::default().lighting_model,
            LightingModel::Legacy as u32
        );
    }

    #[test]
    fn shader_stages_keep_the_deterministic_pipeline_contract() {
        let transform = include_str!("surfel_transform_shader.wesl");
        let raster = include_str!("surfel_raster_shader.wesl");
        let resolve = include_str!("surfel_resolve_shader.wesl");
        let transparent_resolve = include_str!("surfel_transparency_resolve_shader.wesl");
        let clear = include_str!("surfel_clear_shader.wesl");
        assert!(transform.contains("struct GpuSurfel"));
        assert!(transform.contains("struct TransformedSurfel"));
        assert!(raster.contains("atomicMax(&depth_buffer"));
        assert!(raster.contains("atomicMin(&owner_buffer"));
        assert!(resolve.contains("atomicLoad(&owner_buffer[index]) == global_index"));
        assert!(resolve.contains("dot(normal, to_light)"));
        assert!(clear.contains("0xffffffffu"));
        assert!(resolve.contains("var<storage, read_write> owner_buffer"));
        assert!(raster.contains("fn transparent_depth_main"));
        assert!(raster.contains("fn transparent_owner_main"));
        assert!(raster.contains("atomicMin(&transparency_buffer[pixel_count + index]"));
        assert!(transparent_resolve.contains("fn blend_owned_pixel"));
        assert!(
            transparent_resolve
                .contains("fn material_color_opacity(surfel: TransformedSurfel) -> vec4<f32>")
        );
        assert!(
            transparent_resolve
                .contains("return materials[surfel.material_id.x].base_color_opacity;")
        );
        assert!(transparent_resolve.contains("return surfel.color;"));
        assert!(
            transparent_resolve
                .contains("let alpha = clamp(material_color_opacity(surfel).a, 0.0, 1.0);")
        );
        assert!(transparent_resolve.contains("output_image[index] ="));
        assert!(transform.contains("lighting_model: u32"));
        assert!(raster.contains("lighting_model: u32"));
        assert!(resolve.contains("lighting_model: u32"));
        assert!(transparent_resolve.contains("lighting_model: u32"));
        assert!(resolve.contains("fn shade_ggx("));
        assert!(transparent_resolve.contains("fn shade_ggx("));
        assert!(resolve.contains("surface = material.surface;"));
        assert!(transparent_resolve.contains("surface = materials[surfel.material_id.x].surface;"));
        assert!(resolve.contains("let clamped_base_color = clamp(base_color"));
        assert!(transparent_resolve.contains("let clamped_base_color = clamp(base_color"));
        assert!(resolve.contains("fn smith_ggx_g1("));
        assert!(transparent_resolve.contains("fn smith_ggx_g1("));
        assert!(resolve.contains("let distribution = alpha_squared"));
        assert!(transparent_resolve.contains("let distribution = alpha_squared"));
        assert!(resolve.contains("let fresnel = f0"));
        assert!(transparent_resolve.contains("let fresnel = f0"));
        assert!(resolve.contains("if (uniforms.lighting_model == 1u)"));
        assert!(transparent_resolve.contains("if (uniforms.lighting_model == 1u)"));
    }
}
