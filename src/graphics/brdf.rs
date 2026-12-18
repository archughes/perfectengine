//! Isotropic direct-light GGX microfacet reference BRDF.
//!
//! The model uses linear RGB. Perceptual roughness is clamped to 0.045 and
//! squared to obtain the GGX alpha parameter. Smith masking-shadowing uses
//! separable GGX G1 terms; Fresnel uses Schlick.
//! Diffuse energy is reduced by both metallic and Fresnel reflectance.
//!
//! The engine's existing point-light intensity convention is intentionally
//! retained for this opt-in baseline: intensity / distance, clamped to [0, 1].
//! This keeps the existing Light scale usable while the light API remains
//! source-compatible. No ambient term is added in the BRDF path.
//!
//! This module is the CPU reference. The opaque and transparent WESL resolve
//! shaders mirror these scalar/vector equations.

use std::f32::consts::PI;

use super::surfel_renderer::SurfelVec3;

pub const MIN_PERCEPTUAL_ROUGHNESS: f32 = 0.045;

#[allow(clippy::too_many_arguments)]
pub fn evaluate_ggx_direct(
    position: SurfelVec3,
    normal: SurfelVec3,
    view_position: SurfelVec3,
    light_position: SurfelVec3,
    light_intensity: f32,
    base_color: [f32; 3],
    roughness: f32,
    metallic: f32,
    specular: f32,
) -> [f32; 3] {
    let values = [
        position.x,
        position.y,
        position.z,
        normal.x,
        normal.y,
        normal.z,
        view_position.x,
        view_position.y,
        view_position.z,
        light_position.x,
        light_position.y,
        light_position.z,
        light_intensity,
        base_color[0],
        base_color[1],
        base_color[2],
        roughness,
        metallic,
        specular,
    ];
    if !values.iter().all(|value| value.is_finite())
        || !(0.0..=1.0).contains(&base_color[0])
        || !(0.0..=1.0).contains(&base_color[1])
        || !(0.0..=1.0).contains(&base_color[2])
        || !(0.0..=1.0).contains(&roughness)
        || !(0.0..=1.0).contains(&metallic)
        || !(0.0..=1.0).contains(&specular)
        || light_intensity < 0.0
    {
        return [0.0; 3];
    }

    let Some(n) = normal.normalized() else {
        return [0.0; 3];
    };
    let to_light = light_position - position;
    let distance = to_light.length();
    let to_view = view_position - position;
    let view_distance = to_view.length();
    if distance <= 1.0e-6 || view_distance <= 1.0e-6 {
        return [0.0; 3];
    }
    let Some(l) = to_light.normalized() else {
        return [0.0; 3];
    };
    let Some(v) = to_view.normalized() else {
        return [0.0; 3];
    };

    let n_dot_l = n.dot(l).clamp(0.0, 1.0);
    let n_dot_v = n.dot(v).clamp(0.0, 1.0);
    if n_dot_l <= 0.0 || n_dot_v <= 0.0 {
        return [0.0; 3];
    }
    let Some(h) = (v + l).normalized() else {
        return [0.0; 3];
    };

    let n_dot_h = n.dot(h).clamp(0.0, 1.0);
    let v_dot_h = v.dot(h).clamp(0.0, 1.0);
    let alpha = roughness.max(MIN_PERCEPTUAL_ROUGHNESS).powi(2);
    let alpha_squared = alpha * alpha;
    let distribution_denominator = n_dot_h * n_dot_h * (alpha_squared - 1.0) + 1.0;
    let distribution =
        alpha_squared / (PI * distribution_denominator * distribution_denominator).max(1.0e-8);

    let geometry_view = smith_ggx_g1(n_dot_v, alpha);
    let geometry_light = smith_ggx_g1(n_dot_l, alpha);
    let geometry = geometry_view * geometry_light;

    let dielectric_f0 = 0.04 * specular;
    let one_minus_v_dot_h = 1.0 - v_dot_h;
    let fresnel_weight = one_minus_v_dot_h
        * one_minus_v_dot_h
        * one_minus_v_dot_h
        * one_minus_v_dot_h
        * one_minus_v_dot_h;
    let f0 = [
        dielectric_f0 * (1.0 - metallic) + base_color[0] * metallic,
        dielectric_f0 * (1.0 - metallic) + base_color[1] * metallic,
        dielectric_f0 * (1.0 - metallic) + base_color[2] * metallic,
    ];
    let fresnel = [
        f0[0] + (1.0 - f0[0]) * fresnel_weight,
        f0[1] + (1.0 - f0[1]) * fresnel_weight,
        f0[2] + (1.0 - f0[2]) * fresnel_weight,
    ];

    let diffuse_scale = (1.0 - metallic) / PI;
    let specular_scale = distribution * geometry / (4.0 * n_dot_v * n_dot_l).max(1.0e-6);
    let attenuation = (light_intensity / distance.max(1.0e-6)).clamp(0.0, 1.0);
    let cosine_weight = n_dot_l * attenuation;

    let mut output = [0.0; 3];
    for channel in 0..3 {
        let diffuse = base_color[channel] * (1.0 - fresnel[channel]) * diffuse_scale;
        let specular = fresnel[channel] * specular_scale;
        output[channel] = (diffuse + specular) * cosine_weight;
        if !output[channel].is_finite() {
            return [0.0; 3];
        }
    }
    output
}

