use async_std::task;
use flume;
use sdl2::{
    pixels::PixelFormatEnum,
    render::{Canvas, Texture, TextureCreator},
    video::{Window, WindowContext},
};
use std::mem::size_of;
use wesl_core::include_wesl;
use wgpu::{util::DeviceExt, Buffer};

use crate::graphics::surfel_renderer::{RenderSurfel, SurfelVec3};
use crate::types::{
    light::Light,
    pixel::Pixel,
    renderer::{Renderer, RendererDiagnostics},
    uniforms::Uniforms,
    view_state::ViewState,
};

const WORKGROUP_SIZE: usize = 64;
const MAX_BATCH_WORKGROUPS: usize = 1024;
const GPU_SURFEL_STRIDE: usize = 80;
const TRANSFORMED_SURFEL_STRIDE: usize = 96;
const CLEAR_WORKGROUP_SIZE: u32 = 8;

#[repr(C, align(16))]
#[derive(Clone, Copy, Debug, Default)]
struct GpuSurfel {
    position_radius: [f32; 4],
    normal: [f32; 4],
    tangent: [f32; 4],
    bitangent: [f32; 4],
    color: [f32; 4],
}

unsafe impl bytemuck::Zeroable for GpuSurfel {}
unsafe impl bytemuck::Pod for GpuSurfel {}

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
        if !surfel.position.x.is_finite()
            || !surfel.position.y.is_finite()
            || !surfel.position.z.is_finite()
            || !surfel.radius.is_finite()
            || surfel.radius <= 0.0
            || !surfel.color.iter().all(|value| value.is_finite())
        {
            return None;
        }

        let normal = surfel.normal.normalized()?;
        let helper = if normal.x.abs() < 0.8 {
            SurfelVec3::new(1.0, 0.0, 0.0)
        } else {
            SurfelVec3::new(0.0, 1.0, 0.0)
        };
        let tangent_unit = cross(normal, helper)?;
        let bitangent_unit = cross(normal, tangent_unit)?;
        let tangent = tangent_unit * surfel.radius;
        let bitangent = bitangent_unit * surfel.radius;

        Some(Self {
            position_radius: [
                surfel.position.x,
                surfel.position.y,
                surfel.position.z,
                surfel.radius,
            ],
            normal: [normal.x, normal.y, normal.z, 0.0],
            tangent: [tangent.x, tangent.y, tangent.z, 0.0],
            bitangent: [bitangent.x, bitangent.y, bitangent.z, 0.0],
            color: surfel.color,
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
}

struct FrameBuffers {
    depth: Buffer,
    owners: Buffer,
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
    surfel_count: usize,
}

pub struct GpuSurfelFrameRenderer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipelines: SurfelPipelines,
    uniforms: Buffer,
    clear_params: Buffer,
    clear_bind_group: wgpu::BindGroup,
    frame_buffers: FrameBuffers,
    surfels: Vec<GpuSurfel>,
    batches: Vec<SurfelBatch>,
    batch_capacity: usize,
    canvas_width: u32,
    canvas_height: u32,
    diagnostics: RendererDiagnostics,
    frame_bytes: Vec<u8>,
}

