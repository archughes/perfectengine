/// Point light used by the legacy and oriented-surfel renderers.
///
/// Position is in world-space units. Intensity is a finite, non-negative scalar;
/// the current legacy renderer applies inverse-distance attenuation and clamps
/// the resulting contribution. The BRDF phase will define its direct-light
/// radiometric convention without changing this compatibility structure.
#[derive(Clone, Copy, Debug, PartialEq)]
#[repr(C)]
pub struct Light {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub intensity: f32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LightError {
    NonFinitePosition,
    InvalidIntensity,
}

impl Light {
    /// Checks the shared CPU/GPU light contract without changing legacy callers.
    pub fn validate(&self) -> Result<(), LightError> {
        if !self.x.is_finite() || !self.y.is_finite() || !self.z.is_finite() {
            return Err(LightError::NonFinitePosition);
        }
        if !self.intensity.is_finite() || self.intensity < 0.0 {
            return Err(LightError::InvalidIntensity);
        }
        Ok(())
    }
}

/// Selects the shading equation for oriented surfels. The legacy path remains
/// the default until the GGX path passes visual qualification.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[repr(u32)]
pub enum LightingModel {
    #[default]
    Legacy = 0,
    Ggx = 1,
}

#[cfg(test)]
mod tests {
    use super::{Light, LightError};
    use std::mem::{align_of, offset_of, size_of};

    #[test]
    fn light_rejects_non_finite_position_and_negative_or_non_finite_intensity() {
        let mut light = Light { x: 0.0, y: 1.0, z: 2.0, intensity: 3.0 };
        assert_eq!(light.validate(), Ok(()));
        light.x = f32::NAN;
        assert_eq!(light.validate(), Err(LightError::NonFinitePosition));
        light.x = 0.0;
        light.intensity = -1.0;
        assert_eq!(light.validate(), Err(LightError::InvalidIntensity));
        light.intensity = f32::INFINITY;
        assert_eq!(light.validate(), Err(LightError::InvalidIntensity));
    }

    #[test]
    fn light_layout_is_four_contiguous_f32_values() {
        assert_eq!(size_of::<Light>(), 16);
        assert_eq!(align_of::<Light>(), 4);
        assert_eq!(offset_of!(Light, x), 0);
        assert_eq!(offset_of!(Light, y), 4);
        assert_eq!(offset_of!(Light, z), 8);
        assert_eq!(offset_of!(Light, intensity), 12);
    }
}