#[inline]
fn smith_ggx_g1(n_dot_direction: f32, alpha: f32) -> f32 {
    let cosine = n_dot_direction.clamp(0.0, 1.0);
    let alpha_squared = alpha * alpha;
    let root = (alpha_squared + (1.0 - alpha_squared) * cosine * cosine).sqrt();
    (2.0 * cosine) / (cosine + root).max(1.0e-6)
}

#[cfg(test)]
mod tests {
    use super::{MIN_PERCEPTUAL_ROUGHNESS, evaluate_ggx_direct};
    use crate::graphics::surfel_renderer::SurfelVec3;

    fn evaluate(roughness: f32, metallic: f32, specular: f32) -> [f32; 3] {
        evaluate_ggx_direct(
            SurfelVec3::new(0.0, 0.0, 0.0),
            SurfelVec3::new(0.0, 0.0, 1.0),
            SurfelVec3::new(0.0, 0.0, 10.0),
            SurfelVec3::new(0.0, 0.0, 10.0),
            10.0,
            [0.8, 0.2, 0.1],
            roughness,
            metallic,
            specular,
        )
    }

    #[test]
    fn front_lit_dielectric_produces_finite_positive_energy() {
        let output = evaluate(0.55, 0.0, 0.5);
        assert!(
            output
                .iter()
                .all(|channel| channel.is_finite() && *channel > 0.0)
        );
    }

    #[test]
    fn smooth_surface_has_a_narrower_and_stronger_normal_incidence_highlight() {
        let smooth = evaluate(0.2, 0.0, 1.0);
        let rough = evaluate(0.8, 0.0, 1.0);
        assert!(smooth[0] > rough[0]);
        assert!(smooth[0] > smooth[1]);
    }

    #[test]
    fn metallic_material_suppresses_energy_conserving_diffuse_response() {
        let dielectric = evaluate(1.0, 0.0, 1.0);
        let metallic = evaluate(1.0, 1.0, 1.0);
        assert!(metallic[1] < dielectric[1]);
    }

    #[test]
    fn back_facing_and_invalid_inputs_return_black() {
        let back_facing = evaluate_ggx_direct(
            SurfelVec3::new(0.0, 0.0, 0.0),
            SurfelVec3::new(0.0, 0.0, -1.0),
            SurfelVec3::new(0.0, 0.0, 10.0),
            SurfelVec3::new(0.0, 0.0, 10.0),
            10.0,
            [1.0; 3],
            0.5,
            0.0,
            1.0,
        );
        assert_eq!(back_facing, [0.0; 3]);
        assert_eq!(evaluate(-1.0, 0.0, 0.0), [0.0; 3]);
        assert_eq!(MIN_PERCEPTUAL_ROUGHNESS, 0.045);
    }
}