impl GpuSurfelFrameRenderer {
    pub async fn new(
        surfels: &[RenderSurfel],
        canvas_width: u32,
        canvas_height: u32,
    ) -> Self {
        assert!(canvas_width > 0 && canvas_height > 0, "surfel render dimensions must be non-zero");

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
            .expect("no Vulkan WGPU adapter is available for the native surfel renderer");

        let adapter_info = adapter.get_info();
        let timestamp_queries = adapter.features().contains(wgpu::Features::TIMESTAMP_QUERY);
        let (device, queue) = request_device(&adapter).await;
        let limits = device.limits();

        assert!(
            framebuffer_fits_limits(
                canvas_width,
                canvas_height,
                limits.max_texture_dimension_2d,
                limits.max_storage_buffer_binding_size,
                limits.max_buffer_size,
            ),
            "Surfel framebuffer {}x{} exceeds this adapter's limits",
            canvas_width,
            canvas_height,
        );
        assert!(
            clear_dispatch_fits_limits(
                canvas_width,
                canvas_height,
                limits.max_compute_workgroups_per_dimension,
            ),
            "Surfel framebuffer {}x{} exceeds this adapter's clear-dispatch limit",
            canvas_width,
            canvas_height,
        );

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

        assert!(
            limits.max_compute_workgroup_size_x >= WORKGROUP_SIZE as u32
                && limits.max_compute_workgroup_size_y >= CLEAR_WORKGROUP_SIZE
                && limits.max_compute_invocations_per_workgroup >= WORKGROUP_SIZE as u32,
            "Adapter does not support the native surfel renderer's 64-thread workgroup",
        );
        assert!(
            limits.max_storage_buffers_per_shader_stage >= 3,
            "Adapter does not support the native surfel pipeline's three storage bindings",
        );

        let batch_capacity = max_surfel_batch_size(
            limits.max_compute_workgroups_per_dimension,
            limits.max_storage_buffer_binding_size,
            limits.max_buffer_size,
        );
        assert!(batch_capacity > 0, "Adapter cannot bind one native GPU surfel");

        let pipelines = create_pipelines(&device);
        let frame_buffers = FrameBuffers::new(
            &device,
            canvas_width as usize * canvas_height as usize,
        );
        let uniforms = create_uniform_buffer(&device);
        let clear_params = create_clear_params_buffer(&device, canvas_width, canvas_height);
        let clear_bind_group = create_clear_bind_group(
            &device,
            &pipelines.clear,
            &frame_buffers,
            &clear_params,
        );

        let mut renderer = Self {
            device,
            queue,
            pipelines,
            uniforms,
            clear_params,
            clear_bind_group,
            frame_buffers,
            surfels: Vec::new(),
            batches: Vec::new(),
            batch_capacity,
            canvas_width,
            canvas_height,
            diagnostics,
            frame_bytes: Vec::with_capacity(
                canvas_width as usize * canvas_height as usize * size_of::<u32>(),
            ),
        };
        renderer.set_surfels(surfels);
        renderer
    }

    pub fn surfel_count(&self) -> usize {
        self.surfels.len()
    }

    pub fn batch_count(&self) -> usize {
        self.batches.len()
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
        self.surfels.extend(valid);
        self.rebuild_batches();
    }

