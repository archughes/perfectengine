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
use crate::{
    graphics::hud::draw_hud,
    types::{
        hud::HudState,
        light::{Light, LightingModel},
        pixel::Pixel,
        renderer::Renderer,
        view_state::ViewState,
    },
};
use super::operations::Operations;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RenderSurfel {
    pub position: SurfelVec3,
    pub normal: SurfelVec3,
    pub radius: f32,
    pub color: [f32; 4],
}

/// Geometry-facing surfel input that retains stable material identity until
/// the shared material table is resolved at the renderer boundary.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MaterialRenderSurfel {
    pub position: SurfelVec3,
    pub normal: SurfelVec3,
    pub radius: f32,
    pub material_id: crate::types::material::MaterialId,
}

/// Fully resolved renderer input. Material parameters remain separate from
/// base color so later CPU/GPU shading stages do not need to reconstruct them
/// from packed RGBA values.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ResolvedMaterialSurfel {
    pub material_id: crate::types::material::MaterialId,
    pub position: SurfelVec3,
    pub normal: SurfelVec3,
    pub radius: f32,
    pub base_color: [f32; 3],
    pub opacity: f32,
    pub roughness: f32,
    pub metallic: f32,
    pub specular: f32,
}

/// Resolves stable material IDs once, retaining every validated material
/// parameter in a renderer-facing record.
pub fn resolve_material_surfel_records(
    surfels: impl IntoIterator<Item = MaterialRenderSurfel>,
    materials: &crate::types::material::MaterialTable,
) -> Vec<ResolvedMaterialSurfel> {
    surfels.into_iter().map(|surfel| {
        let material = materials.resolve(surfel.material_id);
        let material_id = if materials.get(surfel.material_id).is_some() {
            surfel.material_id
        } else {
            crate::types::material::MaterialId(0)
        };
        ResolvedMaterialSurfel {
            material_id,
            position: surfel.position,
            normal: surfel.normal,
            radius: surfel.radius,
            base_color: material.base_color(),
            opacity: material.opacity(),
            roughness: material.roughness(),
            metallic: material.metallic(),
            specular: material.specular(),
        }
    }).collect()
}

/// Compatibility adapter for legacy renderers and fixtures that still accept
/// only RGBA. New material-aware paths should consume the resolved records.
pub fn resolve_material_surfels(
    surfels: impl IntoIterator<Item = MaterialRenderSurfel>,
    materials: &crate::types::material::MaterialTable,
) -> Vec<RenderSurfel> {
    resolve_material_surfel_records(surfels, materials).into_iter().map(|surfel| {
        RenderSurfel {
            position: surfel.position,
            normal: surfel.normal,
            radius: surfel.radius,
            color: [
                surfel.base_color[0],
                surfel.base_color[1],
                surfel.base_color[2],
                surfel.opacity,
            ],
        }
    }).collect()
}

#[derive(Clone, Copy, Debug)]
struct PreparedSurfel {
    material_id: crate::types::material::MaterialId,
    position: SurfelVec3,
    normal: SurfelVec3,
    tangent: SurfelVec3,
    bitangent: SurfelVec3,
    radius: f32,
    color: [f32; 4],
    roughness: f32,
    metallic: f32,
    specular: f32,
}

impl PreparedSurfel {
    fn from_render_surfel(surfel: RenderSurfel) -> Option<Self> {
        Self::from_material_values(
            crate::types::material::MaterialId(0),
            surfel.position,
            surfel.normal,
            surfel.radius,
            surfel.color,
            1.0,
            0.0,
            0.0,
        )
    }

    fn from_resolved_material_surfel(surfel: ResolvedMaterialSurfel) -> Option<Self> {
        let parameters = [
            surfel.base_color[0],
            surfel.base_color[1],
            surfel.base_color[2],
            surfel.opacity,
            surfel.roughness,
            surfel.metallic,
            surfel.specular,
        ];
        if !parameters.iter().all(|value| {
            value.is_finite() && (0.0..=1.0).contains(value)
        }) {
            return None;
        }
        Self::from_material_values(
            surfel.material_id,
            surfel.position,
            surfel.normal,
            surfel.radius,
            [
                surfel.base_color[0],
                surfel.base_color[1],
                surfel.base_color[2],
                surfel.opacity,
            ],
            surfel.roughness,
            surfel.metallic,
            surfel.specular,
        )
    }

    fn from_material_values(
        material_id: crate::types::material::MaterialId,
        position: SurfelVec3,
        source_normal: SurfelVec3,
        radius: f32,
        color: [f32; 4],
        roughness: f32,
        metallic: f32,
        specular: f32,
    ) -> Option<Self> {
        if !position.x.is_finite()
            || !position.y.is_finite()
            || !position.z.is_finite()
            || !radius.is_finite()
            || radius <= 0.0
            || !color.iter().all(|value| value.is_finite())
            || ![roughness, metallic, specular].iter().all(|value| {
                value.is_finite() && (0.0..=1.0).contains(value)
            })
        {
            return None;
        }

        let normal = source_normal.normalized()?;
        let helper = if normal.x.abs() < 0.8 {
            SurfelVec3::new(1.0, 0.0, 0.0)
        } else {
            SurfelVec3::new(0.0, 1.0, 0.0)
        };
        let tangent = cross(normal, helper).normalized()?;
        let bitangent = cross(normal, tangent).normalized()?;

        Some(Self {
            material_id,
            position,
            normal,
            tangent: tangent * radius,
            bitangent: bitangent * radius,
            radius,
            color,
            roughness,
            metallic,
            specular,
        })
    }
}

