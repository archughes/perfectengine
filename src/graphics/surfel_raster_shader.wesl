struct Uniforms {
    angle_x: f32,
    angle_y: f32,
    angle_z: f32,
    c_angle_x: f32,
    c_angle_y: f32,
    c_angle_z: f32,
    l_angle_x: f32,
    l_angle_y: f32,
    l_angle_z: f32,
    scale: f32,
    canvas_width: f32,
    canvas_height: f32,
    light_x: f32,
    light_y: f32,
    light_z: f32,
    intensity: f32,
    camera_x: f32,
    camera_y: f32,
    camera_z: f32,
    ref_x: f32,
    ref_y: f32,
    ref_z: f32,
    z_offset: f32,
    lighting_model: u32,
    padding0: u32,
    padding1: u32,
    padding2: u32,
    padding3: u32,
};

struct TransformedSurfel {
    screen_depth_scale: vec4<f32>,
    world_position_radius: vec4<f32>,
    world_normal: vec4<f32>,
    axis_u: vec4<f32>,
    axis_v: vec4<f32>,
    color: vec4<f32>,
    material_id: vec4<u32>,
};

struct BatchParams {
    base_index: u32,
    padding0: u32,
    padding1: u32,
    padding2: u32,
};

@group(0) @binding(0) var<uniform> uniforms: Uniforms;
@group(0) @binding(1) var<storage, read> surfels: array<TransformedSurfel>;
@group(0) @binding(2) var<storage, read_write> depth_buffer: array<atomic<u32>>;
@group(0) @binding(3) var<storage, read_write> owner_buffer: array<atomic<u32>>;
@group(0) @binding(4) var<uniform> batch: BatchParams;
@group(0) @binding(5) var<storage, read_write> transparency_buffer: array<atomic<u32>>;

fn ordered_float_bits(value: f32) -> u32 {
    // CPU depth comparison treats negative and positive zero as equal.
    let bits = select(bitcast<u32>(value), 0u, value == 0.0);
    if ((bits & 0x80000000u) != 0u) {
        return ~bits;
    }
    return bits ^ 0x80000000u;
}

fn write_coverage(
    x: i32,
    y: i32,
    depth_key: u32,
    global_index: u32,
    alpha: f32,
    stage: u32
) {
    let width = i32(uniforms.canvas_width);
    let height = i32(uniforms.canvas_height);
    if (x < 0 || y < 0 || x >= width || y >= height) {
        return;
    }

    let index = u32(y * width + x);
    let pixel_count = u32(width * height);
    let opaque_depth = atomicLoad(&depth_buffer[index]);
    let is_translucent = alpha > 0.0 && alpha < 1.0;

    if (stage == 0u) {
        // Skipping losing fragments saves a contended read-modify-write.
        if (alpha >= 1.0 && depth_key > opaque_depth) {
            atomicMax(&depth_buffer[index], depth_key);
        }
    } else if (stage == 1u) {
        if (alpha >= 1.0 && opaque_depth == depth_key) {
            atomicMin(&owner_buffer[index], global_index);
        }
    } else if (stage == 2u) {
        // Transparent fragments behind or exactly coplanar with an opaque
        // fragment are hidden. The greatest remaining depth is nearest.
        if (is_translucent && depth_key > opaque_depth) {
            atomicMax(&transparency_buffer[index], depth_key);
        }
    } else if (stage == 3u) {
        if (is_translucent
            && depth_key > opaque_depth
            && atomicLoad(&transparency_buffer[index]) == depth_key)
        {
            // Equal-depth transparent fragments use the lowest global index,
            // exactly matching the CPU renderer's first-input-wins rule.
            atomicMin(&transparency_buffer[pixel_count + index], global_index);
        }
    }
}

