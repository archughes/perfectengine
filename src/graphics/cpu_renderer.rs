use std::time::Instant;
use sdl2::{pixels::PixelFormatEnum, render::TextureCreator, video::WindowContext};
use crate::{
    graphics::hud::draw_hud,
    types::{
        hud::HudState,
        light::Light,
        pixel::Pixel,
        renderer::Renderer,
        view_state::ViewState,
    },
};
use super::operations::Operations;

pub struct CpuRenderer<'a> {
    canvas: sdl2::render::Canvas<sdl2::video::Window>,
    // Used by resize in the interactive app; the benchmark target never resizes.
    #[allow(dead_code)]
    texture_creator: &'a TextureCreator<WindowContext>,
    texture: sdl2::render::Texture<'a>,
    pixels: Vec<Pixel>,
    canvas_width: u32,
    canvas_height: u32,
    last_presentation_ms: f64,
    hud: HudState,
}

impl CpuRenderer<'_> {
    pub fn new<'a>(
        canvas: sdl2::render::Canvas<sdl2::video::Window>,
        texture_creator: &'a TextureCreator<WindowContext>,
    ) -> CpuRenderer<'a> {
        let (canvas_width, canvas_height) = canvas.output_size().unwrap();
        let texture = texture_creator
            .create_texture_streaming(PixelFormatEnum::RGBA8888, canvas_width, canvas_height)
            .unwrap();

        CpuRenderer {
            canvas,
            texture_creator,
            texture,
            pixels: Vec::new(),
            canvas_width,
            canvas_height,
            last_presentation_ms: 0.0,
            hud: HudState::default(),
        }
    }
}

impl Renderer<'_> for CpuRenderer<'_> {
    fn render(&mut self, view_state: &ViewState, light: &Light) {
        let pixel_data = render_cpu_frame(
            &self.pixels,
            view_state,
            light,
            self.canvas_width,
            self.canvas_height,
        );

        let presentation_started = Instant::now();
        self.texture
            .update(None, &pixel_data, self.canvas_width as usize * 4)
            .unwrap();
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

    fn last_presentation_time_ms(&self) -> Option<f64> {
        Some(self.last_presentation_ms)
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
                eprintln!("Ignoring CPU Pixel resize to {}x{}: {error}", width, height);
                return;
            }
        };
        self.texture = texture;
        self.canvas_width = width;
        self.canvas_height = height;
    }
}