fn replace_prepared_surfels(
    prepared: &mut Vec<PreparedSurfel>,
    has_translucent_surfels: &mut bool,
    new_surfels: impl IntoIterator<Item = RenderSurfel>,
) {
    // Keep the existing allocation across adaptive frame updates.
    prepared.clear();
    let mut has_translucent = false;
    for surfel in new_surfels {
        if let Some(surfel) = PreparedSurfel::from_render_surfel(surfel) {
            has_translucent |= prepared_surfel_is_translucent(&surfel);
            prepared.push(surfel);
        }
    }
    *has_translucent_surfels = has_translucent;
}

pub struct SurfelRenderer<'a> {
    canvas: sdl2::render::Canvas<sdl2::video::Window>,
    #[allow(dead_code)]
    texture_creator: &'a TextureCreator<WindowContext>,
    texture: sdl2::render::Texture<'a>,
    surfels: Vec<PreparedSurfel>,
    has_translucent_surfels: bool,
    normal_lighting: bool,
    lighting_model: LightingModel,
    canvas_width: u32,
    canvas_height: u32,
    depth_buffer: Vec<f32>,
    color_buffer: Vec<[u8; 4]>,
    transparent_depth_buffer: Vec<f32>,
    transparent_owner_buffer: Vec<u32>,
    frame_rgba: Vec<u8>,
    hud: HudState,
}

impl SurfelRenderer<'_> {
    #[allow(dead_code)]
    pub fn new<'a>(
        canvas: sdl2::render::Canvas<sdl2::video::Window>,
        texture_creator: &'a TextureCreator<WindowContext>,
        surfels: Vec<RenderSurfel>,
    ) -> SurfelRenderer<'a> {
        Self::new_with_lighting(canvas, texture_creator, surfels, true)
    }

    /// Uses the legacy Pixel renderer's distance-only lighting for visual comparisons.
    pub fn new_legacy_lighting<'a>(
        canvas: sdl2::render::Canvas<sdl2::video::Window>,
        texture_creator: &'a TextureCreator<WindowContext>,
        surfels: Vec<RenderSurfel>,
    ) -> SurfelRenderer<'a> {
        Self::new_with_lighting(canvas, texture_creator, surfels, false)
    }

    fn new_with_lighting<'a>(
        canvas: sdl2::render::Canvas<sdl2::video::Window>,
        texture_creator: &'a TextureCreator<WindowContext>,
        surfels: Vec<RenderSurfel>,
        normal_lighting: bool,
    ) -> SurfelRenderer<'a> {
        let (canvas_width, canvas_height) = canvas.output_size().unwrap();
        let texture = texture_creator
            .create_texture_streaming(PixelFormatEnum::RGBA8888, canvas_width, canvas_height)
            .unwrap();

        let pixel_count = canvas_width as usize * canvas_height as usize;
        let surfels: Vec<PreparedSurfel> = surfels
            .into_iter()
            .filter_map(PreparedSurfel::from_render_surfel)
            .collect();
        let has_translucent_surfels = surfels.iter().any(prepared_surfel_is_translucent);
        SurfelRenderer {
            canvas,
            texture_creator,
            texture,
            surfels,
            has_translucent_surfels,
            normal_lighting,
            lighting_model: LightingModel::Legacy,
            canvas_width,
            canvas_height,
            depth_buffer: vec![f32::NEG_INFINITY; pixel_count],
            color_buffer: vec![[0; 4]; pixel_count],
            transparent_depth_buffer: vec![f32::NEG_INFINITY; pixel_count],
            transparent_owner_buffer: vec![u32::MAX; pixel_count],
            frame_rgba: Vec::with_capacity(pixel_count * 4),
            hud: HudState::default(),
        }
    }

    pub fn set_lighting_model(&mut self, model: LightingModel) {
        self.lighting_model = model;
    }
}

/// Off-screen oriented-surfel reference renderer used by benchmarks and image-quality fixtures.
/// Surfel preparation and framebuffer allocation happen once; repeated calls to
/// render() exercise only the per-frame transform/raster/resolve path.
pub struct SurfelFrameRenderer {
    surfels: Vec<PreparedSurfel>,
    has_translucent_surfels: bool,
    normal_lighting: bool,
    lighting_model: LightingModel,
    canvas_width: u32,
    canvas_height: u32,
    depth_buffer: Vec<f32>,
    color_buffer: Vec<[u8; 4]>,
    transparent_depth_buffer: Vec<f32>,
    transparent_owner_buffer: Vec<u32>,
    frame_rgba: Vec<u8>,
}

impl SurfelFrameRenderer {
    /// Builds the deterministic CPU reference from fully resolved materials.
    /// The default remains legacy shading. Call set_lighting_model(Ggx) to use
    /// the material parameters in the opt-in microfacet reference path.
    pub fn new_materials(
        surfels: &[ResolvedMaterialSurfel],
        canvas_width: u32,
        canvas_height: u32,
        normal_lighting: bool,
    ) -> Self {
        let pixel_count = canvas_width as usize * canvas_height as usize;
        let surfels: Vec<PreparedSurfel> = surfels
            .iter()
            .copied()
            .filter_map(PreparedSurfel::from_resolved_material_surfel)
            .collect();
        let has_translucent_surfels = surfels.iter().any(prepared_surfel_is_translucent);
        Self {
            surfels,
            has_translucent_surfels,
            normal_lighting,
            lighting_model: LightingModel::Legacy,
            canvas_width,
            canvas_height,
            depth_buffer: vec![f32::NEG_INFINITY; pixel_count],
            color_buffer: vec![[0; 4]; pixel_count],
            transparent_depth_buffer: vec![f32::NEG_INFINITY; pixel_count],
            transparent_owner_buffer: vec![u32::MAX; pixel_count],
            frame_rgba: Vec::with_capacity(pixel_count.saturating_mul(4)),
        }
    }