fn visit_footprint(surfel: TransformedSurfel, local_index: u32, stage: u32) {
    let screen = surfel.screen_depth_scale;
    if (screen.w == 0.0) {
        return;
    }

    let depth_key = ordered_float_bits(screen.z);
    let global_index = batch.base_index + local_index;
    let alpha = clamp(surfel.color.a, 0.0, 1.0);
    if (stage <= 1u && alpha < 1.0) {
        return;
    }
    if (stage >= 2u && !(alpha > 0.0 && alpha < 1.0)) {
        return;
    }

    // Match the CPU reference's crisp one-pixel representation below 0.75 px.
    if (surfel.world_position_radius.w * abs(screen.w) < 0.75) {
        write_coverage(i32(screen.x - 0.5), i32(screen.y - 0.5), depth_key, global_index, alpha, stage);
        return;
    }

    let axis_u = surfel.axis_u.xy;
    let axis_v = surfel.axis_v.xy;
    let determinant = axis_u.x * axis_v.y - axis_u.y * axis_v.x;
    let axis_u_length_sq = dot(axis_u, axis_u);
    let axis_v_length_sq = dot(axis_v, axis_v);
    let major_length_sq = max(axis_u_length_sq, axis_v_length_sq);
    let major_length = sqrt(major_length_sq);
    let minor_radius = abs(determinant) / max(major_length, 1.0e-8);
    let use_line_support = abs(determinant) <= 1.0e-5 || minor_radius < 0.5;
    let line_axis = select(axis_v, axis_u, axis_u_length_sq >= axis_v_length_sq);
    let line_length_sq = max(major_length_sq, 1.0e-8);

    var extent_x = min(max(abs(axis_u.x) + abs(axis_v.x), 0.5), uniforms.canvas_width);
    var extent_y = min(max(abs(axis_u.y) + abs(axis_v.y), 0.5), uniforms.canvas_height);
    if (!use_line_support) {
        // The ellipse's own bounding box, padded against rounding. It holds
        // the same covered pixels as the parallelogram bound above.
        extent_x = min(extent_x, sqrt(axis_u.x * axis_u.x + axis_v.x * axis_v.x) + 0.02);
        extent_y = min(extent_y, sqrt(axis_u.y * axis_u.y + axis_v.y * axis_v.y) + 0.02);
    }
    let center_x = screen.x;
    let center_y = screen.y;
    let min_x = max(i32(floor(center_x - extent_x)), 0);
    let max_x = min(i32(ceil(center_x + extent_x)), i32(uniforms.canvas_width) - 1);
    let min_y = max(i32(floor(center_y - extent_y)), 0);
    let max_y = min(i32(ceil(center_y + extent_y)), i32(uniforms.canvas_height) - 1);

    for (var y = min_y; y <= max_y; y = y + 1) {
        var first_x = min_x;
        var last_x = max_x;
        if (!use_line_support) {
            // Solve the ellipse for this row and visit only that span. The span
            // is padded, and every pixel still takes the exact test below.
            let row = f32(y) + 0.5 - center_y;
            let a = axis_u.y * axis_u.y + axis_v.y * axis_v.y;
            let b = (axis_u.x * axis_u.y + axis_v.x * axis_v.y) * row;
            let reach = abs(determinant) * sqrt(max(a - row * row, 0.0));
            if (a > 0.25) {
                first_x = max(first_x, i32(ceil(center_x + (b - reach) / a - 0.6)));
                last_x = min(last_x, i32(floor(center_x + (b + reach) / a - 0.4)));
            }
        }
        for (var x = first_x; x <= last_x; x = x + 1) {
            let delta = vec2<f32>(f32(x) + 0.5 - center_x, f32(y) + 0.5 - center_y);
            var inside = false;
            if (!use_line_support && abs(determinant) > 1.0e-8) {
                let u = (delta.x * axis_v.y - delta.y * axis_v.x) / determinant;
                let v = (axis_u.x * delta.y - axis_u.y * delta.x) / determinant;
                inside = u * u + v * v <= 1.0;
            } else {
                let t = dot(delta, line_axis) / line_length_sq;
                let clamped_t = clamp(t, -1.0, 1.0);
                let nearest = clamped_t * line_axis;
                let error = delta - nearest;
                inside = abs(t) <= 1.0 && dot(error, error) <= 0.25;
            }

            if (inside) {
                write_coverage(x, y, depth_key, global_index, alpha, stage);
            }
        }
    }
}

@compute @workgroup_size(64, 1, 1)
fn depth_main(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= arrayLength(&surfels)) {
        return;
    }
    visit_footprint(surfels[id.x], id.x, 0u);
}

@compute @workgroup_size(64, 1, 1)
fn owner_main(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= arrayLength(&surfels)) {
        return;
    }
    visit_footprint(surfels[id.x], id.x, 1u);
}

@compute @workgroup_size(64, 1, 1)
fn transparent_depth_main(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= arrayLength(&surfels)) {
        return;
    }
    visit_footprint(surfels[id.x], id.x, 2u);
}

@compute @workgroup_size(64, 1, 1)
fn transparent_owner_main(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= arrayLength(&surfels)) {
        return;
    }
    visit_footprint(surfels[id.x], id.x, 3u);
}