    pub fn render(&mut self, view_state: &ViewState, light: &Light) -> &[u8] {
        let uniforms = Uniforms {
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
            light_x: light.x,
            light_y: light.y,
            light_z: light.z,
            intensity: light.intensity,
            camera_x: view_state.camera_x,
            camera_y: view_state.camera_y,
            camera_z: view_state.camera_z,
            ref_x: view_state.ref_x,
            ref_y: view_state.ref_y,
            ref_z: view_state.ref_z,
            z_offset: view_state.z_offset,
        };
        self.queue.write_buffer(&self.uniforms, 0, bytemuck::cast_slice(&[uniforms]));

        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("Native Surfel Frame Encoder"),
        });

        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("Clear Surfel Frame"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.pipelines.clear);
            pass.set_bind_group(0, &self.clear_bind_group, &[]);
            pass.dispatch_workgroups(
                self.canvas_width.div_ceil(CLEAR_WORKGROUP_SIZE),
                self.canvas_height.div_ceil(CLEAR_WORKGROUP_SIZE),
                1,
            );
        }

        // Transform every batch before coverage begins. The geometry buffers are
        // immutable after upload; only per-frame transforms and view uniforms change.
        for batch in &self.batches {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("Transform Native Surfels"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.pipelines.transform);
            pass.set_bind_group(0, &batch.transform_bind_group, &[]);
            pass.dispatch_workgroups(workgroups_for(batch.surfel_count), 1, 1);
        }

        // Atomic max selects nearest depth independently of workgroup scheduling.
        for batch in &self.batches {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("Rasterize Native Surfel Depth"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.pipelines.depth);
            pass.set_bind_group(0, &batch.depth_bind_group, &[]);
            pass.dispatch_workgroups(workgroups_for(batch.surfel_count), 1, 1);
        }

        // Resolve equal-depth ties to the lowest stable global surfel index.
        // This pass is deliberately separate from depth accumulation.
        for batch in &self.batches {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("Resolve Native Surfel Ownership"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.pipelines.owner);
            pass.set_bind_group(0, &batch.owner_bind_group, &[]);
            pass.dispatch_workgroups(workgroups_for(batch.surfel_count), 1, 1);
        }

        // Each pixel has exactly one winning global surfel index, so these
        // resolve writes are disjoint and do not require color atomics.
        for batch in &self.batches {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("Shade Native Surfel Pixels"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.pipelines.resolve);
            pass.set_bind_group(0, &batch.resolve_bind_group, &[]);
            pass.dispatch_workgroups(workgroups_for(batch.surfel_count), 1, 1);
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
        let _ = self.device.poll(wgpu::PollType::wait());
        match task::block_on(receiver.recv_async()) {
            Ok(Ok(())) => {
                let mapped = slice.get_mapped_range();
                self.frame_bytes.clear();
                self.frame_bytes.extend_from_slice(bytemuck::cast_slice(&mapped));
                drop(mapped);
                self.frame_buffers.staging.unmap();
            }
            Ok(Err(error)) => panic!("Native surfel GPU readback failed: {error}"),
            Err(error) => panic!("Native surfel GPU readback callback failed: {error}"),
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
        self.frame_buffers = FrameBuffers::new(
            &self.device,
            width as usize * height as usize,
        );
        self.clear_params = create_clear_params_buffer(&self.device, width, height);
        self.clear_bind_group = create_clear_bind_group(
            &self.device,
            &self.pipelines.clear,
            &self.frame_buffers,
            &self.clear_params,
        );
        self.frame_bytes.clear();
        self.frame_bytes.reserve(width as usize * height as usize * size_of::<u32>());
        // Rebind the existing, immutable geometry buffers to the new frame buffers.
        // A window resize must not re-upload surfel records or rebuild tangent data.
        self.rebind_batches();
        true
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
        self.rebuild_batches();
    }

    fn rebuild_batches(&mut self) {
        self.batches = build_batches(
            &self.device,
            &self.pipelines,
            &self.uniforms,
            &self.frame_buffers,
            &self.surfels,
            self.batch_capacity,
        );
    }

    fn rebind_batches(&mut self) {
        for batch in &mut self.batches {
            let (transform, depth, owner, resolve) = create_batch_bind_groups(
                &self.device,
                &self.pipelines,
                &self.uniforms,
                &self.frame_buffers,
                &batch.input,
                &batch.transformed,
                &batch.params_buffer,
            );
            batch.transform_bind_group = transform;
            batch.depth_bind_group = depth;
            batch.owner_bind_group = owner;
            batch.resolve_bind_group = resolve;
        }
    }
}

pub struct GpuSurfelRenderer<'a> {
    frame: GpuSurfelFrameRenderer,
    canvas: Canvas<Window>,
    texture_creator: &'a TextureCreator<WindowContext>,
    texture: Texture<'a>,
}

impl GpuSurfelRenderer<'_> {
    pub async fn new<'a>(
        canvas: Canvas<Window>,
        texture_creator: &'a TextureCreator<WindowContext>,
        surfels: &[RenderSurfel],
    ) -> GpuSurfelRenderer<'a> {
        let (width, height) = canvas.output_size().expect("could not query SDL output size");
        let frame = GpuSurfelFrameRenderer::new(surfels, width, height).await;
        let texture = texture_creator
            .create_texture_streaming(PixelFormatEnum::RGBA8888, width, height)
            .expect("could not create SDL texture for native surfel output");
        GpuSurfelRenderer {
            frame,
            canvas,
            texture_creator,
            texture,
        }
    }
}