    pub fn new(
        surfels: &[RenderSurfel],
        canvas_width: u32,
        canvas_height: u32,
        normal_lighting: bool,
    ) -> Self {
        let pixel_count = canvas_width as usize * canvas_height as usize;
        let surfels: Vec<PreparedSurfel> = surfels
            .iter()
            .copied()
            .filter_map(PreparedSurfel::from_render_surfel)
            .collect();
        let has_translucent_surfels = surfels.iter().any(prepared_surfel_is_translucent);
        Self {
            surfels,
            has_translucent_surfels,
            normal_lighting,
            lighting_model: LightingModel::Legacy,
            canvas_width,
            canvas_height,
            depth_buffer: vec![f32::NEG_INFINITY; pixel_count],
            color_buffer: vec![[0; 4]; pixel_count],
            transparent_depth_buffer: vec![f32::NEG_INFINITY; pixel_count],
            transparent_owner_buffer: vec![u32::MAX; pixel_count],
            frame_rgba: Vec::with_capacity(pixel_count.saturating_mul(4)),
        }
    }

    /// Selects the shading model for deterministic CPU reference rendering.
    pub fn set_lighting_model(&mut self, model: LightingModel) {
        self.lighting_model = model;
    }

    /// Number of source surfels accepted during preparation.
    pub fn surfel_count(&self) -> usize {
        self.surfels.len()
    }

    /// Returns the authored roughness, metallic, and specular values in
    /// prepared-surfel order for BRDF qualification and diagnostics.
    pub fn material_parameters(&self) -> Vec<[f32; 3]> {
        self.surfels.iter().map(|surfel| {
            [surfel.roughness, surfel.metallic, surfel.specular]
        }).collect()
    }

    /// Returns stable source material IDs in prepared-surfel order.
    pub fn material_ids(&self) -> Vec<crate::types::material::MaterialId> {
        self.surfels.iter().map(|surfel| surfel.material_id).collect()
    }

    pub fn render<'a>(
        &'a mut self,
        view_state: &ViewState,
        light: &Light,
    ) -> &'a [u8] {
        render_prepared_surfel_frame_into(
            &self.surfels,
            view_state,
            light,
            self.has_translucent_surfels,
            self.normal_lighting,
            self.lighting_model,
            self.canvas_width,
            self.canvas_height,
            &mut self.depth_buffer,
            &mut self.color_buffer,
            &mut self.transparent_depth_buffer,
            &mut self.transparent_owner_buffer,
            &mut self.frame_rgba,
        );
        &self.frame_rgba
    }
}

impl Renderer<'_> for SurfelRenderer<'_> {
    fn set_lighting_model(&mut self, model: LightingModel) {
        self.lighting_model = model;
    }

    fn render(&mut self, view_state: &ViewState, light: &Light) {
        render_prepared_surfel_frame_into(
            &self.surfels,
            view_state,
            light,
            self.has_translucent_surfels,
            self.normal_lighting,
            self.lighting_model,
            self.canvas_width,
            self.canvas_height,
            &mut self.depth_buffer,
            &mut self.color_buffer,
            &mut self.transparent_depth_buffer,
            &mut self.transparent_owner_buffer,
            &mut self.frame_rgba,
        );

        self.texture
            .update(None, &self.frame_rgba, self.canvas_width as usize * 4)
            .unwrap();
        self.canvas.clear();
        self.canvas.copy(&self.texture, None, None).unwrap();
        draw_hud(&mut self.canvas, &self.hud);
        self.canvas.present();
    }

    fn load_pixels(&mut self, new_pixels: Vec<Pixel>) {
        let prepared: Vec<PreparedSurfel> = new_pixels
            .into_iter()
            .filter_map(|pixel| {
                PreparedSurfel::from_render_surfel(RenderSurfel {
                    position: SurfelVec3::new(pixel.x, pixel.y, pixel.z),
                    normal: SurfelVec3::new(0.0, 0.0, 1.0),
                    radius: pixel.size_factor.abs().max(1.0e-4) * 0.5,
                    color: [pixel.r, pixel.g, pixel.b, pixel.a],
                })
            })
            .collect();
        self.has_translucent_surfels |=
            prepared.iter().any(prepared_surfel_is_translucent);
        self.surfels.extend(prepared);
    }

    fn clear_scene(&mut self) {
        self.surfels.clear();
        self.has_translucent_surfels = false;
    }

    fn load_surfels(&mut self, new_surfels: Vec<RenderSurfel>) {
        let prepared: Vec<PreparedSurfel> = new_surfels
            .into_iter()
            .filter_map(PreparedSurfel::from_render_surfel)
            .collect();
        self.has_translucent_surfels |=
            prepared.iter().any(prepared_surfel_is_translucent);
        self.surfels.extend(prepared);
    }

    fn load_material_surfels(
        &mut self,
        new_surfels: Vec<MaterialRenderSurfel>,
        materials: crate::types::material::MaterialTable,
    ) {
        let prepared: Vec<PreparedSurfel> = resolve_material_surfel_records(
            new_surfels,
            &materials,
        ).into_iter()
            .filter_map(PreparedSurfel::from_resolved_material_surfel)
            .collect();
        self.has_translucent_surfels |=
            prepared.iter().any(prepared_surfel_is_translucent);
        self.surfels.extend(prepared);
    }

    fn replace_surfels(&mut self, new_surfels: Vec<RenderSurfel>) {
        replace_prepared_surfels(
            &mut self.surfels,
            &mut self.has_translucent_surfels,
            new_surfels,
        );
    }

