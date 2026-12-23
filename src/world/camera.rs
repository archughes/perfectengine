//! Perspective fly/walk camera. Yaw 0 looks towards -z; pitch is positive up.

use crate::geometry::implicit::Vec3;
use super::terrain::Terrain;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Camera {
    pub position: Vec3,
    pub yaw: f32,
    pub pitch: f32,
    /// Vertical field of view in radians.
    pub fov: f32,
}

impl Camera {
    pub fn looking_at(position: Vec3, target: Vec3, fov_degrees: f32) -> Self {
        let d = target - position;
        Self {
            position,
            yaw: d.x.atan2(-d.z),
            pitch: d.y.atan2((d.x * d.x + d.z * d.z).sqrt()),
            fov: fov_degrees.to_radians(),
        }
    }

    /// Orthonormal (right, up, forward).
    pub fn basis(&self) -> (Vec3, Vec3, Vec3) {
        let forward = Vec3::new(
            self.yaw.sin() * self.pitch.cos(),
            self.pitch.sin(),
            -self.yaw.cos() * self.pitch.cos(),
        );
        let right = Vec3::new(self.yaw.cos(), 0.0, self.yaw.sin());
        (right, right.cross(forward), forward)
    }

    /// Moves in camera space; `motion` is (right, up, forward) in metres.
    pub fn travel(&mut self, motion: Vec3) {
        let (right, _, forward) = self.basis();
        self.position = self.position + right * motion.x + Vec3::new(0.0, motion.y, 0.0) + forward * motion.z;
    }

    pub fn turn(&mut self, yaw: f32, pitch: f32) {
        self.yaw = (self.yaw + yaw).rem_euclid(std::f32::consts::TAU);
        self.pitch = (self.pitch + pitch).clamp(-1.54, 1.54);
    }

    /// Keeps the camera out of the ground, or glued at eye height when walking.
    pub fn collide(&mut self, terrain: &Terrain, walking: bool) {
        let ground = terrain.height(self.position.x, self.position.z).max(0.0);
        if walking {
            self.position.y = ground + 1.7;
        } else {
            self.position.y = self.position.y.max(ground + 0.35);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn looking_at_points_the_forward_axis_at_the_target() {
        let eye = Vec3::new(3.0, 2.0, -5.0);
        for target in [Vec3::new(10.0, 4.0, 1.0), Vec3::new(-4.0, -3.0, -9.0), Vec3::new(3.0, 9.0, 40.0)] {
            let camera = Camera::looking_at(eye, target, 60.0);
            let (right, up, forward) = camera.basis();
            let expected = (target - eye).normalized().unwrap();
            assert!((forward - expected).length() < 1.0e-4);
            assert!(right.dot(up).abs() < 1.0e-5 && right.dot(forward).abs() < 1.0e-5);
            // Right-handed, y-up: right x up points back towards the viewer.
            assert!((right.cross(up) + forward).length() < 1.0e-4);
            assert!(up.y > 0.0);
        }
    }

    #[test]
    fn walking_follows_the_ground() {
        let terrain = Terrain::flat(64, 256.0, 5.0);
        let mut camera = Camera::looking_at(Vec3::new(0.0, 50.0, 0.0), Vec3::new(1.0, 50.0, 0.0), 60.0);
        camera.collide(&terrain, false);
        assert_eq!(camera.position.y, 50.0);
        camera.collide(&terrain, true);
        assert!((camera.position.y - 6.7).abs() < 1.0e-3);
    }
}
