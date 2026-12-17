use std::ops::{Add, Div, Mul, Sub};

/// Small renderer-independent vector type for the CPU geometry reference path.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Vec3 {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

impl Vec3 {
    pub const ZERO: Self = Self::new(0.0, 0.0, 0.0);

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
            Some(self / length)
        }
    }

    pub fn abs(self) -> Self {
        Self::new(self.x.abs(), self.y.abs(), self.z.abs())
    }

    pub fn max(self, rhs: Self) -> Self {
        Self::new(self.x.max(rhs.x), self.y.max(rhs.y), self.z.max(rhs.z))
    }

    fn is_finite(self) -> bool {
        self.x.is_finite() && self.y.is_finite() && self.z.is_finite()
    }
}

impl Add for Vec3 {
    type Output = Self;

    fn add(self, rhs: Self) -> Self::Output {
        Self::new(self.x + rhs.x, self.y + rhs.y, self.z + rhs.z)
    }
}

impl Sub for Vec3 {
    type Output = Self;

    fn sub(self, rhs: Self) -> Self::Output {
        Self::new(self.x - rhs.x, self.y - rhs.y, self.z - rhs.z)
    }
}

impl Mul<f32> for Vec3 {
    type Output = Self;

    fn mul(self, rhs: f32) -> Self::Output {
        Self::new(self.x * rhs, self.y * rhs, self.z * rhs)
    }
}

impl Div<f32> for Vec3 {
    type Output = Self;

    fn div(self, rhs: f32) -> Self::Output {
        Self::new(self.x / rhs, self.y / rhs, self.z / rhs)
    }
}

/// Describes whether a field value is a true Euclidean signed distance.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DistanceQuality {
    ExactSignedDistance,
    ApproximateSignedDistance,
}

/// A field query result. The field is negative inside, zero on the surface,
/// and positive outside. The Lipschitz bound supports conservative stepping;
/// it does not imply that the value is an exact Euclidean distance.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FieldSample {
    pub value: f32,
    pub material_id: u32,
    pub lipschitz_bound: f32,
    pub distance_quality: DistanceQuality,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldError {
    NonFiniteGeometry,
    InvalidRadius,
    InvalidHalfExtents,
    InvalidCornerRadius,
    InvalidScale,
    InvalidEpsilon,
    NonFiniteQuery,
}

#[derive(Clone, Debug)]
pub struct FieldProgram {
    root: FieldNode,
}

#[derive(Clone, Debug)]
enum FieldNode {
    Sphere {
        center: Vec3,
        radius: f32,
        material_id: u32,
    },
    RoundedBox {
        center: Vec3,
        half_extents: Vec3,
        corner_radius: f32,
        material_id: u32,
    },
    Capsule {
        a: Vec3,
        b: Vec3,
        radius: f32,
        material_id: u32,
    },
    Union(Box<FieldNode>, Box<FieldNode>),
    Intersection(Box<FieldNode>, Box<FieldNode>),
    Difference {
        left: Box<FieldNode>,
        right: Box<FieldNode>,
        cut_material_id: u32,
    },
    Transform {
        child: Box<FieldNode>,
        translation: Vec3,
        rotation_euler: Vec3,
        uniform_scale: f32,
    },
}

impl FieldProgram {
    pub fn sphere(center: Vec3, radius: f32, material_id: u32) -> Result<Self, FieldError> {
        if !center.is_finite() || !radius.is_finite() {
            return Err(FieldError::NonFiniteGeometry);
        }
        if radius <= 0.0 {
            return Err(FieldError::InvalidRadius);
        }

        Ok(Self {
            root: FieldNode::Sphere {
                center,
                radius,
                material_id,
            },
        })
    }

    /// A rounded box with half-extents and an additional edge-rounding radius.
    pub fn rounded_box(
        center: Vec3,
        half_extents: Vec3,
        corner_radius: f32,
        material_id: u32,
    ) -> Result<Self, FieldError> {
        if !center.is_finite() || !half_extents.is_finite() || !corner_radius.is_finite() {
            return Err(FieldError::NonFiniteGeometry);
        }
        if half_extents.x <= 0.0 || half_extents.y <= 0.0 || half_extents.z <= 0.0 {
            return Err(FieldError::InvalidHalfExtents);
        }
        if corner_radius < 0.0 {
            return Err(FieldError::InvalidCornerRadius);
        }

        Ok(Self {
            root: FieldNode::RoundedBox {
                center,
                half_extents,
                corner_radius,
                material_id,
            },
        })
    }