    fn set_hud(&mut self, hud: HudState) {
        self.hud = hud;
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
                eprintln!("Ignoring CPU surfel resize to {}x{}: {error}", width, height);
                return;
            }
        };

        let pixel_count = width as usize * height as usize;
        self.depth_buffer.resize(pixel_count, f32::NEG_INFINITY);
        self.color_buffer.resize(pixel_count, [0; 4]);
        self.transparent_depth_buffer.resize(pixel_count, f32::NEG_INFINITY);
        self.transparent_owner_buffer.resize(pixel_count, u32::MAX);
        self.frame_rgba.clear();
        self.frame_rgba.reserve(pixel_count.saturating_mul(4));
        self.texture = texture;
        self.canvas_width = width;
        self.canvas_height = height;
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
    let mut renderer = SurfelFrameRenderer::new(surfels, canvas_width, canvas_height, true);
    renderer.render(view_state, light).to_vec()
}

fn render_prepared_surfel_frame_into(
    surfels: &[PreparedSurfel],
    view_state: &ViewState,
    light: &Light,
    has_translucent_surfels: bool,
    normal_lighting: bool,
    lighting_model: LightingModel,
    canvas_width: u32,
    canvas_height: u32,
    depth_buffer: &mut [f32],
    color_buffer: &mut [[u8; 4]],
    transparent_depth_buffer: &mut [f32],
    transparent_owner_buffer: &mut [u32],
    rgba: &mut Vec<u8>,
) {
    let pixel_count = canvas_width as usize * canvas_height as usize;
    if canvas_width == 0 || canvas_height == 0 {
        rgba.clear();
        return;
    }
    assert_eq!(depth_buffer.len(), pixel_count);
    assert_eq!(color_buffer.len(), pixel_count);
    assert_eq!(transparent_depth_buffer.len(), pixel_count);
    assert_eq!(transparent_owner_buffer.len(), pixel_count);

    depth_buffer.fill(f32::NEG_INFINITY);
    color_buffer.fill([0; 4]);
    if has_translucent_surfels {
        transparent_depth_buffer.fill(f32::NEG_INFINITY);
        transparent_owner_buffer.fill(u32::MAX);
    }

    let object_angles = SurfelVec3::new(view_state.angle_x, view_state.angle_y, view_state.angle_z);
    let camera_angles = SurfelVec3::new(
        -view_state.c_angle_x,
        -view_state.c_angle_y,
        -view_state.c_angle_z,
    );
    let object_rotation = Rotation3::from_euler(object_angles);
    let camera_rotation = Rotation3::from_euler(camera_angles);
    let view_position = SurfelVec3::new(
        view_state.camera_x,
        view_state.camera_y,
        view_state.camera_z,
    );
    let scale_factor = view_state.scale / (view_state.camera_z - view_state.ref_z);
    if !scale_factor.is_finite() || scale_factor == 0.0 {
        rgba.clear();
        rgba.resize(pixel_count.saturating_mul(4), 0);
        return;
    }

    // Opaque surfaces establish the depth buffer first. Fractional-alpha
    // surfaces are evaluated in a second pass so input order cannot let a
    // transparent sample bypass an opaque surface that appears later.
    let pass_count = if has_translucent_surfels { 2 } else { 1 };
    for pass_index in 0..pass_count {
        let transparent_pass = pass_index == 1;
        for (surfel_index, surfel) in surfels.iter().enumerate() {
            let alpha = surfel.color[3].clamp(0.0, 1.0);
            if alpha <= 0.0 || (alpha < 1.0) != transparent_pass {
                continue;
            }

            let world_normal = object_rotation.apply(surfel.normal);
            let rotated_position = object_rotation.apply(surfel.position);
            let world_position = rotated_position
                + SurfelVec3::new(view_state.ref_x, view_state.ref_y, view_state.ref_z);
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
            let lit_color = shade_prepared_surfel(
                world_position,
                world_normal,
                surfel,
                view_position,
                light,
                normal_lighting,
                lighting_model,
            );

            // Subpixel surfels use one crisp pixel, in both alpha passes.
            if surfel.radius * scale_factor.abs() < 0.75 {
                if center.0 >= 0
                    && center.0 < canvas_width as i32
                    && center.1 >= 0
                    && center.1 < canvas_height as i32
                {
                    let index = center.1 as usize * canvas_width as usize + center.0 as usize;
                    write_surfel_fragment(
                        index,
                        camera_position.z,
                        surfel_index as u32,
                        lit_color,
                        transparent_pass,
                        depth_buffer,
                        color_buffer,
                        transparent_depth_buffer,
                        transparent_owner_buffer,
                    );
                }
                continue;
            }

            let tangent_camera = camera_rotation.apply(object_rotation.apply(surfel.tangent));
            let bitangent_camera = camera_rotation.apply(object_rotation.apply(surfel.bitangent));
            let axis_u = (
                tangent_camera.x * scale_factor,
                -tangent_camera.y * scale_factor,
            );
            let axis_v = (
                bitangent_camera.x * scale_factor,
                -bitangent_camera.y * scale_factor,
            );
            let determinant = axis_u.0 * axis_v.1 - axis_u.1 * axis_v.0;

            let axis_u_length_sq = axis_u.0 * axis_u.0 + axis_u.1 * axis_u.1;
            let axis_v_length_sq = axis_v.0 * axis_v.0 + axis_v.1 * axis_v.1;
            let major_length_sq = axis_u_length_sq.max(axis_v_length_sq);
            let major_length = major_length_sq.sqrt();
            let minor_radius = determinant.abs() / major_length.max(1.0e-8);
            let use_line_support = determinant.abs() <= 1.0e-5 || minor_radius < 0.5;
            let line_axis = if axis_u_length_sq >= axis_v_length_sq {
                axis_u
            } else {
                axis_v
            };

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

                    if inside {
                        let index = y as usize * canvas_width as usize + x as usize;
                        write_surfel_fragment(
                            index,
                            camera_position.z,
                            surfel_index as u32,
                            lit_color,
                            transparent_pass,
                            depth_buffer,
                            color_buffer,
                            transparent_depth_buffer,
                            transparent_owner_buffer,
                        );
                    }
                }
            }
        }
    }

    // Blend exactly the nearest translucent layer over the nearest opaque
    // surface (or the transparent background). Strict depth comparison means
    // opaque samples win equal-depth ties; transparent ties keep first input.
    // The owner buffer is intentionally left untouched on opaque-only frames,
    // so never resolve it unless this frame actually rasterized translucency.
    if has_translucent_surfels {
        for (pixel_index, owner) in transparent_owner_buffer.iter().copied().enumerate() {
            if owner == u32::MAX {
                continue;
            }
            let surfel = &surfels[owner as usize];
            let world_position = object_rotation.apply(surfel.position)
                + SurfelVec3::new(view_state.ref_x, view_state.ref_y, view_state.ref_z);
            let world_normal = object_rotation.apply(surfel.normal);
            let foreground = shade_prepared_surfel(
                world_position,
                world_normal,
                surfel,
                view_position,
                light,
                normal_lighting,
                lighting_model,
            );
            let alpha = surfel.color[3].clamp(0.0, 1.0);
            let inverse_alpha = 1.0 - alpha;
            let background = color_buffer[pixel_index];
            let background_alpha = background[0] as f32 / 255.0;
            let output_alpha = alpha + background_alpha * inverse_alpha;
            let blend_channel = |foreground: u8, background: u8| {
                if output_alpha <= 0.0 {
                    0
                } else {
                    ((foreground as f32 * alpha
                        + background as f32 * background_alpha * inverse_alpha)
                        / output_alpha) as u8
                }
            };
            color_buffer[pixel_index] = [
                (output_alpha * 255.0) as u8,
                blend_channel(foreground[1], background[1]),
                blend_channel(foreground[2], background[2]),
                blend_channel(foreground[3], background[3]),
            ];
        }
    }

    rgba.clear();
    for color in color_buffer.iter() {
        rgba.extend_from_slice(color);
    }
}

