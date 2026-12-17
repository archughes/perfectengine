use sdl2::{pixels::PixelFormatEnum, render::TextureCreator, video::WindowContext};

use std::ops::{Add, Mul, Sub};

/// Renderer-local vector so this module can also be included by standalone
/// benchmark binaries that do not expose the application geometry module.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SurfelVec3 {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

impl SurfelVec3 {
    pub const fn new(x: f32, y: f32, z: f32) -> Self {
        Self { x, y, z }
    }

    pub fn dot(self, rhs: Self) -> f32 {
        self.x * rhs.x + self.y * rhs.y + self.z * rhs.z
    }

    pub fn length(self) -> f32 {
        self.dot(self).sqrt()
    }

    pub fn normalized(self) -> Option<Self> {
        let length = self.length();
        if !length.is_finite() || length <= f32::EPSILON {
            None
        } else {
            Some(self * (1.0 / length))
        }
    }
}

impl Add for SurfelVec3 {
    type Output = Self;

    fn add(self, rhs: Self) -> Self::Output {
        Self::new(self.x + rhs.x, self.y + rhs.y, self.z + rhs.z)
    }
}

impl Sub for SurfelVec3 {
    type Output = Self;

    fn sub(self, rhs: Self) -> Self::Output {
        Self::new(self.x - rhs.x, self.y - rhs.y, self.z - rhs.z)
    }
}

impl Mul<f32> for SurfelVec3 {
    type Output = Self;

    fn mul(self, rhs: f32) -> Self::Output {
        Self::new(self.x * rhs, self.y * rhs, self.z * rhs)
    }
}
use crate::types::{
    light::Light,
    pixel::Pixel,
    renderer::Renderer,
    view_state::ViewState,
};
use super::operations::Operations;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RenderSurfel {
    pub position: SurfelVec3,
    pub normal: SurfelVec3,
    pub radius: f32,
    pub color: [f32; 4],
}

pub struct SurfelRenderer<'a> {
    canvas: sdl2::render::Canvas<sdl2::video::Window>,
    #[allow(dead_code)]
    texture_creator: &'a TextureCreator<WindowContext>,
    texture: sdl2::render::Texture<'a>,
    surfels: Vec<RenderSurfel>,
    canvas_width: u32,
    canvas_height: u32,
    depth_buffer: Vec<f32>,
    color_buffer: Vec<[u8; 4]>,
    frame_rgba: Vec<u8>,
}

impl SurfelRenderer<'_> {
    #[allow(dead_code)]
    pub fn new<'a>(
        canvas: sdl2::render::Canvas<sdl2::video::Window>,
        texture_creator: &'a TextureCreator<WindowContext>,
        surfels: Vec<RenderSurfel>,
    ) -> SurfelRenderer<'a> {
        let (canvas_width, canvas_height) = canvas.output_size().unwrap();
        let texture = texture_creator
            .create_texture_streaming(PixelFormatEnum::RGBA8888, canvas_width, canvas_height)
            .unwrap();

        let pixel_count = canvas_width as usize * canvas_height as usize;
        SurfelRenderer {
            canvas,
            texture_creator,
            texture,
            surfels,
            canvas_width,
            canvas_height,
            depth_buffer: vec![f32::NEG_INFINITY; pixel_count],
            color_buffer: vec![[0; 4]; pixel_count],
            frame_rgba: Vec::with_capacity(pixel_count * 4),
        }
    }
}

impl Renderer<'_> for SurfelRenderer<'_> {
    fn render(&mut self, view_state: &ViewState, light: &Light) {
        render_surfel_frame_into(
            &self.surfels,
            view_state,
            light,
            self.canvas_width,
            self.canvas_height,
            &mut self.depth_buffer,
            &mut self.color_buffer,
            &mut self.frame_rgba,
        );

        self.texture
            .update(None, &self.frame_rgba, self.canvas_width as usize * 4)
            .unwrap();
        self.canvas.clear();
        self.canvas.copy(&self.texture, None, None).unwrap();
        self.canvas.present();
    }

