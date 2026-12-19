//! Validated material values shared by CPU and native-WGPU surfel paths.
//!
//! Base color uses linear RGB in the sRGB primaries (no sRGB transfer encoding).
//! Opacity, roughness, metallic, and specular are normalized to [0, 1]. Roughness
//! is an authoring parameter; the BRDF applies its own numerical floor.
//!
//! The 32-byte repr(C) record is two 16-byte lanes and is suitable for direct
//! storage-buffer upload. IDs are stable table indices: entries are append-only.

use std::convert::TryFrom;

/// Stable index into a MaterialTable. ID zero is always the default material.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
#[repr(transparent)]
pub struct MaterialId(pub u32);

/// Material validation or table-allocation failure.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MaterialError {
    NonFinite,
    ParameterOutOfRange,
    MaterialIdExhausted,
}

/// CPU material contract and matching two-vec4 GPU storage layout.
///
/// Memory lanes:
/// - [base_color.r, base_color.g, base_color.b, opacity]
/// - [roughness, metallic, specular, 0]
#[derive(Clone, Copy, Debug, PartialEq)]
#[repr(C, align(16))]
pub struct Material {
    base_color: [f32; 3],
    opacity: f32,
    roughness: f32,
    metallic: f32,
    specular: f32,
    padding: f32,
}

// All fields are plain f32 values; explicit padding gives this 32-byte aligned
// record no implicit or uninitialized bytes.
unsafe impl bytemuck::Zeroable for Material {}
unsafe impl bytemuck::Pod for Material {}

impl Material {
    /// Creates a material. All values must be finite and within [0, 1].
    pub fn new(
        base_color: [f32; 3],
        opacity: f32,
        roughness: f32,
        metallic: f32,
        specular: f32,
    ) -> Result<Self, MaterialError> {
        let values = [
            base_color[0],
            base_color[1],
            base_color[2],
            opacity,
            roughness,
            metallic,
            specular,
        ];
        if !values.iter().all(|value| value.is_finite()) {
            return Err(MaterialError::NonFinite);
        }
        if values.iter().any(|value| !(0.0..=1.0).contains(value)) {
            return Err(MaterialError::ParameterOutOfRange);
        }
        Ok(Self {
            base_color,
            opacity,
            roughness,
            metallic,
            specular,
            padding: 0.0,
        })
    }

    /// Converts legacy per-surfel RGBA without changing its interpretation:
    /// channels are treated as linear working values and clamped to [0, 1].
    /// Legacy materials are matte dielectrics with no specular lobe, preserving
    /// the existing diffuse-only appearance.
    pub fn from_legacy_rgba(rgba: [f32; 4]) -> Result<Self, MaterialError> {
        if !rgba.iter().all(|value| value.is_finite()) {
            return Err(MaterialError::NonFinite);
        }
        Self::new(
            [
                rgba[0].clamp(0.0, 1.0),
                rgba[1].clamp(0.0, 1.0),
                rgba[2].clamp(0.0, 1.0),
            ],
            rgba[3].clamp(0.0, 1.0),
            1.0,
            0.0,
            0.0,
        )
    }

    pub const fn base_color(&self) -> [f32; 3] {
        self.base_color
    }
    pub const fn opacity(&self) -> f32 {
        self.opacity
    }
    pub const fn roughness(&self) -> f32 {
        self.roughness
    }
    pub const fn metallic(&self) -> f32 {
        self.metallic
    }
    pub const fn specular(&self) -> f32 {
        self.specular
    }
}

impl Default for Material {
    fn default() -> Self {
        Self {
            base_color: [1.0, 1.0, 1.0],
            opacity: 1.0,
            roughness: 1.0,
            metallic: 0.0,
            specular: 0.0,
            padding: 0.0,
        }
    }
}

/// Append-only material storage. Existing IDs never change when materials are
/// added; unknown IDs resolve explicitly to the default material.
#[derive(Clone, Debug, PartialEq)]
pub struct MaterialTable {
    materials: Vec<Material>,
}

impl Default for MaterialTable {
    fn default() -> Self {
        Self::with_default(Material::default())
    }
}

impl MaterialTable {
    pub fn new() -> Self {
        Self::default()
    }

    /// Creates a table with a caller-selected fallback material at reserved ID zero.
    pub fn with_default(default: Material) -> Self {
        Self {
            materials: vec![default],
        }
    }

