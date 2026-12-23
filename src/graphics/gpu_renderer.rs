use crate::{
    graphics::hud::draw_hud,
    types::{
        hud::HudState,
        light::Light,
        pixel::Pixel,
        renderer::{Renderer, RendererDiagnostics},
        uniforms::Uniforms,
        view_state::ViewState,
    },
};
use async_std::task;
use sdl2::{pixels::PixelFormatEnum, render::TextureCreator, video::WindowContext};
use std::time::Instant;
use wesl_core::include_wesl;
use wgpu::{Buffer, util::DeviceExt};

struct FrameBuffers {
    raytracing_depth_buffer: Buffer,
    projection_depth_buffer: Buffer,
    img_buffer: Buffer,
    staging_buffer: Buffer,
}

impl FrameBuffers {
    fn new(device: &wgpu::Device, pixel_count: usize) -> Self {
        Self {
            raytracing_depth_buffer: create_depth_buffer(device, pixel_count),
            projection_depth_buffer: create_depth_buffer(device, pixel_count),
            img_buffer: create_image_buffer(device, pixel_count),
            staging_buffer: create_staging_buffer(device, pixel_count),
        }
    }
}

pub struct GpuRenderer<'a> {
    device: wgpu::Device,
    queue: wgpu::Queue,
    canvas: sdl2::render::Canvas<sdl2::video::Window>,
    // Used by resize in the interactive app; the benchmark target never resizes.
    #[allow(dead_code)]
    texture_creator: &'a TextureCreator<WindowContext>,
    texture: sdl2::render::Texture<'a>,
    raytracing_compute_pipeline: wgpu::ComputePipeline,
    lighting_compute_pipeline: wgpu::ComputePipeline,
    projection_compute_pipeline: wgpu::ComputePipeline,
    projection_resolve_compute_pipeline: wgpu::ComputePipeline,
    pixels: Vec<Pixel>,
    canvas_width: f32,
    canvas_height: f32,
    batch_size: usize,
    pixel_batch_buffer: Buffer,
    frame_buffers: FrameBuffers,
    diagnostics: RendererDiagnostics,
    last_frame_rgba: Vec<u8>,
    last_presentation_ms: f64,
    hud: HudState,
}