    fn load_pixels(&mut self, new_pixels: Vec<Pixel>) {
        self.surfels.extend(new_pixels.into_iter().map(|pixel| RenderSurfel {
            position: SurfelVec3::new(pixel.x, pixel.y, pixel.z),
            normal: SurfelVec3::new(0.0, 0.0, 1.0),
            radius: pixel.size_factor.abs().max(1.0e-4) * 0.5,
            color: [pixel.r, pixel.g, pixel.b, pixel.a],
        }));
    }

    fn resize(&mut self, width: u32, height: u32) {
        self.canvas_width = width;
        self.canvas_height = height;
        let pixel_count = width as usize * height as usize;
        self.depth_buffer.resize(pixel_count, f32::NEG_INFINITY);
        self.color_buffer.resize(pixel_count, [0; 4]);
        self.frame_rgba.clear();
        self.frame_rgba.reserve(pixel_count.saturating_mul(4));
        self.texture = self
            .texture_creator
            .create_texture_streaming(PixelFormatEnum::RGBA8888, width, height)
            .unwrap();
    }
}

#[allow(dead_code)]
pub(crate) fn render_surfel_frame(
    surfels: &[RenderSurfel],
    view_state: &ViewState,
    light: &Light,
    canvas_width: u32,
    canvas_height: u32,
) -> Vec<u8> {
    let pixel_count = canvas_width as usize * canvas_height as usize;
    let mut depth_buffer = vec![f32::NEG_INFINITY; pixel_count];
    let mut color_buffer = vec![[0u8; 4]; pixel_count];
    let mut rgba = Vec::with_capacity(pixel_count * 4);
    render_surfel_frame_into(
        surfels,
        view_state,
        light,
        canvas_width,
        canvas_height,
        &mut depth_buffer,
        &mut color_buffer,
        &mut rgba,
    );
    rgba
}