impl Renderer<'_> for GpuSurfelRenderer<'_> {
    fn render(&mut self, view_state: &ViewState, light: &Light) {
        // Capture the pitch before borrowing the frame's readback slice.
        let pitch = self.frame.canvas_width as usize * 4;
        let bytes = self.frame.render(view_state, light);
        self.texture
            .update(None, bytes, pitch)
            .expect("could not upload native surfel image to SDL texture");
        self.canvas.clear();
        self.canvas
            .copy(&self.texture, None, None)
            .expect("could not present native surfel texture");
        self.canvas.present();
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

    fn diagnostics(&self) -> Option<RendererDiagnostics> {
        Some(self.frame.diagnostics())
    }

    fn resize(&mut self, width: u32, height: u32) {
        if self.frame.resize(width, height) {
            self.texture = self
                .texture_creator
                .create_texture_streaming(PixelFormatEnum::RGBA8888, width, height)
                .expect("could not recreate SDL texture after native surfel resize");
        }
    }

    fn readback_rgba(&self) -> Option<&[u8]> {
        Some(&self.frame.frame_bytes)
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

    SurfelPipelines {
        clear: create_pipeline(device, "Native Surfel Clear Pipeline", &clear_module, "main"),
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

fn create_shader_module(
    label: &str,
    device: &wgpu::Device,
    source: &str,
) -> wgpu::ShaderModule {
    device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(label),
        source: wgpu::ShaderSource::Wgsl(source.into()),
    })
}

fn create_uniform_buffer(device: &wgpu::Device) -> Buffer {
    let zeroed = Uniforms {
        angle_x: 0.0, angle_y: 0.0, angle_z: 0.0,
        c_angle_x: 0.0, c_angle_y: 0.0, c_angle_z: 0.0,
        l_angle_x: 0.0, l_angle_y: 0.0, l_angle_z: 0.0,
        scale: 1.0, canvas_width: 1.0, canvas_height: 1.0,
        light_x: 0.0, light_y: 0.0, light_z: 1.0, intensity: 1.0,
        camera_x: 0.0, camera_y: 0.0, camera_z: 1.0,
        ref_x: 0.0, ref_y: 0.0, ref_z: 0.0, z_offset: 0.0,
    };
    device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("Native Surfel Uniforms"),
        contents: bytemuck::cast_slice(&[zeroed]),
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
    })
}

fn create_clear_params_buffer(device: &wgpu::Device, width: u32, height: u32) -> Buffer {
    let params = ClearParams { width, height, _padding: [0; 2] };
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
            wgpu::BindGroupEntry { binding: 0, resource: buffers.depth.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 1, resource: buffers.owners.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 2, resource: buffers.image.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 3, resource: params.as_entire_binding() },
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
) -> (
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
            wgpu::BindGroupEntry { binding: 0, resource: uniforms.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 1, resource: input.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 2, resource: transformed.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 3, resource: params_buffer.as_entire_binding() },
        ],
    });

    let make_raster_group = |label: &'static str, pipeline: &wgpu::ComputePipeline| {
        let layout = pipeline.get_bind_group_layout(0);
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(label),
            layout: &layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: uniforms.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: transformed.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 2, resource: frame_buffers.depth.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 3, resource: frame_buffers.owners.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 4, resource: params_buffer.as_entire_binding() },
            ],
        })
    };
    let depth_bind_group = make_raster_group(
        "Native Surfel Depth Bind Group",
        &pipelines.depth,
    );
    let owner_bind_group = make_raster_group(
        "Native Surfel Owner Bind Group",
        &pipelines.owner,
    );

    let resolve_layout = pipelines.resolve.get_bind_group_layout(0);
    let resolve_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("Native Surfel Resolve Bind Group"),
        layout: &resolve_layout,
        entries: &[
            wgpu::BindGroupEntry { binding: 0, resource: uniforms.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 1, resource: transformed.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 2, resource: frame_buffers.owners.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 3, resource: frame_buffers.image.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 4, resource: params_buffer.as_entire_binding() },
        ],
    });

    (
        transform_bind_group,
        depth_bind_group,
        owner_bind_group,
        resolve_bind_group,
    )
}