impl GpuRenderer<'_> {
    pub async fn new<'a>(
        canvas: sdl2::render::Canvas<sdl2::video::Window>,
        texture_creator: &'a TextureCreator<WindowContext>,
    ) -> GpuRenderer<'a> {
        match Self::try_new(canvas, texture_creator).await {
            Ok(renderer) => renderer,
            Err((_canvas, error)) => panic!("{error}"),
        }
    }

    /// Fallible constructor for an application-level CPU fallback.
    pub async fn try_new<'a>(
        canvas: sdl2::render::Canvas<sdl2::video::Window>,
        texture_creator: &'a TextureCreator<WindowContext>,
    ) -> Result<GpuRenderer<'a>, (sdl2::render::Canvas<sdl2::video::Window>, String)> {
        let (canvas_width, canvas_height) = match canvas.output_size() {
            Ok(size) => size,
            Err(error) => {
                return Err((canvas, format!("Could not query SDL output size: {error}")));
            }
        };
        let texture = match texture_creator.create_texture_streaming(
            PixelFormatEnum::RGBA8888,
            canvas_width,
            canvas_height,
        ) {
            Ok(texture) => texture,
            Err(error) => {
                return Err((
                    canvas,
                    format!("Could not create legacy GPU SDL texture: {error}"),
                ));
            }
        };

        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
            backends: wgpu::Backends::VULKAN,
            ..Default::default()
        });
        let adapter = match instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                compatible_surface: None,
                ..Default::default()
            })
            .await
        {
            Ok(adapter) => adapter,
            Err(error) => {
                return Err((
                    canvas,
                    format!(
                        "No compatible Vulkan WGPU adapter is available for the legacy renderer: {error}"
                    ),
                ));
            }
        };

        let adapter_info = adapter.get_info();
        let adapter_supports_timestamp_queries =
            adapter.features().contains(wgpu::Features::TIMESTAMP_QUERY);
        let (device, queue) = match request_device(&adapter).await {
            Ok(device_queue) => device_queue,
            Err(error) => return Err((canvas, error)),
        };
        let limits = device.limits();
        if !compute_workgroup_supported(
            limits.max_compute_workgroup_size_x,
            limits.max_compute_invocations_per_workgroup,
        ) {
            return Err((
                canvas,
                "Adapter does not support the legacy renderer's 64-thread compute workgroup."
                    .to_string(),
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
            adapter_supports_timestamp_queries,
        };
        if !framebuffer_fits_limits(
            canvas_width,
            canvas_height,
            limits.max_texture_dimension_2d,
            limits.max_storage_buffer_binding_size,
            limits.max_buffer_size,
        ) {
            return Err((
                canvas,
                format!(
                    "Legacy GPU framebuffer {canvas_width}x{canvas_height} exceeds adapter texture/storage limits."
                ),
            ));
        }
        let batch_size = max_pixel_batch_size(
            limits.max_compute_workgroups_per_dimension,
            limits.max_storage_buffer_binding_size,
            limits.max_buffer_size,
        );
        if batch_size == 0 {
            return Err((
                canvas,
                "Adapter cannot hold one Pixel in the legacy GPU storage buffer.".to_string(),
            ));
        }
        let frame_buffers =
            FrameBuffers::new(&device, canvas_width as usize * canvas_height as usize);
        let pixel_batch_buffer =
            create_pixel_buffer(&device, batch_size * std::mem::size_of::<Pixel>());

        device.push_error_scope(wgpu::ErrorFilter::Validation);
        let shader_module = create_shader_module(
            "Raytracing Compute Shader",
            &device,
            include_wesl!("raytracing_shader"),
        );
        let raytracing_compute_pipeline =
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some("Raytracing Compute Pipeline"),
                layout: None,
                module: &shader_module,
                entry_point: Some("main"),
                compilation_options: Default::default(),
                cache: None,
            });

        let shader_module = create_shader_module(
            "Lighting Compute Shader",
            &device,
            include_wesl!("lighting_shader"),
        );
        let lighting_compute_pipeline =
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some("Lighting Compute Pipeline"),
                layout: None,
                module: &shader_module,
                entry_point: Some("main"),
                compilation_options: Default::default(),
                cache: None,
            });

        let shader_module = create_shader_module(
            "Projection Compute Shader",
            &device,
            include_wesl!("projection_shader"),
        );
        let projection_compute_pipeline =
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some("Projection Compute Pipeline"),
                layout: None,
                module: &shader_module,
                entry_point: Some("main"),
                compilation_options: Default::default(),
                cache: None,
            });

        let shader_module = create_shader_module(
            "Projection Resolve Compute Shader",
            &device,
            include_wesl!("projection_resolve_shader"),
        );
        let projection_resolve_compute_pipeline =
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some("Projection Resolve Compute Pipeline"),
                layout: None,
                module: &shader_module,
                entry_point: Some("main"),
                compilation_options: Default::default(),
                cache: None,
            });

        if let Some(error) = device.pop_error_scope().await {
            return Err((
                canvas,
                format!("Legacy WGPU shader/pipeline validation failed: {error}"),
            ));
        }

        Ok(GpuRenderer {
            device,
            queue,
            canvas,
            texture_creator,
            texture,
            raytracing_compute_pipeline,
            lighting_compute_pipeline,
            projection_compute_pipeline,
            projection_resolve_compute_pipeline,
            pixels: Vec::new(),
            canvas_width: canvas_width as f32,
            canvas_height: canvas_height as f32,
            batch_size,
            pixel_batch_buffer,
            frame_buffers,
            diagnostics,
            last_frame_rgba: Vec::new(),
            last_presentation_ms: 0.0,
            hud: HudState::default(),
        })
    }
}

