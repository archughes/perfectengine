#![allow(dead_code)]
use crate::graphics::operations::Operations;
use crate::graphics::surfel_renderer::{RenderSurfel, SurfelVec3};
use crate::types::{pixel::Pixel, view_state::ViewState};
use async_std::fs;
use mshio::mshfile::ElementType;
use std::collections::HashMap;
use std::env;

pub async fn load_msh_file_with_texture(id: u32) -> (Vec<Pixel>, usize) {
    let mut pixels: Vec<Pixel> = vec![];
    let current_dir = env::current_dir().expect("Failed to get current directory");

    let mesh_file_path = current_dir.join("mesh_output.msh");
    let msh_bytes = fs::read(mesh_file_path).await.unwrap();
    let parser_result = mshio::parse_msh_bytes(msh_bytes.as_slice());

    let texture_file_path = current_dir.join("texture.png");
    let img = fs::read(texture_file_path)
        .await
        .expect("Failed to read image");
    let img = image::load_from_memory(&img)
        .expect("Failed to decode image")
        .to_rgba8();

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
                let (rx, ry, rz) = Operations::rotate((x, y, z), (angle_x, angle_y, 0.0));
                let scale_factor = 280.0 / (220.0 + rz * 0.0);
                let (tx, ty) =
                    Operations::project((rx, ry, rz), scale_factor, width as f32, height as f32);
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
    load_texture(
        &mut pixels,
        count,
        view_state,
        width,
        height,
        "flower.png",
        0,
        40,
    )
    .await;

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
    load_texture(
        &mut pixels,
        count,
        view_state,
        width,
        height,
        "flower.png",
        0,
        40,
    )
    .await;

    (pixels, count)
}

/// Reuses the original teapot MSH node cloud, point colors, and ordering, adding
/// per-node normals from the actual MSH surface elements for oriented rendering.
pub async fn load_msh_file_as_surfels(id: u32) -> (Vec<RenderSurfel>, usize) {
    let (pixels, count) = load_msh_file_with_texture(id).await;
    let normals = load_msh_vertex_normals().await;

    assert_eq!(
        pixels.len(),
        normals.len(),
        "teapot node/normal count mismatch; surfel and Pixel paths must share one node set"
    );

    let surfels = pixels
        .into_iter()
        .zip(normals.into_iter())
        .map(|(pixel, normal)| RenderSurfel {
            position: SurfelVec3::new(pixel.x, pixel.y, pixel.z),
            normal,
            // The original Pixel path paints a 2x2 block at the default
            // camera. A radius of 0.8 gives an approximately equal-area disk
            // after projection, rather than collapsing every sample to one pixel.
            radius: pixel.size_factor.abs().max(1.0e-4) * 0.8,
            color: [pixel.r, pixel.g, pixel.b, pixel.a],
        })
        .collect();

    (surfels, count)
}