    /// Appends a material and returns its permanent table index.
    pub fn insert(&mut self, material: Material) -> Result<MaterialId, MaterialError> {
        let id =
            u32::try_from(self.materials.len()).map_err(|_| MaterialError::MaterialIdExhausted)?;
        // u32::MAX is reserved by the GPU legacy-RGBA path as "no material ID".
        if id == u32::MAX {
            return Err(MaterialError::MaterialIdExhausted);
        }
        self.materials.push(material);
        Ok(MaterialId(id))
    }

    /// Appends a compatibility material converted from legacy RGBA.
    pub fn insert_legacy_rgba(&mut self, rgba: [f32; 4]) -> Result<MaterialId, MaterialError> {
        self.insert(Material::from_legacy_rgba(rgba)?)
    }

    pub fn get(&self, id: MaterialId) -> Option<&Material> {
        self.materials.get(id.0 as usize)
    }

    /// Resolves an unknown ID to the material stored at reserved ID zero.
    pub fn resolve(&self, id: MaterialId) -> &Material {
        self.get(id).unwrap_or(&self.materials[0])
    }

    pub fn as_slice(&self) -> &[Material] {
        &self.materials
    }
}

#[cfg(test)]
mod tests {
    use super::{Material, MaterialError, MaterialId, MaterialTable};
    use std::mem::{align_of, offset_of, size_of};

    #[test]
    fn material_parameters_validate_finiteness_and_ranges() {
        assert_eq!(
            Material::new([f32::NAN, 0.0, 0.0], 1.0, 1.0, 0.0, 0.0),
            Err(MaterialError::NonFinite)
        );
        assert_eq!(
            Material::new([1.01, 0.0, 0.0], 1.0, 1.0, 0.0, 0.0),
            Err(MaterialError::ParameterOutOfRange)
        );
        assert_eq!(
            Material::new([0.0; 3], 1.0, 1.0, -0.1, 0.0),
            Err(MaterialError::ParameterOutOfRange)
        );
        assert!(Material::new([0.2, 0.4, 0.8], 0.5, 0.35, 0.7, 0.04).is_ok());
    }

    #[test]
    fn legacy_rgba_maps_to_matte_dielectric_without_changing_linear_values() {
        let material = Material::from_legacy_rgba([0.2, 0.4, 0.8, 0.5]).unwrap();
        assert_eq!(material.base_color(), [0.2, 0.4, 0.8]);
        assert_eq!(material.opacity(), 0.5);
        assert_eq!(material.roughness(), 1.0);
        assert_eq!(material.metallic(), 0.0);
        assert_eq!(material.specular(), 0.0);
        assert_eq!(
            Material::from_legacy_rgba([f32::INFINITY, 0.0, 0.0, 1.0]),
            Err(MaterialError::NonFinite)
        );
        let clamped = Material::from_legacy_rgba([2.0, -1.0, 0.5, 3.0]).unwrap();
        assert_eq!(clamped.base_color(), [1.0, 0.0, 0.5]);
        assert_eq!(clamped.opacity(), 1.0);
    }

    #[test]
    fn material_ids_are_append_only_and_unknown_ids_use_default() {
        let mut table = MaterialTable::new();
        let red = table.insert_legacy_rgba([1.0, 0.0, 0.0, 1.0]).unwrap();
        let blue = table.insert_legacy_rgba([0.0, 0.0, 1.0, 1.0]).unwrap();
        assert_eq!(red, MaterialId(1));
        assert_eq!(blue, MaterialId(2));
        assert_eq!(table.get(red).unwrap().base_color(), [1.0, 0.0, 0.0]);
        assert_eq!(table.get(blue).unwrap().base_color(), [0.0, 0.0, 1.0]);
        assert_eq!(table.resolve(MaterialId(u32::MAX)), &Material::default());
        assert_eq!(table.as_slice().len(), 3);
    }

    #[test]
    fn material_gpu_record_is_two_aligned_vec4_lanes() {
        assert_eq!(size_of::<Material>(), 32);
        assert_eq!(align_of::<Material>(), 16);
        assert_eq!(offset_of!(Material, base_color), 0);
        assert_eq!(offset_of!(Material, opacity), 12);
        assert_eq!(offset_of!(Material, roughness), 16);
        assert_eq!(offset_of!(Material, metallic), 20);
        assert_eq!(offset_of!(Material, specular), 24);
        assert_eq!(offset_of!(Material, padding), 28);
    }
}