impl Renderer<'_> for GpuRenderer<'_> {
    fn render(&mut self, view_state: &ViewState, light: &Light) {
        let buffer_size = (self.canvas_width * self.canvas_height) as usize;
        let raytracing_depth_buffer = &self.frame_buffers.raytracing_depth_buffer;
        let projection_depth_buffer = &self.frame_buffers.projection_depth_buffer;
        let img_buffer = &self.frame_buffers.img_buffer;
        let staging_buffer = &self.frame_buffers.staging_buffer;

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
            canvas_width: self.canvas_width,
            canvas_height: self.canvas_height,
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
        let uniform_buffer = create_uniform_buffer(&self.device, uniforms);

        // TODO: iterate over objects here and for each render the pixels

        // Clear all framebuffer state on every render. Explicit clearing keeps the
        // result deterministic and remains correct if these allocations are pooled later.
        self.device.push_error_scope(wgpu::ErrorFilter::Validation);
        let mut clear_encoder =
            self.device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("Clear Frame Buffers"),
                });
        clear_encoder.clear_buffer(&raytracing_depth_buffer, 0, None);
        clear_encoder.clear_buffer(&projection_depth_buffer, 0, None);
        clear_encoder.clear_buffer(&img_buffer, 0, None);
        self.queue.submit(Some(clear_encoder.finish()));
        if let Some(error) = task::block_on(self.device.pop_error_scope()) {
            panic!("WGPU validation failed while clearing frame buffers: {error}");
        }

        let num_batches = self.pixels.len().div_ceil(self.batch_size);
        for batch_index in 0..num_batches {
            let start = batch_index * self.batch_size;
            let end = std::cmp::min(start + self.batch_size, self.pixels.len());
            let pixel_batch = &self.pixels[start..end];
            let pixel_buffer = &self.pixel_batch_buffer;
            let pixel_binding_size = pixel_batch.len() * std::mem::size_of::<Pixel>();

            self.device.push_error_scope(wgpu::ErrorFilter::Validation);
            self.queue
                .write_buffer(pixel_buffer, 0, bytemuck::cast_slice(pixel_batch));
            check_validation_scope(
                &self.device,
                &format!("WGPU validation failed writing raytracing batch {batch_index}"),
            );

            self.device.push_error_scope(wgpu::ErrorFilter::Validation);
            let mut encoder = self
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("Raytracing Encoder"),
                });
            check_validation_scope(
                &self.device,
                &format!(
                    "WGPU validation failed creating raytracing encoder for batch {batch_index}"
                ),
            );

            let bind_group_layout = self.raytracing_compute_pipeline.get_bind_group_layout(0);
            self.device.push_error_scope(wgpu::ErrorFilter::Validation);
            let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                layout: &bind_group_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: uniform_buffer.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: pixel_buffer_binding(pixel_buffer, pixel_binding_size),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: raytracing_depth_buffer.as_entire_binding(),
                    },
                ],
                label: Some("Raytracing Bind Group"),
            });
            check_validation_scope(
                &self.device,
                &format!(
                    "WGPU validation failed creating raytracing bind group for batch {batch_index}"
                ),
            );

            self.device.push_error_scope(wgpu::ErrorFilter::Validation);
            {
                let mut cpass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                    label: Some("Raytracing Compute Pass"),
                    timestamp_writes: None,
                });
                cpass.set_pipeline(&self.raytracing_compute_pipeline);
                cpass.set_bind_group(0, &bind_group, &[]);
                cpass.dispatch_workgroups(workgroups_for(end - start), 1, 1);
            }
            check_validation_scope(
                &self.device,
                &format!(
                    "WGPU validation failed recording raytracing pass for batch {batch_index}"
                ),
            );

            self.device.push_error_scope(wgpu::ErrorFilter::Validation);
            let command_buffer = encoder.finish();
            check_validation_scope(
                &self.device,
                &format!(
                    "WGPU validation failed finishing raytracing encoder for batch {batch_index}"
                ),
            );
            self.queue.submit(Some(command_buffer));
        }

        // Gather the nearest projected depth for every output pixel before shading.
        // atomicMax avoids cross-workgroup spinlocks on older GPUs.
        for batch_index in 0..num_batches {
            let start = batch_index * self.batch_size;
            let end = std::cmp::min(start + self.batch_size, self.pixels.len());
            let pixel_batch = &self.pixels[start..end];
            let pixel_buffer = &self.pixel_batch_buffer;
            let pixel_binding_size = pixel_batch.len() * std::mem::size_of::<Pixel>();
            self.queue
                .write_buffer(pixel_buffer, 0, bytemuck::cast_slice(pixel_batch));

            self.device.push_error_scope(wgpu::ErrorFilter::Validation);
            let mut encoder = self
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("Projection Depth Encoder"),
                });
            let layout = self.projection_compute_pipeline.get_bind_group_layout(0);
            let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                layout: &layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: uniform_buffer.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: pixel_buffer_binding(pixel_buffer, pixel_binding_size),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: projection_depth_buffer.as_entire_binding(),
                    },
                ],
                label: Some("Projection Depth Bind Group"),
            });
            {
                let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                    label: Some("Projection Depth Pass"),
                    timestamp_writes: None,
                });
                pass.set_pipeline(&self.projection_compute_pipeline);
                pass.set_bind_group(0, &bind_group, &[]);
                pass.dispatch_workgroups(workgroups_for(end - start), 1, 1);
            }
            self.queue.submit(Some(encoder.finish()));
            if let Some(error) = task::block_on(self.device.pop_error_scope()) {
                panic!("WGPU validation failed in projection depth batch {batch_index}: {error}");
            }
        }

        // Recompute each batch's shadow marker, then color samples at the winning depth.
        for batch_index in 0..num_batches {
            let start = batch_index * self.batch_size;
            let end = std::cmp::min(start + self.batch_size, self.pixels.len());
            let pixel_batch = &self.pixels[start..end];
            let pixel_buffer = &self.pixel_batch_buffer;
            let pixel_binding_size = pixel_batch.len() * std::mem::size_of::<Pixel>();
            self.queue
                .write_buffer(pixel_buffer, 0, bytemuck::cast_slice(pixel_batch));

            self.device.push_error_scope(wgpu::ErrorFilter::Validation);
            let mut lighting_encoder =
                self.device
                    .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                        label: Some("Lighting Encoder"),
                    });
            let lighting_layout = self.lighting_compute_pipeline.get_bind_group_layout(0);
            let lighting_bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                layout: &lighting_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: uniform_buffer.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: pixel_buffer_binding(pixel_buffer, pixel_binding_size),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: raytracing_depth_buffer.as_entire_binding(),
                    },
                ],
                label: Some("Lighting Bind Group"),
            });
            {
                let mut pass = lighting_encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                    label: Some("Lighting Compute Pass"),
                    timestamp_writes: None,
                });
                pass.set_pipeline(&self.lighting_compute_pipeline);
                pass.set_bind_group(0, &lighting_bind_group, &[]);
                pass.dispatch_workgroups(workgroups_for(end - start), 1, 1);
            }
            self.queue.submit(Some(lighting_encoder.finish()));
            if let Some(error) = task::block_on(self.device.pop_error_scope()) {
                panic!("WGPU validation failed in lighting batch {batch_index}: {error}");
            }

            self.device.push_error_scope(wgpu::ErrorFilter::Validation);
            let mut resolve_encoder =
                self.device
                    .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                        label: Some("Projection Resolve Encoder"),
                    });
            let resolve_layout = self
                .projection_resolve_compute_pipeline
                .get_bind_group_layout(0);
            let resolve_bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                layout: &resolve_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: uniform_buffer.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: pixel_buffer_binding(pixel_buffer, pixel_binding_size),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: img_buffer.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: projection_depth_buffer.as_entire_binding(),
                    },
                ],
                label: Some("Projection Resolve Bind Group"),
            });
            {
                let mut pass = resolve_encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                    label: Some("Projection Resolve Pass"),
                    timestamp_writes: None,
                });
                pass.set_pipeline(&self.projection_resolve_compute_pipeline);
                pass.set_bind_group(0, &resolve_bind_group, &[]);
                pass.dispatch_workgroups(workgroups_for(end - start), 1, 1);
            }
            self.queue.submit(Some(resolve_encoder.finish()));
            if let Some(error) = task::block_on(self.device.pop_error_scope()) {
                panic!("WGPU validation failed in projection resolve batch {batch_index}: {error}");
            }
        }

        self.device.push_error_scope(wgpu::ErrorFilter::Validation);
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("Image Encoder"),
            });

        encoder.copy_buffer_to_buffer(
            &img_buffer,
            0,
            &staging_buffer,
            0,
            (std::mem::size_of::<u32>() * buffer_size) as u64,
        );
        self.queue.submit(Some(encoder.finish()));
        if let Some(error) = task::block_on(self.device.pop_error_scope()) {
            panic!("WGPU validation failed during image readback encoding: {error}");
        }

        let buffer_slice = staging_buffer.slice(..);
        let (sender, receiver) = flume::bounded(1);
        buffer_slice.map_async(wgpu::MapMode::Read, move |v| sender.send(v).unwrap());
        let _ = self.device.poll(wgpu::PollType::wait());
        let pixel_data = task::block_on(async {
            if let Ok(Ok(())) = receiver.recv_async().await {
                let data = buffer_slice.get_mapped_range();
                let pixel_data: Vec<u8> = bytemuck::cast_slice(&data).to_vec();

                drop(data);
                staging_buffer.unmap();

                pixel_data
            } else {
                panic!("failed to run compute on gpu!")
            }
        });

        let presentation_started = Instant::now();
        self.texture
            .update(None, &pixel_data, self.canvas_width as usize * 4)
            .unwrap();
        self.last_frame_rgba = pixel_data;
        self.canvas.clear();
        self.canvas.copy(&self.texture, None, None).unwrap();
        draw_hud(&mut self.canvas, &self.hud);
        self.canvas.present();
        self.last_presentation_ms = presentation_started.elapsed().as_secs_f64() * 1000.0;
    }

    fn load_pixels(&mut self, new_pixels: Vec<Pixel>) {
        self.pixels.extend(new_pixels);
    }

    fn clear_scene(&mut self) {
        self.pixels.clear();
    }

    fn set_hud(&mut self, hud: HudState) {
        self.hud = hud;
    }

    fn readback_rgba(&self) -> Option<&[u8]> {
        Some(&self.last_frame_rgba)
    }

    fn last_presentation_time_ms(&self) -> Option<f64> {
        Some(self.last_presentation_ms)
    }

    fn diagnostics(&self) -> Option<RendererDiagnostics> {
        Some(self.diagnostics.clone())
    }

    fn resize(&mut self, width: u32, height: u32) {
        if width == 0 || height == 0 {
            return;
        }
        let limits = self.device.limits();
        if !framebuffer_fits_limits(
            width,
            height,
            limits.max_texture_dimension_2d,
            limits.max_storage_buffer_binding_size,
            limits.max_buffer_size,
        ) {
            eprintln!(
                "Ignoring resize to {}x{}: exceeds adapter texture or storage-buffer limits",
                width, height,
            );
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
        self.frame_buffers = FrameBuffers::new(&self.device, width as usize * height as usize);
        self.canvas_width = width as f32;
        self.canvas_height = height as f32;
        self.texture = texture;
    }
}

