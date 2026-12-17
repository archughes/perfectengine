#![allow(dead_code)]
use std::env;
use async_std::fs;
use image::GenericImageView;
use crate::types::{pixel::Pixel, view_state::ViewState};
use crate::graphics::operations::Operations;

pub async fn load_msh_file_with_texture(id: u32) -> (Vec<Pixel>, usize) {
    let mut pixels: Vec<Pixel> = vec![];
    let current_dir = env::current_dir().expect("Failed to get current directory");
    
    let mesh_file_path = current_dir.join("mesh_output.msh");
    let msh_bytes = fs::read(mesh_file_path).await.unwrap();
    let parser_result = mshio::parse_msh_bytes(msh_bytes.as_slice());

    let texture_file_path = current_dir.join("texture.png");
    let img = fs::read(texture_file_path).await.expect("Failed to read image");
    let img = image::load_from_memory(&img).expect("Failed to decode image").to_rgba8();

    let width = 800.0;
    let height = 800.0;

    let mut count = 0;

    if let Some(nodes) = parser_result.unwrap().data.nodes {
        for node_block in nodes.node_blocks {
            for node in node_block.nodes {
                let x = node.x as f32;
                let y = node.y as f32;
                let z = node.z as f32;

                let angle_x: f32 = 4.5;
                let angle_y: f32 = 0.0;
                let (rx, ry, rz) = Operations::rotate(
                    (x, y, z), 
                    (angle_x, angle_y, 0.0)
                );
                let scale_factor = 280.0 / (220.0 + rz * 0.0);
                let (tx, ty) = Operations::project(
                    (rx, ry, rz), 
                    scale_factor,
                    width as f32, 
                    height as f32
                );
                let rgba = img.get_pixel(tx as u32, ty as u32);

                pixels.push(Pixel {
                    id,
                    x: rx,
                    y: ry,
                    z: rz,
                    r: rgba[0] as f32 / 255.0,
                    g: rgba[1] as f32 / 255.0,
                    b: rgba[2] as f32 / 255.0,
                    a: rgba[3] as f32 / 255.0,
                    size_factor: 1.0,
                });

                count += 1;
            }
        }
    }

    // nature PNG Designed By maafin from https://pngtree.com/freepng/red-flowers-3d_4825408.html?sol=downref&id=bef
    let view_state = ViewState { 
        angle_x: 0.0,
        angle_y: 0.0,
        angle_z: 0.0,
        scale: 300.0,
        c_angle_x: 0.0,
        c_angle_y: 0.0,
        c_angle_z: 0.0,
        l_angle_x: 0.0,
        l_angle_y: 0.0,
        l_angle_z: 0.0,
        camera_x: 0.0,
        camera_y: 0.0,
        camera_z: 150.0,
        ref_x: 0.0,
        ref_y: 0.0,
        ref_z: 0.0,
        z_offset: 30.0,
    };
    load_texture(&mut pixels, count, view_state, width, height, "flower.png", 0, 40).await;

    let view_state = ViewState { 
        angle_x: 0.45,
        angle_y: 3.32,
        angle_z: 0.0,
        scale: 300.0,
        c_angle_x: 0.0,
        c_angle_y: 0.0,
        c_angle_z: 0.0,
        l_angle_x: 0.0,
        l_angle_y: 0.0,
        l_angle_z: 0.0,
        camera_x: 0.0,
        camera_y: 0.0,
        camera_z: 150.0,
        ref_x: 0.0,
        ref_y: 0.0,
        ref_z: 0.0,
        z_offset: 30.0,
    };
    load_texture(&mut pixels, count, view_state, width, height, "flower.png",0, 40).await;

    (pixels, count)
}

/// Maps a projected screen coordinate into a centered texture without unsigned underflow.
fn texture_pixel_coordinates(
    screen_x: i32,
    screen_y: i32,
    texture_origin_x: i64,
    texture_origin_y: i64,
    texture_width: u32,
    texture_height: u32,
) -> Option<(u32, u32)> {
    let image_x = i64::from(screen_x) - texture_origin_x;
    let image_y = i64::from(screen_y) - texture_origin_y;

    if image_x < 0
        || image_y < 0
        || image_x >= i64::from(texture_width)
        || image_y >= i64::from(texture_height)
    {
        return None;
    }

    Some((image_x as u32, image_y as u32))
}

async fn load_texture(pixels: &mut Vec<Pixel>, count: usize, view_state: ViewState, width: f32, height: f32, path: &str, wd: u32, hd: u32) {
    let current_dir = env::current_dir().expect("Failed to get current directory");
    let texture_file_path = current_dir.join(path);
    let img = fs::read(texture_file_path).await.expect("Failed to read image");
    let img = image::load_from_memory(&img).expect("Failed to decode image").to_rgba8();
    
    let (f_width, f_height) = img.dimensions();
    // Keep the texture's screen-space origin signed: source images can be larger
    // than the viewport or have negative placement offsets.
    let texture_origin_x =
        i64::from(width as u32 / 2) - i64::from(f_width / 2) + i64::from(wd);
    let texture_origin_y =
        i64::from(height as u32 / 2) - i64::from(f_height / 2) + i64::from(hd);

    for i in 0..count {
        let pixel = &mut pixels[i];

        let (rx, ry, rz) = Operations::rotate(
            (pixel.x, pixel.y, pixel.z), 
            (view_state.angle_x, view_state.angle_y, 0.0) 
        );
        let scale_factor = view_state.scale / (view_state.camera_z - rz);
        let (tx, ty) = Operations::project(
            (rx, ry, rz), 
            scale_factor,
            width as f32, 
            height as f32
        );

        if rz < 0.0 {
            if let Some((image_x, image_y)) = texture_pixel_coordinates(
                tx,
                ty,
                texture_origin_x,
                texture_origin_y,
                f_width,
                f_height,
            ) {
                let rgba = img.get_pixel(image_x, image_y);
                if rgba[3] != 0 {
                    pixel.r = rgba[0] as f32 / 255.0;
                    pixel.g = rgba[1] as f32 / 255.0;
                    pixel.b = rgba[2] as f32 / 255.0;
                    pixel.a = rgba[3] as f32 / 255.0;
                }
            }
        }
    }
}


#[cfg(test)]
mod texture_coordinate_tests {
    use super::texture_pixel_coordinates;

    #[test]
    fn rejects_coordinates_left_or_above_texture_origin() {
        assert_eq!(
            texture_pixel_coordinates(9, 20, 10, 10, 32, 32),
            None
        );
        assert_eq!(
            texture_pixel_coordinates(20, 9, 10, 10, 32, 32),
            None
        );
    }

    #[test]
    fn rejects_negative_projected_screen_coordinates() {
        assert_eq!(
            texture_pixel_coordinates(-1, 20, 0, 0, 32, 32),
            None
        );
    }

    #[test]
    fn accepts_valid_texture_coordinates() {
        assert_eq!(
            texture_pixel_coordinates(15, 27, 10, 20, 32, 32),
            Some((5, 7))
        );
    }

    #[test]
    fn supports_texture_origins_outside_the_viewport() {
        assert_eq!(
            texture_pixel_coordinates(0, 0, -10, -12, 32, 32),
            Some((10, 12))
        );
    }
}