fn render_surfel_frame_into(
    surfels: &[RenderSurfel],
    view_state: &ViewState,
    light: &Light,
    canvas_width: u32,
    canvas_height: u32,
    depth_buffer: &mut [f32],
    color_buffer: &mut [[u8; 4]],
    rgba: &mut Vec<u8>,
) {
    let pixel_count = canvas_width as usize * canvas_height as usize;
    if canvas_width == 0 || canvas_height == 0 {
        rgba.clear();
        return;
    }
    assert_eq!(depth_buffer.len(), pixel_count);
    assert_eq!(color_buffer.len(), pixel_count);
    depth_buffer.fill(f32::NEG_INFINITY);
    color_buffer.fill([0; 4]);
    let object_angles = SurfelVec3::new(view_state.angle_x, view_state.angle_y, view_state.angle_z);
    let camera_angles = SurfelVec3::new(
        -view_state.c_angle_x,
        -view_state.c_angle_y,
        -view_state.c_angle_z,
    );
    // Build the two rotation matrices once per frame; do not evaluate six
    // trigonometric functions for every surfel and tangent vector.
    let object_rotation = Rotation3::from_euler(object_angles);
    let camera_rotation = Rotation3::from_euler(camera_angles);
    let scale_factor = view_state.scale / (view_state.camera_z - view_state.ref_z);
    if !scale_factor.is_finite() || scale_factor == 0.0 {
        rgba.clear();
        rgba.resize(pixel_count.saturating_mul(4), 0);
        return;
    }

    for surfel in surfels {
        if !surfel.radius.is_finite() || surfel.radius <= 0.0 {
            continue;
        }
        let Some(normal) = surfel.normal.normalized() else {
            continue;
        };
        let Some(world_normal) = object_rotation.apply(normal).normalized() else {
            continue;
        };
        if !surfel.position.x.is_finite()
            || !surfel.position.y.is_finite()
            || !surfel.position.z.is_finite()
        {
            continue;
        }

        let rotated_position = object_rotation.apply(surfel.position);
        let world_position = rotated_position
            + SurfelVec3::new(view_state.ref_x, view_state.ref_y, view_state.ref_z);
        // Match the established CPU renderer: camera translation is applied
        // after camera rotation, while the depth offset is applied before it.
        let camera_position = camera_rotation.apply(SurfelVec3::new(
            world_position.x,
            world_position.y,
            world_position.z - view_state.camera_z,
        )) + SurfelVec3::new(
            view_state.camera_x,
            view_state.camera_y,
            view_state.camera_z,
        );

        if view_state.camera_z - camera_position.z < view_state.z_offset {
            continue;
        }

        let center = Operations::project(
            (camera_position.x, camera_position.y, camera_position.z),
            scale_factor,
            canvas_width as f32,
            canvas_height as f32,
        );
        let center_x = center.0 as f32 + 0.5;
        let center_y = center.1 as f32 + 0.5;

        let helper = if normal.x.abs() < 0.8 {
            SurfelVec3::new(1.0, 0.0, 0.0)
        } else {
            SurfelVec3::new(0.0, 1.0, 0.0)
        };
        let Some(tangent) = cross(normal, helper).normalized() else {
            continue;
        };
        let Some(bitangent) = cross(normal, tangent).normalized() else {
            continue;
        };

        let tangent_world = object_rotation.apply(tangent * surfel.radius);
        let bitangent_world = object_rotation.apply(bitangent * surfel.radius);
        let tangent_camera = camera_rotation.apply(tangent_world);
        let bitangent_camera = camera_rotation.apply(bitangent_world);
        let axis_u = (
            tangent_camera.x * scale_factor,
            -tangent_camera.y * scale_factor,
        );
        let axis_v = (
            bitangent_camera.x * scale_factor,
            -bitangent_camera.y * scale_factor,
        );
        let determinant = axis_u.0 * axis_v.1 - axis_u.1 * axis_v.0;

        // Near edge-on disks can have a nonzero determinant but a subpixel
        // minor axis. Pixel-center sampling then makes them blink or vanish
        // with small changes in rotation. Use a stable one-pixel line support
        // for these grazing-angle cases.
        let covariance_xx = axis_u.0 * axis_u.0 + axis_v.0 * axis_v.0;
        let covariance_xy = axis_u.0 * axis_u.1 + axis_v.0 * axis_v.1;
        let covariance_yy = axis_u.1 * axis_u.1 + axis_v.1 * axis_v.1;
        let trace = covariance_xx + covariance_yy;
        let discriminant = ((covariance_xx - covariance_yy).powi(2)
            + 4.0 * covariance_xy * covariance_xy)
            .sqrt();
        let major_length_sq = (0.5 * (trace + discriminant)).max(0.0);
        let major_length = major_length_sq.sqrt();
        let minor_radius = determinant.abs() / major_length.max(1.0e-8);
        let use_line_support = determinant.abs() <= 1.0e-5 || minor_radius < 0.5;
        let major_angle = 0.5 * (2.0 * covariance_xy).atan2(covariance_xx - covariance_yy);
        let line_axis = (
            major_angle.cos() * major_length,
            major_angle.sin() * major_length,
        );

        let extent_x = (axis_u.0.abs() + axis_v.0.abs())
            .max(0.5)
            .min(canvas_width as f32);
        let extent_y = (axis_u.1.abs() + axis_v.1.abs())
            .max(0.5)
            .min(canvas_height as f32);
        let min_x = ((center_x - extent_x).floor() as i32).max(0);
        let max_x = ((center_x + extent_x).ceil() as i32).min(canvas_width as i32 - 1);
        let min_y = ((center_y - extent_y).floor() as i32).max(0);
        let max_y = ((center_y + extent_y).ceil() as i32).min(canvas_height as i32 - 1);
        if min_x > max_x || min_y > max_y {
            continue;
        }

        let lit_color = shade_surfel(world_position, world_normal, surfel.color, light);
        let line_length_sq = major_length_sq.max(1.0e-8);

        for y in min_y..=max_y {
            for x in min_x..=max_x {
                let dx = x as f32 + 0.5 - center_x;
                let dy = y as f32 + 0.5 - center_y;
                let inside = if !use_line_support {
                    let u = (dx * axis_v.1 - dy * axis_v.0) / determinant;
                    let v = (axis_u.0 * dy - axis_u.1 * dx) / determinant;
                    u * u + v * v <= 1.0
                } else {
                    let t = (dx * line_axis.0 + dy * line_axis.1) / line_length_sq;
                    let clamped_t = t.clamp(-1.0, 1.0);
                    let nearest_x = clamped_t * line_axis.0;
                    let nearest_y = clamped_t * line_axis.1;
                    let ex = dx - nearest_x;
                    let ey = dy - nearest_y;
                    t.abs() <= 1.0 && ex * ex + ey * ey <= 0.25
                };

                if !inside {
                    continue;
                }
                let index = y as usize * canvas_width as usize + x as usize;
                if camera_position.z > depth_buffer[index] {
                    depth_buffer[index] = camera_position.z;
                    color_buffer[index] = lit_color;
                }
            }
        }
    }

    rgba.clear();
    for color in color_buffer.iter() {
        rgba.extend_from_slice(color);
    }
}