const COMPUTE_WORKGROUP_SIZE: usize = 64;
const MAX_BATCH_WORKGROUPS: u32 = 1024;

fn compute_workgroup_supported(max_size_x: u32, max_invocations: u32) -> bool {
    max_size_x >= COMPUTE_WORKGROUP_SIZE as u32 && max_invocations >= COMPUTE_WORKGROUP_SIZE as u32
}

fn workgroups_for(invocations: usize) -> u32 {
    invocations.div_ceil(COMPUTE_WORKGROUP_SIZE) as u32
}

fn max_pixel_batch_size(
    max_workgroups_per_dimension: u32,
    max_storage_buffer_binding_size: u32,
    max_buffer_size: u64,
) -> usize {
    let workgroup_capacity =
        max_workgroups_per_dimension.min(MAX_BATCH_WORKGROUPS) as usize * COMPUTE_WORKGROUP_SIZE;
    let max_binding_bytes = (max_storage_buffer_binding_size as u64).min(max_buffer_size);
    let storage_capacity = (max_binding_bytes / std::mem::size_of::<Pixel>() as u64) as usize;
    workgroup_capacity.min(storage_capacity)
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
        .and_then(|pixels| pixels.checked_mul(std::mem::size_of::<u32>() as u64))
    else {
        return false;
    };

    bytes <= max_storage_buffer_binding_size as u64 && bytes <= max_buffer_size
}