    pub fn capsule(
        a: Vec3,
        b: Vec3,
        radius: f32,
        material_id: u32,
    ) -> Result<Self, FieldError> {
        if !a.is_finite() || !b.is_finite() || !radius.is_finite() {
            return Err(FieldError::NonFiniteGeometry);
        }
        if radius <= 0.0 {
            return Err(FieldError::InvalidRadius);
        }

        Ok(Self {
            root: FieldNode::Capsule {
                a,
                b,
                radius,
                material_id,
            },
        })
    }

    pub fn union(left: Self, right: Self) -> Self {
        Self {
            root: FieldNode::Union(Box::new(left.root), Box::new(right.root)),
        }
    }

    pub fn intersection(left: Self, right: Self) -> Self {
        Self {
            root: FieldNode::Intersection(Box::new(left.root), Box::new(right.root)),
        }
    }

    pub fn difference(left: Self, right: Self, cut_material_id: u32) -> Self {
        Self {
            root: FieldNode::Difference {
                left: Box::new(left.root),
                right: Box::new(right.root),
                cut_material_id,
            },
        }
    }

    /// Applies translation, X/Y/Z Euler rotation, and positive uniform scale.
    /// Non-uniform scale is rejected because no single scalar preserves SDF distance.
    pub fn transformed(
        self,
        translation: Vec3,
        rotation_euler: Vec3,
        uniform_scale: f32,
    ) -> Result<Self, FieldError> {
        if !translation.is_finite() || !rotation_euler.is_finite() || !uniform_scale.is_finite() {
            return Err(FieldError::NonFiniteGeometry);
        }
        if uniform_scale <= 0.0 {
            return Err(FieldError::InvalidScale);
        }

        Ok(Self {
            root: FieldNode::Transform {
                child: Box::new(self.root),
                translation,
                rotation_euler,
                uniform_scale,
            },
        })
    }

    pub fn sample(&self, position: Vec3) -> Result<FieldSample, FieldError> {
        if !position.is_finite() {
            return Err(FieldError::NonFiniteQuery);
        }
        Ok(self.root.sample(position))
    }

    /// Estimates the outward unit normal with central finite differences.
    pub fn normal(&self, position: Vec3, epsilon: f32) -> Result<Option<Vec3>, FieldError> {
        if !epsilon.is_finite() || epsilon <= 0.0 {
            return Err(FieldError::InvalidEpsilon);
        }
        if !position.is_finite() {
            return Err(FieldError::NonFiniteQuery);
        }

        let dx = self.root.sample(position + Vec3::new(epsilon, 0.0, 0.0)).value
            - self.root.sample(position - Vec3::new(epsilon, 0.0, 0.0)).value;
        let dy = self.root.sample(position + Vec3::new(0.0, epsilon, 0.0)).value
            - self.root.sample(position - Vec3::new(0.0, epsilon, 0.0)).value;
        let dz = self.root.sample(position + Vec3::new(0.0, 0.0, epsilon)).value
            - self.root.sample(position - Vec3::new(0.0, 0.0, epsilon)).value;

        Ok(Vec3::new(dx, dy, dz).normalized())
    }
}