#[derive(Clone, Copy, Debug)]
struct Rotation3 {
    rows: [[f32; 3]; 3],
}

impl Rotation3 {
    fn from_euler(angles: SurfelVec3) -> Self {
        let (sin_x, cos_x) = angles.x.sin_cos();
        let (sin_y, cos_y) = angles.y.sin_cos();
        let (sin_z, cos_z) = angles.z.sin_cos();

        Self {
            rows: [
                [
                    cos_z * cos_y,
                    cos_z * sin_y * sin_x - sin_z * cos_x,
                    cos_z * sin_y * cos_x + sin_z * sin_x,
                ],
                [
                    sin_z * cos_y,
                    sin_z * sin_y * sin_x + cos_z * cos_x,
                    sin_z * sin_y * cos_x - cos_z * sin_x,
                ],
                [
                    -sin_y,
                    cos_y * sin_x,
                    cos_y * cos_x,
                ],
            ],
        }
    }

    fn apply(self, value: SurfelVec3) -> SurfelVec3 {
        SurfelVec3::new(
            self.rows[0][0] * value.x + self.rows[0][1] * value.y + self.rows[0][2] * value.z,
            self.rows[1][0] * value.x + self.rows[1][1] * value.y + self.rows[1][2] * value.z,
            self.rows[2][0] * value.x + self.rows[2][1] * value.y + self.rows[2][2] * value.z,
        )
    }
}

fn cross(left: SurfelVec3, right: SurfelVec3) -> SurfelVec3 {
    SurfelVec3::new(
        left.y * right.z - left.z * right.y,
        left.z * right.x - left.x * right.z,
        left.x * right.y - left.y * right.x,
    )
}

fn shade_surfel(position: SurfelVec3, normal: SurfelVec3, color: [f32; 4], light: &Light) -> [u8; 4] {
    let to_light = SurfelVec3::new(light.x, light.y, light.z) - position;
    let distance = to_light.length().max(1.0);
    let diffuse = to_light
        .normalized()
        .map(|direction| normal.dot(direction).max(0.0))
        .unwrap_or(1.0);
    let attenuation = (light.intensity.max(0.0) / distance).clamp(0.0, 1.0);
    let brightness = 0.18 + 0.82 * diffuse * attenuation;
    let red = (color[0] * brightness).clamp(0.0, 1.0);
    let green = (color[1] * brightness).clamp(0.0, 1.0);
    let blue = (color[2] * brightness).clamp(0.0, 1.0);
    let alpha = color[3].clamp(0.0, 1.0);

    [
        (alpha * 255.0) as u8,
        (blue * 255.0) as u8,
        (green * 255.0) as u8,
        (red * 255.0) as u8,
    ]
}