#[cfg(test)]
mod dispatch_tests {
    use super::{
        COMPUTE_WORKGROUP_SIZE, MAX_BATCH_WORKGROUPS, compute_workgroup_supported,
        framebuffer_fits_limits, max_pixel_batch_size, workgroups_for,
    };

    #[test]
    fn dispatch_rounds_up_without_losing_tail_invocations() {
        assert_eq!(workgroups_for(0), 0);
        assert_eq!(workgroups_for(1), 1);
        assert_eq!(workgroups_for(COMPUTE_WORKGROUP_SIZE), 1);
        assert_eq!(workgroups_for(COMPUTE_WORKGROUP_SIZE + 1), 2);
        assert_eq!(workgroups_for(129), 3);
    }

    #[test]
    fn batch_capacity_respects_both_device_limits() {
        let pixel_bytes = std::mem::size_of::<super::Pixel>();
        assert_eq!(
            max_pixel_batch_size(10, (pixel_bytes * 1000) as u32, u64::MAX),
            640
        );
        assert_eq!(
            max_pixel_batch_size(100, (pixel_bytes * 100) as u32, u64::MAX),
            100
        );
        assert_eq!(
            max_pixel_batch_size(100, u32::MAX, (pixel_bytes * 50) as u64),
            50
        );
    }