/// Renders a legacy Pixel frame into an off-screen RGBA buffer.
/// Exposed for benchmark and image-comparison clients that need the exact CPU reference path.
pub fn render_cpu_frame(
    pixels: &[Pixel],
    view_state: &ViewState,
    light: &Light,
    canvas_width: u32,
    canvas_height: u32,
) -> Vec<u8> {
    let size = canvas_width as usize * canvas_height as usize;
    let mut pixel_map: Vec<i32> = vec![-1; size];
    let mut pixel_transformations: Vec<(f32, f32, f32)> =
        Vec::with_capacity(pixels.len());
    let mut depth_buffer = vec![-f32::INFINITY; size];

    for (i, pixel) in pixels.iter().enumerate() {
        let mut transformed_pixel = Operations::rotate(
            (pixel.x, pixel.y, pixel.z),
            (view_state.angle_x, view_state.angle_y, view_state.angle_z),
        );
        transformed_pixel.0 += view_state.ref_x;
        transformed_pixel.1 += view_state.ref_y;
        transformed_pixel.2 += view_state.ref_z;

        // This array shares the source-pixel index space used by pixel_map.
        pixel_transformations.push(transformed_pixel);

        let mut positioned_pixel = Operations::rotate(
            (
                transformed_pixel.0,
                transformed_pixel.1,
                transformed_pixel.2 - view_state.camera_z,
            ),
            (
                -view_state.c_angle_x,
                -view_state.c_angle_y,
                -view_state.c_angle_z,
            ),
        );

        positioned_pixel.0 += view_state.camera_x;
        positioned_pixel.1 += view_state.camera_y;
        positioned_pixel.2 += view_state.camera_z;

        if view_state.camera_z - positioned_pixel.2 < view_state.z_offset {
            continue;
        }

        let scale_factor = view_state.scale / (view_state.camera_z - view_state.ref_z);
        let projected = Operations::project(
            positioned_pixel,
            scale_factor,
            canvas_width as f32,
            canvas_height as f32,
        );
        let block_size = (scale_factor * pixel.size_factor).ceil() as i32;

        Operations::draw_pixel(
            &mut pixel_map,
            &mut depth_buffer,
            canvas_width as i32,
            canvas_height as i32,
            projected.0,
            projected.1,
            block_size,
            positioned_pixel.2,
            i as u32,
        );
    }

    pixel_map
        .iter()
        .flat_map(|&index| {
            if index == -1 {
                return vec![0, 0, 0, 0];
            }

            let index = index as usize;
            let pixel = pixels[index];
            let lit_color = Operations::apply_lighting(
                pixel_transformations[index],
                (pixel.r, pixel.g, pixel.b),
                (light.x, light.y, light.z),
                light.intensity,
            );

            vec![
                (pixel.a * 255.0) as u8,
                (lit_color.0 * 255.0) as u8,
                (lit_color.1 * 255.0) as u8,
                (lit_color.2 * 255.0) as u8,
            ]
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::render_cpu_frame;
    use crate::types::{
        light::Light,
        pixel::Pixel,
        view_state::ViewState,
    };

    fn view_state() -> ViewState {
        ViewState {
            angle_x: 0.0,
            angle_y: 0.0,
            angle_z: 0.0,
            c_angle_x: 0.0,
            c_angle_y: 0.0,
            c_angle_z: 0.0,
            l_angle_x: 0.0,
            l_angle_y: 0.0,
            l_angle_z: 0.0,
            camera_x: 0.0,
            camera_y: 0.0,
            camera_z: 10.0,
            ref_x: 0.0,
            ref_y: 0.0,
            ref_z: 0.0,
            z_offset: 1.0,
            scale: 10.0,
        }
    }

    fn pixel(x: f32, z: f32, r: f32, g: f32, b: f32) -> Pixel {
        Pixel {
            id: 1,
            x,
            y: 0.0,
            z,
            r,
            g,
            b,
            a: 1.0,
            size_factor: 1.0,
        }
    }

    #[test]
    fn empty_scene_is_fully_transparent() {
        let output = render_cpu_frame(
            &[],
            &view_state(),
            &Light {
                x: 0.0,
                y: 0.0,
                z: 10.0,
                intensity: 10.0,
            },
            2,
            2,
        );
        assert_eq!(output, vec![0; 2 * 2 * 4]);
    }

    #[test]
    fn sample_transform_lookup_uses_source_pixel_index() {
        let pixels = [
            pixel(100.0, 0.0, 0.0, 1.0, 0.0),
            pixel(0.0, 0.0, 1.0, 0.0, 0.0),
        ];
        let mut view = view_state();
        view.ref_x = 2.0;
        let output = render_cpu_frame(
            &pixels,
            &view,
            &Light {
                x: 2.0,
                y: 0.0,
                z: 10.0,
                intensity: 10.0,
            },
            8,
            8,
        );

        let offset = (4 * 8 + 6) * 4;
        assert_eq!(&output[offset..offset + 4], &[255, 0, 0, 255]);
    }

    #[test]
    fn overlapping_samples_keep_the_nearer_depth() {
        let pixels = [
            pixel(0.0, -1.0, 1.0, 0.0, 0.0),
            pixel(0.0, 1.0, 0.0, 1.0, 0.0),
        ];
        let output = render_cpu_frame(
            &pixels,
            &view_state(),
            &Light {
                x: 0.0,
                y: 0.0,
                z: 10.0,
                intensity: 100.0,
            },
            8,
            8,
        );

        let offset = (4 * 8 + 4) * 4;
        assert_eq!(&output[offset..offset + 4], &[255, 0, 255, 0]);
    }
}