fn build_batches(
    device: &wgpu::Device,
    pipelines: &SurfelPipelines,
    uniforms: &Buffer,
    frame_buffers: &FrameBuffers,
    surfels: &[GpuSurfel],
    batch_capacity: usize,
) -> Vec<SurfelBatch> {
    assert!(batch_capacity > 0, "native surfel batch capacity must be non-zero");
    assert!(surfels.len() <= u32::MAX as usize, "native GPU surfel index space exceeds u32");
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
        let (transform_bind_group, depth_bind_group, owner_bind_group, resolve_bind_group) =
            create_batch_bind_groups(
                device,
                pipelines,
                uniforms,
                frame_buffers,
                &input,
                &transformed,
                &params_buffer,
            );

        batches.push(SurfelBatch {
            input,
            transformed,
            params_buffer,
            transform_bind_group,
            depth_bind_group,
            owner_bind_group,
            resolve_bind_group,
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
    let workgroup_capacity = max_workgroups_per_dimension
        .min(MAX_BATCH_WORKGROUPS as u32) as usize
        * WORKGROUP_SIZE;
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
    if width == 0 || height == 0 || width > max_texture_dimension_2d || height > max_texture_dimension_2d {
        return false;
    }
    let Some(bytes) = (width as u64)
        .checked_mul(height as u64)
        .and_then(|pixels| pixels.checked_mul(size_of::<u32>() as u64))
    else {
        return false;
    };
    bytes <= max_storage_buffer_binding_size as u64 && bytes <= max_buffer_size
}

async fn request_device(adapter: &wgpu::Adapter) -> (wgpu::Device, wgpu::Queue) {
    // Request only capabilities the selected adapter actually advertises.
    // Individual buffer, texture, and dispatch sizes are still checked below.
    let required_limits = adapter.limits();
    adapter
        .request_device(&wgpu::DeviceDescriptor {
            label: Some("Native Oriented-Surfel Device"),
            required_features: wgpu::Features::default(),
            required_limits, 
            memory_hints: wgpu::MemoryHints::Performance,
            trace: wgpu::Trace::Off,
        })
        .await
        .expect("could not create WGPU device for native surfel renderer")
}

#[cfg(test)]
mod tests {
    use super::{
        clear_dispatch_fits_limits, framebuffer_fits_limits, max_surfel_batch_size,
        ordered_depth_key, workgroups_for, GpuSurfel,
        BatchParams, ClearParams, GPU_SURFEL_STRIDE, MAX_BATCH_WORKGROUPS,
        TRANSFORMED_SURFEL_STRIDE, WORKGROUP_SIZE,
    };
    use crate::graphics::surfel_renderer::{RenderSurfel, SurfelVec3};
    use std::mem::{align_of, offset_of, size_of};

    #[test]
    fn gpu_surfel_layout_matches_five_wgsl_vec4_fields() {
        assert_eq!(size_of::<GpuSurfel>(), GPU_SURFEL_STRIDE);
        assert_eq!(align_of::<GpuSurfel>(), 16);
        assert_eq!(offset_of!(GpuSurfel, position_radius), 0);
        assert_eq!(offset_of!(GpuSurfel, normal), 16);
        assert_eq!(offset_of!(GpuSurfel, tangent), 32);
        assert_eq!(offset_of!(GpuSurfel, bitangent), 48);
        assert_eq!(offset_of!(GpuSurfel, color), 64);
        assert_eq!(size_of::<BatchParams>(), 16);
        assert_eq!(offset_of!(BatchParams, base_index), 0);
        assert_eq!(offset_of!(BatchParams, _padding), 4);
        assert_eq!(size_of::<ClearParams>(), 16);
        assert_eq!(offset_of!(ClearParams, width), 0);
        assert_eq!(offset_of!(ClearParams, height), 4);
        assert_eq!(offset_of!(ClearParams, _padding), 8);
        assert_eq!(TRANSFORMED_SURFEL_STRIDE, 6 * 16);
        assert_eq!(TRANSFORMED_SURFEL_STRIDE % 16, 0);
        assert_eq!(size_of::<crate::types::uniforms::Uniforms>(), 24 * size_of::<f32>());
        assert_eq!(offset_of!(crate::types::uniforms::Uniforms, z_offset), 23 * size_of::<f32>());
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
        let tangent = &prepared.tangent;
        let bitangent = &prepared.bitangent;
        let normal = &prepared.normal;
        let dot_tn = tangent[0] * normal[0] + tangent[1] * normal[1] + tangent[2] * normal[2];
        let dot_bn = bitangent[0] * normal[0] + bitangent[1] * normal[1] + bitangent[2] * normal[2];
        let dot_tb = tangent[0] * bitangent[0] + tangent[1] * bitangent[1] + tangent[2] * bitangent[2];
        let tangent_length = (tangent[0] * tangent[0] + tangent[1] * tangent[1] + tangent[2] * tangent[2]).sqrt();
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
        assert!(framebuffer_fits_limits(800, 600, 4096, 8_000_000, 16_000_000));
        assert!(!framebuffer_fits_limits(5000, 600, 4096, 8_000_000, 16_000_000));
        assert!(!framebuffer_fits_limits(800, 600, 4096, 1_000_000, 16_000_000));
        assert!(!framebuffer_fits_limits(u32::MAX, u32::MAX, 4096, u32::MAX, u64::MAX));
        assert!(clear_dispatch_fits_limits(512, 512, 65535));
        assert!(!clear_dispatch_fits_limits(512, 512, 32));
        assert!(!clear_dispatch_fits_limits(0, 512, 65535));
    }

    #[test]
    fn ordered_depth_keys_preserve_numeric_order_for_signed_depths() {
        let values = [-100.0_f32, -1.0, -0.0, 0.0, 1.0, 100.0];
        let keys: Vec<u32> = values.iter().copied().map(ordered_depth_key).collect();
        assert!(keys.windows(2).all(|pair| pair[0] <= pair[1]));
    }

    #[test]
    fn raster_shader_clamps_footprints_and_preserves_edge_on_support() {
        let raster = include_str!("surfel_raster_shader.wesl");
        assert!(raster.contains("minor_radius < 0.5"));
        assert!(raster.contains("max(i32(floor(center_x - extent_x)), 0)"));
        assert!(raster.contains("min(i32(ceil(center_x + extent_x)), i32(uniforms.canvas_width) - 1)"));
        assert!(raster.contains("dot(error, error) <= 0.25"));
    }

    #[test]
    fn shader_stages_keep_the_deterministic_pipeline_contract() {
        let transform = include_str!("surfel_transform_shader.wesl");
        let raster = include_str!("surfel_raster_shader.wesl");
        let resolve = include_str!("surfel_resolve_shader.wesl");
        let clear = include_str!("surfel_clear_shader.wesl");
        assert!(transform.contains("struct GpuSurfel"));
        assert!(transform.contains("struct TransformedSurfel"));
        assert!(raster.contains("atomicMax(&depth_buffer"));
        assert!(raster.contains("atomicMin(&owner_buffer"));
        assert!(resolve.contains("atomicLoad(&owner_buffer[index]) == global_index"));
        assert!(resolve.contains("dot(normal, to_light)"));
        assert!(clear.contains("0xffffffffu"));
        assert!(resolve.contains("var<storage, read_write> owner_buffer"));
    }
}