#[inline]
fn prepared_surfel_is_translucent(surfel: &PreparedSurfel) -> bool {
    let alpha = surfel.color[3].clamp(0.0, 1.0);
    alpha > 0.0 && alpha < 1.0
}

#[inline]
fn write_surfel_fragment(
    index: usize,
    depth: f32,
    surfel_index: u32,
    lit_color: [u8; 4],
    transparent_pass: bool,
    depth_buffer: &mut [f32],
    color_buffer: &mut [[u8; 4]],
    transparent_depth_buffer: &mut [f32],
    transparent_owner_buffer: &mut [u32],
) {
    if transparent_pass {
        // A transparent surface behind or exactly coplanar with an opaque
        // surface contributes nothing. The nearest transparent surface wins.
        if depth > depth_buffer[index] && depth > transparent_depth_buffer[index] {
            transparent_depth_buffer[index] = depth;
            transparent_owner_buffer[index] = surfel_index;
        }
    } else if depth > depth_buffer[index] {
        depth_buffer[index] = depth;
        color_buffer[index] = lit_color;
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

fn shade_surfel(
    position: SurfelVec3,
    normal: SurfelVec3,
    color: [f32; 4],
    light: &Light,
    normal_lighting: bool,
) -> [u8; 4] {
    let to_light = SurfelVec3::new(light.x, light.y, light.z) - position;
    let distance_sq = to_light.dot(to_light);
    let inverse_distance = distance_sq.max(f32::MIN_POSITIVE).sqrt().recip();

    let (red, green, blue) = if normal_lighting {
        let diffuse = (normal.dot(to_light) * inverse_distance).max(0.0);
        let attenuation = (light.intensity.max(0.0) * inverse_distance).clamp(0.0, 1.0);
        let brightness = 0.18 + 0.82 * diffuse * attenuation;
        (
            (color[0] * brightness).clamp(0.0, 1.0),
            (color[1] * brightness).clamp(0.0, 1.0),
            (color[2] * brightness).clamp(0.0, 1.0),
        )
    } else {
        // Match Operations::apply_lighting: color is attenuated by intensity /
        // distance, without a normal term or an added ambient component.
        let attenuation = light.intensity * inverse_distance;
        (
            (color[0] * attenuation).clamp(0.0, 1.0),
            (color[1] * attenuation).clamp(0.0, 1.0),
            (color[2] * attenuation).clamp(0.0, 1.0),
        )
    };

    [
        (color[3].clamp(0.0, 1.0) * 255.0) as u8,
        (blue * 255.0) as u8,
        (green * 255.0) as u8,
        (red * 255.0) as u8,
    ]
}

fn shade_prepared_surfel(
    position: SurfelVec3,
    normal: SurfelVec3,
    surfel: &PreparedSurfel,
    view_position: SurfelVec3,
    light: &Light,
    normal_lighting: bool,
    lighting_model: LightingModel,
) -> [u8; 4] {
    if lighting_model == LightingModel::Ggx {
        let rgb = crate::graphics::brdf::evaluate_ggx_direct(
            position,
            normal,
            view_position,
            SurfelVec3::new(light.x, light.y, light.z),
            light.intensity,
            [
                surfel.color[0].clamp(0.0, 1.0),
                surfel.color[1].clamp(0.0, 1.0),
                surfel.color[2].clamp(0.0, 1.0),
            ],
            surfel.roughness,
            surfel.metallic,
            surfel.specular,
        );
        return [
            (surfel.color[3].clamp(0.0, 1.0) * 255.0) as u8,
            (rgb[2].clamp(0.0, 1.0) * 255.0) as u8,
            (rgb[1].clamp(0.0, 1.0) * 255.0) as u8,
            (rgb[0].clamp(0.0, 1.0) * 255.0) as u8,
        ];
    }

    shade_surfel(position, normal, surfel.color, light, normal_lighting)
}

#[cfg(test)]
mod tests {
    use super::{
        replace_prepared_surfels, PreparedSurfel, RenderSurfel, Rotation3,
        SurfelFrameRenderer, SurfelVec3, render_prepared_surfel_frame_into,
        render_surfel_frame, shade_surfel,
    };
    use crate::graphics::operations::Operations;
    use crate::types::{light::{Light, LightingModel}, view_state::ViewState};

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

    #[test]
    fn cpu_preparation_retains_resolved_material_parameters() {
        use super::{PreparedSurfel, ResolvedMaterialSurfel, SurfelVec3};

        let material_id = crate::types::material::MaterialId(7);
        let prepared = PreparedSurfel::from_resolved_material_surfel(ResolvedMaterialSurfel {
            material_id,
            position: SurfelVec3::new(1.0, 2.0, 3.0),
            normal: SurfelVec3::new(0.0, 0.0, 1.0),
            radius: 0.5,
            base_color: [0.3, 0.5, 0.7],
            opacity: 0.8,
            roughness: 0.2,
            metallic: 0.9,
            specular: 0.04,
        }).unwrap();

        assert_eq!(prepared.color, [0.3, 0.5, 0.7, 0.8]);
        assert_eq!(prepared.roughness, 0.2);
        assert_eq!(prepared.metallic, 0.9);
        assert_eq!(prepared.specular, 0.04);
        let frame = super::SurfelFrameRenderer::new_materials(
            &[ResolvedMaterialSurfel {
                material_id,
                position: SurfelVec3::new(1.0, 2.0, 3.0),
                normal: SurfelVec3::new(0.0, 0.0, 1.0),
                radius: 0.5,
                base_color: [0.3, 0.5, 0.7],
                opacity: 0.8,
                roughness: 0.2,
                metallic: 0.9,
                specular: 0.04,
            }],
            1,
            1,
            false,
        );
        assert_eq!(frame.material_parameters(), vec![[0.2, 0.9, 0.04]]);
        assert_eq!(frame.material_ids(), vec![material_id]);
        assert!((prepared.normal.dot(prepared.tangent)).abs() < 1.0e-6);
        assert!((prepared.normal.dot(prepared.bitangent)).abs() < 1.0e-6);
    }

    #[test]
    fn cpu_reference_selects_ggx_without_changing_legacy_default() {
        use super::ResolvedMaterialSurfel;
        use crate::types::material::MaterialId;

        let material = ResolvedMaterialSurfel {
            material_id: MaterialId(1),
            position: SurfelVec3::new(0.0, 0.0, 0.0),
            normal: SurfelVec3::new(0.0, 0.0, 1.0),
            radius: 2.0,
            base_color: [0.8, 0.2, 0.1],
            opacity: 1.0,
            roughness: 0.5,
            metallic: 0.2,
            specular: 1.0,
        };
        let mut frame = SurfelFrameRenderer::new_materials(&[material], 16, 16, true);
        let legacy = frame.render(&view_state(), &light()).to_vec();
        frame.set_lighting_model(LightingModel::Ggx);
        let ggx = frame.render(&view_state(), &light()).to_vec();

        let center = (8 * 16 + 8) * 4;
        assert!(legacy[center] > 0);
        assert!(ggx[center] > 0);
        assert_ne!(legacy[center..center + 4], ggx[center..center + 4]);
        assert!(ggx[center + 3] < legacy[center + 3]);
    }

    #[test]
    fn material_surfels_resolve_stable_ids_and_default_fallback() {
        use crate::types::material::{Material, MaterialId, MaterialTable};
        use super::{resolve_material_surfels, resolve_material_surfel_records, MaterialRenderSurfel};

        let red = Material::new([0.8, 0.1, 0.2], 0.5, 0.4, 0.0, 0.04).unwrap();
        let mut table = MaterialTable::with_default(Material::default());
        let red_id = table.insert(red).unwrap();
        let inputs = [
            MaterialRenderSurfel {
                position: SurfelVec3::new(1.0, 2.0, 3.0),
                normal: SurfelVec3::new(0.0, 0.0, 1.0),
                radius: 1.0,
                material_id: red_id,
            },
            MaterialRenderSurfel {
                position: SurfelVec3::new(4.0, 5.0, 6.0),
                normal: SurfelVec3::new(0.0, 1.0, 0.0),
                radius: 2.0,
                material_id: MaterialId(u32::MAX),
            },
        ];
        let records = resolve_material_surfel_records(inputs, &table);
        assert_eq!(records[0].roughness, 0.4);
        assert_eq!(records[0].metallic, 0.0);
        assert_eq!(records[0].specular, 0.04);
        assert_eq!(records[1].base_color, [1.0, 1.0, 1.0]);
        assert_eq!(records[1].material_id, MaterialId(0));
        let resolved = resolve_material_surfels(inputs, &table);
        assert_eq!(resolved.len(), 2);
        assert_eq!(resolved[0].color, [0.8, 0.1, 0.2, 0.5]);
        assert_eq!(resolved[1].color, [1.0, 1.0, 1.0, 1.0]);
        assert_eq!(resolved[0].position, inputs[0].position);
        assert_eq!(resolved[0].radius, inputs[0].radius);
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
    fn replacing_surfels_reuses_storage_and_refreshes_transparency_state() {
        let mut prepared = Vec::with_capacity(16);
        let mut has_translucent = false;
        replace_prepared_surfels(
            &mut prepared,
            &mut has_translucent,
            vec![
                surfel(SurfelVec3::new(0.0, 0.0, 1.0), 0.0),
                RenderSurfel {
                    color: [0.0, 1.0, 0.0, 0.5],
                    ..surfel(SurfelVec3::new(0.0, 0.0, 1.0), 0.0)
                },
            ],
        );
        assert_eq!(prepared.len(), 2);
        assert!(has_translucent);
        let original_capacity = prepared.capacity();

        replace_prepared_surfels(
            &mut prepared,
            &mut has_translucent,
            vec![surfel(SurfelVec3::new(0.0, 0.0, 1.0), 0.0)],
        );
        assert_eq!(prepared.len(), 1);
        assert!(prepared.capacity() >= original_capacity);
        assert!(!has_translucent);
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
    fn comparison_scale_surfel_uses_equivalent_area_disk_coverage() {
        let mut view = view_state();
        view.scale = 15.0;
        let mut sample = surfel(SurfelVec3::new(0.0, 0.0, 1.0), 0.0);
        sample.radius = 0.8;
        let frame = render_surfel_frame(&[sample], &view, &light(), 16, 16);
        assert_eq!(occupied_pixels(&frame), 5);
    }

    #[test]
    fn subpixel_surfel_collapses_to_one_crisp_pixel() {
        let mut sample = surfel(SurfelVec3::new(0.0, 0.0, 1.0), 0.0);
        sample.radius = 0.5;
        let frame = render_surfel_frame(&[sample], &view_state(), &light(), 16, 16);
        assert_eq!(occupied_pixels(&frame), 1);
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
    fn teapot_legacy_lighting_matches_across_surface_normals() {
        let position = SurfelVec3::new(0.0, 0.0, 0.0);
        let color = [0.8, 0.4, 0.2, 1.0];
        let front = shade_surfel(
            position,
            SurfelVec3::new(0.0, 0.0, 1.0),
            color,
            &light(),
            false,
        );
        let back = shade_surfel(
            position,
            SurfelVec3::new(0.0, 0.0, -1.0),
            color,
            &light(),
            false,
        );
        let expected = Operations::apply_lighting(
            (position.x, position.y, position.z),
            (color[0], color[1], color[2]),
            (light().x, light().y, light().z),
            light().intensity,
        );
        assert_eq!(front, back);
        assert_eq!(
            front,
            [
                255,
                (expected.0 * 255.0) as u8,
                (expected.1 * 255.0) as u8,
                (expected.2 * 255.0) as u8,
            ]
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

    #[test]
    fn opaque_frame_after_translucent_frame_ignores_stale_transparency_owners() {
        let translucent = [RenderSurfel {
            position: SurfelVec3::new(0.0, 0.0, 0.25),
            normal: SurfelVec3::new(0.0, 0.0, 1.0),
            radius: 2.0,
            color: [1.0, 0.0, 0.0, 0.5],
        }];
        let opaque = [RenderSurfel {
            position: SurfelVec3::new(0.35, 0.0, 0.25),
            normal: SurfelVec3::new(0.0, 0.0, 1.0),
            radius: 0.35,
            color: [0.0, 0.0, 1.0, 1.0],
        }];

        let pixel_count = 16 * 16;
        let mut depth = vec![f32::NEG_INFINITY; pixel_count];
        let mut color = vec![[0; 4]; pixel_count];
        let mut transparent_depth = vec![f32::NEG_INFINITY; pixel_count];
        let mut transparent_owner = vec![u32::MAX; pixel_count];
        let mut reused_frame = Vec::new();
        let light = Light { x: 0.0, y: 0.0, z: 10.0, intensity: 100.0 };

        let prepared_translucent: Vec<PreparedSurfel> = translucent
            .iter()
            .copied()
            .filter_map(PreparedSurfel::from_render_surfel)
            .collect();
        render_prepared_surfel_frame_into(
            &prepared_translucent,
            &view_state(),
            &light,
            true,
            true,
            LightingModel::Legacy,
            16,
            16,
            &mut depth,
            &mut color,
            &mut transparent_depth,
            &mut transparent_owner,
            &mut reused_frame,
        );

        let prepared_opaque: Vec<PreparedSurfel> = opaque
            .iter()
            .copied()
            .filter_map(PreparedSurfel::from_render_surfel)
            .collect();
        render_prepared_surfel_frame_into(
            &prepared_opaque,
            &view_state(),
            &light,
            false,
            true,
            LightingModel::Legacy,
            16,
            16,
            &mut depth,
            &mut color,
            &mut transparent_depth,
            &mut transparent_owner,
            &mut reused_frame,
        );

        let fresh_opaque_frame = render_surfel_frame(&opaque, &view_state(), &light, 16, 16);
        assert_eq!(reused_frame, fresh_opaque_frame);
    }

    #[test]
    fn nearest_translucent_surfel_blends_over_the_nearest_opaque_surface() {
        let opaque_blue = RenderSurfel {
            position: SurfelVec3::new(0.0, 0.0, -0.25),
            normal: SurfelVec3::new(0.0, 0.0, 1.0),
            radius: 2.0,
            color: [0.0, 0.0, 1.0, 1.0],
        };
        let front_red = RenderSurfel {
            position: SurfelVec3::new(0.0, 0.0, 0.25),
            color: [1.0, 0.0, 0.0, 0.5],
            ..opaque_blue
        };
        let farther_green = RenderSurfel {
            position: SurfelVec3::new(0.0, 0.0, 0.10),
            color: [0.0, 1.0, 0.0, 0.75],
            ..opaque_blue
        };

        let bright_light = Light { x: 0.0, y: 0.0, z: 10.0, intensity: 100.0 };
        let frame = render_surfel_frame(
            &[opaque_blue, front_red, farther_green],
            &view_state(),
            &bright_light,
            16,
            16,
        );
        let center = (8 * 16 + 8) * 4;

        // Both layers are fully lit; nearest red blends at 50% over blue.
        // Byte order is A,B,G,R.
        assert_eq!(&frame[center..center + 4], &[255, 127, 0, 127]);
    }

    #[test]
    fn translucent_surfel_over_transparent_background_keeps_straight_rgb() {
        let half_alpha_red = RenderSurfel {
            position: SurfelVec3::new(0.0, 0.0, 0.25),
            normal: SurfelVec3::new(0.0, 0.0, 1.0),
            radius: 2.0,
            color: [1.0, 0.0, 0.0, 0.5],
        };
        let frame = render_surfel_frame(
            &[half_alpha_red],
            &view_state(),
            &light(),
            16,
            16,
        );
        let center = (8 * 16 + 8) * 4;
        // Straight-alpha pixel bytes: A,B,G,R. RGB remains full red at A=50%.
        assert_eq!(&frame[center..center + 4], &[127, 0, 0, 255]);
    }

    #[test]
    fn opaque_surface_occludes_translucent_surfaces_behind_it() {
        let opaque_blue = RenderSurfel {
            position: SurfelVec3::new(0.0, 0.0, 0.4),
            normal: SurfelVec3::new(0.0, 0.0, 1.0),
            radius: 2.0,
            color: [0.0, 0.0, 1.0, 1.0],
        };
        let behind_red = RenderSurfel {
            position: SurfelVec3::new(0.0, 0.0, 0.2),
            color: [1.0, 0.0, 0.0, 0.5],
            ..opaque_blue
        };
        let frame = render_surfel_frame(
            &[behind_red, opaque_blue],
            &view_state(),
            &light(),
            16,
            16,
        );
        let center = (8 * 16 + 8) * 4;
        assert_eq!(&frame[center..center + 4], &[255, 255, 0, 0]);
    }

    #[test]
    fn zero_alpha_surfel_contributes_no_pixels() {
        let invisible = RenderSurfel {
            color: [1.0, 0.5, 0.25, 0.0],
            ..surfel(SurfelVec3::new(0.0, 0.0, 1.0), 0.0)
        };
        let frame = render_surfel_frame(&[invisible], &view_state(), &light(), 16, 16);
        assert!(frame.iter().all(|byte| *byte == 0));
    }

    #[test]
    fn transparent_to_opaque_to_transparent_frames_do_not_reuse_stale_owners() {
        let first_transparent = RenderSurfel {
            position: SurfelVec3::new(0.0, 0.0, 0.4),
            normal: SurfelVec3::new(0.0, 0.0, 1.0),
            radius: 0.5,
            color: [1.0, 0.0, 0.0, 0.5],
        };
        let opaque_blue = RenderSurfel {
            color: [0.0, 0.0, 1.0, 1.0],
            ..first_transparent
        };
        let moved_transparent = RenderSurfel {
            position: SurfelVec3::new(1.0, 0.0, 0.1),
            ..first_transparent
        };

        let mut renderer = SurfelFrameRenderer::new(
            &[first_transparent],
            16,
            16,
            true,
        );
        let first = renderer.render(&view_state(), &light()).to_vec();
        let old_center = (8 * 16 + 8) * 4;
        assert_eq!(&first[old_center..old_center + 4], &[127, 0, 0, 255]);

        renderer.surfels = vec![PreparedSurfel::from_render_surfel(opaque_blue).unwrap()];
        renderer.has_translucent_surfels = false;
        let opaque_frame = renderer.render(&view_state(), &light()).to_vec();
        assert_eq!(&opaque_frame[old_center..old_center + 4], &[255, 255, 0, 0]);

        renderer.surfels = vec![PreparedSurfel::from_render_surfel(moved_transparent).unwrap()];
        renderer.has_translucent_surfels = true;
        let final_frame = renderer.render(&view_state(), &light()).to_vec();
        let new_center = (8 * 16 + 9) * 4;
        let fresh_moved_frame =
            render_surfel_frame(&[moved_transparent], &view_state(), &light(), 16, 16);

        // The moved surfel is farther from the light than the first one, so
        // compare against a fresh render instead of assuming full red intensity.
        // This verifies that the reused buffers contain no stale third-frame data.
        assert_eq!(&final_frame[old_center..old_center + 4], &[0, 0, 0, 0]);
        assert!(final_frame[new_center] > 0);
        assert_eq!(final_frame, fresh_moved_frame);
    }

    #[test]
    fn coplanar_depth_ties_choose_the_first_input_surfel() {
        let red = RenderSurfel {
            position: SurfelVec3::new(0.0, 0.0, 0.0),
            normal: SurfelVec3::new(0.0, 0.0, 1.0),
            radius: 2.0,
            color: [1.0, 0.0, 0.0, 1.0],
        };
        let blue = RenderSurfel {
            color: [0.0, 0.0, 1.0, 1.0],
            ..red
        };
        let green = RenderSurfel {
            color: [0.0, 1.0, 0.0, 1.0],
            ..red
        };

        let forward = render_surfel_frame(
            &[red, blue, green],
            &view_state(),
            &light(),
            16,
            16,
        );
        let reversed = render_surfel_frame(
            &[green, blue, red],
            &view_state(),
            &light(),
            16,
            16,
        );
        let center = (8 * 16 + 8) * 4;

        // SDL RGBA8888 bytes on little-endian targets are A,B,G,R.
        assert_eq!(&forward[center..center + 4], &[255, 0, 0, 255]);
        assert_eq!(&reversed[center..center + 4], &[255, 0, 255, 0]);
    }
}