    #[test]
    fn large_scenes_are_split_into_bounded_dispatch_batches() {
        let batch_size = max_pixel_batch_size(u32::MAX, u32::MAX, u64::MAX);
        assert_eq!(
            batch_size,
            MAX_BATCH_WORKGROUPS as usize * COMPUTE_WORKGROUP_SIZE
        );
        assert_eq!(workgroups_for(batch_size), MAX_BATCH_WORKGROUPS);
        assert!(383_941usize.div_ceil(batch_size) > 1);
    }

    #[test]
    fn workgroup_size_is_checked_against_adapter_limits() {
        assert!(compute_workgroup_supported(64, 64));
        assert!(compute_workgroup_supported(256, 256));
        assert!(!compute_workgroup_supported(32, 256));
        assert!(!compute_workgroup_supported(256, 32));
    }

    #[test]
    fn framebuffer_respects_texture_and_storage_limits() {
        assert!(framebuffer_fits_limits(
            800, 600, 4096, 8_000_000, 16_000_000
        ));
        assert!(!framebuffer_fits_limits(
            5000, 600, 4096, 8_000_000, 16_000_000
        ));
        assert!(!framebuffer_fits_limits(
            800, 600, 4096, 1_000_000, 16_000_000
        ));
        assert!(!framebuffer_fits_limits(
            0, 600, 4096, 8_000_000, 16_000_000
        ));
    }