impl FieldNode {
    fn sample(&self, position: Vec3) -> FieldSample {
        match self {
            Self::Sphere {
                center,
                radius,
                material_id,
            } => FieldSample {
                value: (position - *center).length() - *radius,
                material_id: *material_id,
                lipschitz_bound: 1.0,
                distance_quality: DistanceQuality::ExactSignedDistance,
            },
            Self::RoundedBox {
                center,
                half_extents,
                corner_radius,
                material_id,
            } => {
                let q = (position - *center).abs() - *half_extents;
                let outside = q.max(Vec3::ZERO).length();
                let inside = q.x.max(q.y.max(q.z)).min(0.0);
                FieldSample {
                    value: outside + inside - *corner_radius,
                    material_id: *material_id,
                    lipschitz_bound: 1.0,
                    distance_quality: DistanceQuality::ExactSignedDistance,
                }
            }
            Self::Capsule {
                a,
                b,
                radius,
                material_id,
            } => {
                let pa = position - *a;
                let ba = *b - *a;
                let denominator = ba.dot(ba);
                let h = if denominator > f32::EPSILON {
                    (pa.dot(ba) / denominator).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                FieldSample {
                    value: (pa - ba * h).length() - *radius,
                    material_id: *material_id,
                    lipschitz_bound: 1.0,
                    distance_quality: DistanceQuality::ExactSignedDistance,
                }
            }
            Self::Union(left, right) => {
                let a = left.sample(position);
                let b = right.sample(position);
                let chosen = if a.value <= b.value { a } else { b };
                FieldSample {
                    distance_quality: DistanceQuality::ApproximateSignedDistance,
                    lipschitz_bound: a.lipschitz_bound.max(b.lipschitz_bound),
                    ..chosen
                }
            }
            Self::Intersection(left, right) => {
                let a = left.sample(position);
                let b = right.sample(position);
                let chosen = if a.value >= b.value { a } else { b };
                FieldSample {
                    distance_quality: DistanceQuality::ApproximateSignedDistance,
                    lipschitz_bound: a.lipschitz_bound.max(b.lipschitz_bound),
                    ..chosen
                }
            }
            Self::Difference {
                left,
                right,
                cut_material_id,
            } => {
                let a = left.sample(position);
                let b = right.sample(position);
                let cut_value = -b.value;
                let (value, material_id) = if cut_value > a.value {
                    (cut_value, *cut_material_id)
                } else {
                    (a.value, a.material_id)
                };
                FieldSample {
                    value,
                    material_id,
                    lipschitz_bound: a.lipschitz_bound.max(b.lipschitz_bound),
                    distance_quality: DistanceQuality::ApproximateSignedDistance,
                }
            }
            Self::Transform {
                child,
                translation,
                rotation_euler,
                uniform_scale,
            } => {
                let translated = position - *translation;
                let local = inverse_rotate_euler(translated, *rotation_euler) / *uniform_scale;
                let mut sample = child.sample(local);
                sample.value *= *uniform_scale;
                sample
            }
        }
    }
}

/// Inverse of the engine rotation order: X first, then Y, then Z.
fn inverse_rotate_euler(value: Vec3, angles: Vec3) -> Vec3 {
    let (sin_z, cos_z) = (-angles.z).sin_cos();
    let after_z = Vec3::new(
        cos_z * value.x - sin_z * value.y,
        sin_z * value.x + cos_z * value.y,
        value.z,
    );

    let (sin_y, cos_y) = (-angles.y).sin_cos();
    let after_y = Vec3::new(
        cos_y * after_z.x + sin_y * after_z.z,
        after_z.y,
        -sin_y * after_z.x + cos_y * after_z.z,
    );

    let (sin_x, cos_x) = (-angles.x).sin_cos();
    Vec3::new(
        after_y.x,
        cos_x * after_y.y - sin_x * after_y.z,
        sin_x * after_y.y + cos_x * after_y.z,
    )
}

#[cfg(test)]
mod tests {
    use super::{DistanceQuality, FieldError, FieldProgram, Vec3};

    const EPS: f32 = 1.0e-4;

    fn close(actual: f32, expected: f32, tolerance: f32) {
        assert!(
            (actual - expected).abs() <= tolerance,
            "expected {expected}, got {actual} (tolerance {tolerance})"
        );
    }

    #[test]
    fn sphere_returns_exact_signed_distance() {
        let sphere = FieldProgram::sphere(Vec3::ZERO, 2.0, 7).unwrap();

        let center = sphere.sample(Vec3::ZERO).unwrap();
        assert_eq!(center.distance_quality, DistanceQuality::ExactSignedDistance);
        assert_eq!(center.material_id, 7);
        close(center.value, -2.0, EPS);

        let outside = sphere.sample(Vec3::new(3.0, 0.0, 0.0)).unwrap();
        close(outside.value, 1.0, EPS);
        close(outside.lipschitz_bound, 1.0, EPS);
    }

    #[test]
    fn rounded_box_handles_face_and_corner_distance() {
        let rounded = FieldProgram::rounded_box(
            Vec3::ZERO,
            Vec3::new(1.0, 1.0, 1.0),
            0.25,
            3,
        )
        .unwrap();

        close(rounded.sample(Vec3::ZERO).unwrap().value, -1.25, EPS);
        close(
            rounded.sample(Vec3::new(2.0, 0.0, 0.0)).unwrap().value,
            0.75,
            EPS,
        );
        close(
            rounded.sample(Vec3::new(2.0, 2.0, 0.0)).unwrap().value,
            1.1642135,
            1.0e-5,
        );
    }