#[cfg(test)]
mod tests {
    use super::{RenderSurfel, Rotation3, SurfelVec3, render_surfel_frame};
    use crate::graphics::operations::Operations;
    use crate::types::{light::Light, view_state::ViewState};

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

    fn light() -> Light {
        Light { x: 0.0, y: 0.0, z: 10.0, intensity: 10.0 }
    }

    fn surfel(normal: SurfelVec3, z: f32) -> RenderSurfel {
        RenderSurfel {
            position: SurfelVec3::new(0.0, 0.0, z),
            normal,
            radius: 2.0,
            color: [1.0, 0.0, 0.0, 1.0],
        }
    }

    fn occupied_pixels(frame: &[u8]) -> usize {
        frame.chunks_exact(4).filter(|pixel| pixel[0] > 0).count()
    }

    #[test]
    fn precomputed_rotation_matches_the_existing_euler_order() {
        let angles = SurfelVec3::new(0.37, -0.52, 0.91);
        let rotation = Rotation3::from_euler(angles);
        for value in [
            SurfelVec3::new(1.0, 2.0, 3.0),
            SurfelVec3::new(-0.5, 4.0, 0.25),
            SurfelVec3::new(0.0, -2.0, 1.0),
        ] {
            let expected = Operations::rotate(
                (value.x, value.y, value.z),
                (angles.x, angles.y, angles.z),
            );
            let actual = rotation.apply(value);
            assert!((actual.x - expected.0).abs() < 1.0e-5);
            assert!((actual.y - expected.1).abs() < 1.0e-5);
            assert!((actual.z - expected.2).abs() < 1.0e-5);
        }
    }

    #[test]
    fn empty_scene_is_transparent() {
        let frame = render_surfel_frame(&[], &view_state(), &light(), 16, 16);
        assert_eq!(frame, vec![0; 16 * 16 * 4]);
    }

    #[test]
    fn front_facing_surfel_renders_a_filled_disk() {
        let frame = render_surfel_frame(
            &[surfel(SurfelVec3::new(0.0, 0.0, 1.0), 0.0)],
            &view_state(),
            &light(),
            16,
            16,
        );
        assert!(occupied_pixels(&frame) > 4);
    }

    #[test]
    fn edge_on_surfel_keeps_a_thin_projected_support() {
        let frame = render_surfel_frame(
            &[surfel(SurfelVec3::new(1.0, 0.0, 0.0), 0.0)],
            &view_state(),
            &light(),
            16,
            16,
        );
        let occupied = occupied_pixels(&frame);
        assert!(occupied >= 2);
        assert!(occupied <= 8);
    }

    #[test]
    fn near_edge_on_diagonal_surfel_keeps_subpixel_support() {
        let normal = SurfelVec3::new(-0.5, 0.866_025, 0.01);
        let frame = render_surfel_frame(
            &[surfel(normal, 0.0)],
            &view_state(),
            &light(),
            16,
            16,
        );
        assert!(
            occupied_pixels(&frame) > 1,
            "near-edge-on surfel vanished because its projected minor radius was subpixel"
        );
    }

    #[test]
    fn surfel_normals_affect_diffuse_lighting() {
        let front = render_surfel_frame(
            &[surfel(SurfelVec3::new(0.0, 0.0, 1.0), 0.0)],
            &view_state(),
            &light(),
            16,
            16,
        );
        let back = render_surfel_frame(
            &[surfel(SurfelVec3::new(0.0, 0.0, -1.0), 0.0)],
            &view_state(),
            &light(),
            16,
            16,
        );
        let front_red = front.chunks_exact(4).map(|pixel| pixel[3]).max().unwrap();
        let back_red = back.chunks_exact(4).map(|pixel| pixel[3]).max().unwrap();
        assert!(front_red > back_red);
    }
}