    #[test]
    fn each_shader_uses_guarded_one_dimensional_pixel_dispatch() {
        for shader in [
            include_str!("raytracing_shader.wesl"),
            include_str!("lighting_shader.wesl"),
            include_str!("projection_shader.wesl"),
            include_str!("projection_resolve_shader.wesl"),
        ] {
            assert!(shader.contains("@workgroup_size(64, 1, 1)"));
            let guard = shader.find("if (index >= arrayLength(&pixels))").unwrap();
            let access = shader.find("let pixel = pixels[index];").unwrap();
            assert!(guard < access, "pixel access must follow its bounds guard");
        }

        let raytracing = include_str!("raytracing_shader.wesl");
        assert!(raytracing.contains("atomicMax(&depth_buffer[depth_index]"));
        assert!(!raytracing.contains("while (true)"));
        assert!(!raytracing.contains("atomicCompareExchangeWeak"));

        let projection = include_str!("projection_shader.wesl");
        assert!(projection.contains("atomicMax(&depth_buffer[depth_index]"));
        assert!(!projection.contains("while (true)"));
        assert!(!projection.contains("atomicCompareExchangeWeak"));

        let lighting = include_str!("lighting_shader.wesl");
        assert!(lighting.contains("array<atomic<u32>>"));
        assert!(lighting.contains("atomicLoad(&depth_buffer[depth_index])"));
        assert!(lighting.contains("ordered_bits_to_float(depth_key)"));

        let resolve = include_str!("projection_resolve_shader.wesl");
        assert!(resolve.contains("atomicLoad(&depth_buffer[depth_index])"));
        assert!(resolve.contains("atomicStore(&img[depth_index]"));
        assert!(!resolve.contains("while (true)"));
    }

    fn ordered_float_key(value: f32) -> u32 {
        let bits = value.to_bits();
        if (bits & 0x8000_0000) != 0 {
            !bits
        } else {
            bits ^ 0x8000_0000
        }
    }

    #[test]
    fn ordered_float_keys_preserve_numeric_depth_order() {
        let values = [
            f32::NEG_INFINITY,
            -10_000.0,
            -1.0,
            -0.0,
            0.0,
            1.0,
            10_000.0,
            f32::INFINITY,
        ];
        let keys: Vec<u32> = values
            .iter()
            .map(|value| ordered_float_key(*value))
            .collect();
        assert!(keys[0] > 0, "zero must remain an unused-depth sentinel");
        assert!(keys.windows(2).all(|pair| pair[0] < pair[1]));
    }
}

fn create_uniform_buffer(device: &wgpu::Device, uniforms: Uniforms) -> wgpu::Buffer {
    device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("Uniform Buffer"),
        contents: bytemuck::cast_slice(&[uniforms]),
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
    })
}

fn check_validation_scope(device: &wgpu::Device, context: &str) {
    if let Some(error) = task::block_on(device.pop_error_scope()) {
        panic!("{context}: {error}");
    }
}

fn pixel_buffer_binding(buffer: &wgpu::Buffer, size: usize) -> wgpu::BindingResource<'_> {
    wgpu::BindingResource::Buffer(wgpu::BufferBinding {
        buffer,
        offset: 0,
        size: Some(
            std::num::NonZeroU64::new(size as u64).expect("pixel binding must be non-empty"),
        ),
    })
}

fn create_pixel_buffer(device: &wgpu::Device, size: usize) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("Pixel Buffer"),
        size: size as u64,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn create_depth_buffer(device: &wgpu::Device, size: usize) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("Depth Buffer"),
        size: (std::mem::size_of::<f32>() * size) as u64,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn create_image_buffer(device: &wgpu::Device, size: usize) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("Image Buffer"),
        size: (std::mem::size_of::<u32>() * size) as u64,
        usage: wgpu::BufferUsages::STORAGE
            | wgpu::BufferUsages::COPY_DST
            | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    })
}

fn create_staging_buffer(device: &wgpu::Device, size: usize) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("Image Buffer"),
        size: (std::mem::size_of::<u32>() * size) as u64,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

async fn request_device(adapter: &wgpu::Adapter) -> Result<(wgpu::Device, wgpu::Queue), String> {
    adapter
        .request_device(&wgpu::DeviceDescriptor {
            label: None,
            required_features: wgpu::Features::default(),
            required_limits: wgpu::Limits {
                max_texture_dimension_1d: 4096,
                max_texture_dimension_2d: 4096,
                ..wgpu::Limits::default()
            },
            memory_hints: wgpu::MemoryHints::Performance,
            trace: wgpu::Trace::Off,
        })
        .await
        .map_err(|error| format!("Could not create the legacy WGPU device: {error}"))
}

fn create_shader_module(label: &str, device: &wgpu::Device, source: &str) -> wgpu::ShaderModule {
    device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(label),
        source: wgpu::ShaderSource::Wgsl(source.into()),
    })
}