    #[test]
    fn capsule_distance_handles_segment_and_degenerate_segment() {
        let capsule = FieldProgram::capsule(
            Vec3::new(0.0, -1.0, 0.0),
            Vec3::new(0.0, 1.0, 0.0),
            1.0,
            4,
        )
        .unwrap();

        close(capsule.sample(Vec3::new(2.0, 0.0, 0.0)).unwrap().value, 1.0, EPS);
        close(capsule.sample(Vec3::ZERO).unwrap().value, -1.0, EPS);

        let degenerate = FieldProgram::capsule(Vec3::ZERO, Vec3::ZERO, 2.0, 5).unwrap();
        close(
            degenerate.sample(Vec3::new(3.0, 0.0, 0.0)).unwrap().value,
            1.0,
            EPS,
        );
    }

    #[test]
    fn csg_composition_marks_distance_approximate_and_selects_material() {
        let left = FieldProgram::sphere(Vec3::new(-0.5, 0.0, 0.0), 1.0, 10).unwrap();
        let right = FieldProgram::sphere(Vec3::new(0.5, 0.0, 0.0), 1.0, 20).unwrap();
        let union = FieldProgram::union(left.clone(), right.clone());
        let intersection = FieldProgram::intersection(left.clone(), right.clone());
        let difference = FieldProgram::difference(left, right, 99);

        let union_sample = union.sample(Vec3::ZERO).unwrap();
        assert_eq!(union_sample.distance_quality, DistanceQuality::ApproximateSignedDistance);
        assert_eq!(union_sample.material_id, 10);
        close(union_sample.value, -0.5, EPS);
        close(intersection.sample(Vec3::ZERO).unwrap().value, -0.5, EPS);

        let cut = difference.sample(Vec3::ZERO).unwrap();
        close(cut.value, 0.5, EPS);
        assert_eq!(cut.material_id, 99);
        assert_eq!(cut.distance_quality, DistanceQuality::ApproximateSignedDistance);
    }

    #[test]
    fn uniform_transform_applies_translation_rotation_and_scale() {
        let rounded = FieldProgram::rounded_box(
            Vec3::ZERO,
            Vec3::new(2.0, 1.0, 1.0),
            0.0,
            11,
        )
        .unwrap()
        .transformed(
            Vec3::new(10.0, 0.0, 0.0),
            Vec3::new(0.0, 0.0, std::f32::consts::FRAC_PI_2),
            2.0,
        )
        .unwrap();

        close(
            rounded.sample(Vec3::new(10.0, 3.0, 0.0)).unwrap().value,
            -1.0,
            1.0e-4,
        );
    }

    #[test]
    fn normals_point_outward_and_are_unit_length() {
        let sphere = FieldProgram::sphere(Vec3::ZERO, 2.0, 1).unwrap();
        let normal = sphere.normal(Vec3::new(2.0, 0.0, 0.0), 1.0e-3).unwrap().unwrap();
        close(normal.x, 1.0, 1.0e-4);
        close(normal.y, 0.0, 1.0e-4);
        close(normal.z, 0.0, 1.0e-4);
        close(normal.length(), 1.0, 1.0e-4);
    }

    #[test]
    fn invalid_geometry_and_queries_are_rejected() {
        assert!(matches!(
            FieldProgram::sphere(Vec3::ZERO, 0.0, 0),
            Err(FieldError::InvalidRadius)
        ));
        assert!(matches!(
            FieldProgram::rounded_box(Vec3::ZERO, Vec3::new(1.0, 0.0, 1.0), 0.0, 0),
            Err(FieldError::InvalidHalfExtents)
        ));
        assert!(matches!(
            FieldProgram::sphere(Vec3::ZERO, 1.0, 0)
                .unwrap()
                .transformed(Vec3::ZERO, Vec3::ZERO, 0.0),
            Err(FieldError::InvalidScale)
        ));
        let sphere = FieldProgram::sphere(Vec3::ZERO, 1.0, 0).unwrap();
        assert!(matches!(
            sphere.sample(Vec3::new(f32::NAN, 0.0, 0.0)),
            Err(FieldError::NonFiniteQuery)
        ));
        assert!(matches!(
            sphere.normal(Vec3::ZERO, 0.0),
            Err(FieldError::InvalidEpsilon)
        ));
    }
}