async fn load_msh_vertex_normals() -> Vec<SurfelVec3> {
    let current_dir = env::current_dir().expect("Failed to locate the repository root");
    let mesh_file_path = current_dir.join("mesh_output.msh");
    let msh_bytes = fs::read(mesh_file_path)
        .await
        .expect("Failed to read mesh_output.msh while building teapot surfels");
    let mesh = mshio::parse_msh_bytes(msh_bytes.as_slice()).unwrap_or_else(|error| {
        panic!("Failed to parse mesh_output.msh for surfel normals: {error}")
    });

    let node_data = mesh
        .data
        .nodes
        .as_ref()
        .expect("mesh_output.msh has no $Nodes section");
    let mut positions = Vec::<[f32; 3]>::with_capacity(node_data.num_nodes as usize);
    let mut node_indices = HashMap::<u64, usize>::with_capacity(node_data.num_nodes as usize);
    let mut global_offset = 0usize;

    // mshio stores an explicit tag->local-index map when the complete node
    // section is sparse. Otherwise tags are contiguous from min_node_tag.
    for block in &node_data.node_blocks {
        let base_index = positions.len();
        let mut tags_by_index = vec![None; block.nodes.len()];

        if let Some(tag_map) = &block.node_tags {
            for (tag, local_index) in tag_map {
                if *local_index < tags_by_index.len() {
                    tags_by_index[*local_index] = Some(*tag);
                }
            }
        } else {
            for (local_index, slot) in tags_by_index.iter_mut().enumerate() {
                *slot = Some(node_data.min_node_tag + (global_offset + local_index) as u64);
            }
        }

        for (local_index, node) in block.nodes.iter().enumerate() {
            let vertex_index = base_index + local_index;
            positions.push([node.x as f32, node.y as f32, node.z as f32]);
            let tag = tags_by_index[local_index].unwrap_or_else(|| {
                panic!("MSH node block is missing the tag for local node {local_index}")
            });
            node_indices.insert(tag, vertex_index);
        }
        global_offset += block.nodes.len();
    }

    assert!(
        !positions.is_empty(),
        "mesh_output.msh contains no teapot nodes"
    );

    let mut normal_sums = vec![[0.0_f32; 3]; positions.len()];
    let element_data = mesh
        .data
        .elements
        .as_ref()
        .expect("mesh_output.msh has no $Elements section");
    let mut face_count = 0usize;

    for block in &element_data.element_blocks {
        if block.entity_dim != 2 {
            continue;
        }
        for element in &block.elements {
            let Some(corner_count) = surface_corner_count(block.element_type, element.nodes.len())
            else {
                continue;
            };
            if element.nodes.len() < corner_count {
                continue;
            }

            let mut indices = vec![0usize; corner_count];
            let mut valid = true;
            for corner in 0..corner_count {
                match node_indices.get(&element.nodes[corner]) {
                    Some(index) => indices[corner] = *index,
                    None => {
                        valid = false;
                        break;
                    }
                }
            }
            if !valid {
                continue;
            }

            // Newell's area-weighted polygon normal handles triangles and quads.
            let mut face_normal = [0.0_f32; 3];
            for corner in 0..corner_count {
                let a = positions[indices[corner]];
                let b = positions[indices[(corner + 1) % corner_count]];
                face_normal[0] += (a[1] - b[1]) * (a[2] + b[2]);
                face_normal[1] += (a[2] - b[2]) * (a[0] + b[0]);
                face_normal[2] += (a[0] - b[0]) * (a[1] + b[1]);
            }

            let length_sq = face_normal[0] * face_normal[0]
                + face_normal[1] * face_normal[1]
                + face_normal[2] * face_normal[2];
            if !length_sq.is_finite() || length_sq <= 1.0e-16 {
                continue;
            }

            for corner in 0..corner_count {
                let sum = &mut normal_sums[indices[corner]];
                sum[0] += face_normal[0];
                sum[1] += face_normal[1];
                sum[2] += face_normal[2];
            }
            face_count += 1;
        }
    }

    assert!(
        face_count > 0,
        "mesh_output.msh has no supported 2D surface elements"
    );

    let mut normals = Vec::with_capacity(positions.len());
    for (position, sum) in positions.iter().zip(normal_sums.iter()) {
        let length_sq = sum[0] * sum[0] + sum[1] * sum[1] + sum[2] * sum[2];
        let normal = if length_sq.is_finite() && length_sq > 1.0e-16 {
            let inverse_length = length_sq.sqrt().recip();
            [
                sum[0] * inverse_length,
                sum[1] * inverse_length,
                sum[2] * inverse_length,
            ]
        } else {
            // Retain unreferenced/degenerate CAD nodes in the one-to-one point
            // cloud with a stable radial fallback rather than dropping samples.
            let radial_length_sq =
                position[0] * position[0] + position[1] * position[1] + position[2] * position[2];
            if radial_length_sq.is_finite() && radial_length_sq > 1.0e-16 {
                let inverse_length = radial_length_sq.sqrt().recip();
                [
                    position[0] * inverse_length,
                    position[1] * inverse_length,
                    position[2] * inverse_length,
                ]
            } else {
                [0.0, 0.0, 1.0]
            }
        };

        // Match model_helper's initial 4.5-radian X rotation used for positions.
        let rotated = Operations::rotate((normal[0], normal[1], normal[2]), (4.5, 0.0, 0.0));
        let rotated_length =
            (rotated.0 * rotated.0 + rotated.1 * rotated.1 + rotated.2 * rotated.2)
                .sqrt()
                .max(1.0e-8);
        normals.push(SurfelVec3::new(
            rotated.0 / rotated_length,
            rotated.1 / rotated_length,
            rotated.2 / rotated_length,
        ));
    }

    normals
}

fn surface_corner_count(element_type: ElementType, node_count: usize) -> Option<usize> {
    use ElementType::*;

    match element_type {
        Tri3 | Tri6 | Tri9 | Tri10 | Tri12 | Tri15 | Tri15i | Tri21 | Tri28 | Tri36 | Tri45
        | Tri55 | Tri66 | Tri18 | Tri21i | Tri24 | Tri27 | Tri30 | TriB | TriSub | TriMini
        | Trih4 => Some(3),

        Qua4 | Qua8 | Qua9 | Qua12 | Qua16 | Qua16i | Qua20 | Qua24 | Qua25 | Qua28 | Qua32
        | Qua36 | Qua36i | Qua40 | Qua49 | Qua64 | Qua81 | Qua100 | Qua121 => Some(4),

        Polyg | PolygB if node_count >= 3 => Some(node_count),
        _ => None,
    }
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

async fn load_texture(
    pixels: &mut Vec<Pixel>,
    count: usize,
    view_state: ViewState,
    width: f32,
    height: f32,
    path: &str,
    wd: u32,
    hd: u32,
) {
    let current_dir = env::current_dir().expect("Failed to get current directory");
    let texture_file_path = current_dir.join(path);
    let img = fs::read(texture_file_path)
        .await
        .expect("Failed to read image");
    let img = image::load_from_memory(&img)
        .expect("Failed to decode image")
        .to_rgba8();

    let (f_width, f_height) = img.dimensions();
    // Keep the texture's screen-space origin signed: source images can be larger
    // than the viewport or have negative placement offsets.
    let texture_origin_x = i64::from(width as u32 / 2) - i64::from(f_width / 2) + i64::from(wd);
    let texture_origin_y = i64::from(height as u32 / 2) - i64::from(f_height / 2) + i64::from(hd);

    for i in 0..count {
        let pixel = &mut pixels[i];

        let (rx, ry, rz) = Operations::rotate(
            (pixel.x, pixel.y, pixel.z),
            (view_state.angle_x, view_state.angle_y, 0.0),
        );
        let scale_factor = view_state.scale / (view_state.camera_z - rz);
        let (tx, ty) = Operations::project((rx, ry, rz), scale_factor, width as f32, height as f32);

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
        assert_eq!(texture_pixel_coordinates(9, 20, 10, 10, 32, 32), None);
        assert_eq!(texture_pixel_coordinates(20, 9, 10, 10, 32, 32), None);
    }

    #[test]
    fn rejects_negative_projected_screen_coordinates() {
        assert_eq!(texture_pixel_coordinates(-1, 20, 0, 0, 32, 32), None);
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
