use super::pixel::Pixel;

// Reserved for the scene/object layer; the current demo still loads a flat pixel list.
#[allow(dead_code)]
pub struct Object {
    pub id: u32,
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub angle_x: f32,
    pub angle_y: f32,
    pub angle_z: f32,
    pub pixels: Vec<Pixel>,
}
