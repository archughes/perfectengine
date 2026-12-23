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

struct GpuSurfel {
    position_radius: vec4<f32>,
    normal: vec4<f32>,
    tangent: vec4<f32>,
    bitangent: vec4<f32>,
    color: vec4<f32>,
    material_id: vec4<u32>,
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

@group(0) @binding(0) var<uniform> uniforms: Uniforms;
@group(0) @binding(1) var<storage, read> source_surfels: array<GpuSurfel>;
@group(0) @binding(2) var<storage, read_write> transformed_surfels: array<TransformedSurfel>;

fn rotate(v: vec3<f32>, angle: vec3<f32>) -> vec3<f32> {
    let cos_x = cos(angle.x);
    let sin_x = sin(angle.x);
    let cos_y = cos(angle.y);
    let sin_y = sin(angle.y);
    let cos_z = cos(angle.z);
    let sin_z = sin(angle.z);

    let tmp_y = cos_x * v.y - sin_x * v.z;
    let tmp_z = sin_x * v.y + cos_x * v.z;
    let rotated_x = vec3<f32>(v.x, tmp_y, tmp_z);

    let tmp_x = cos_y * rotated_x.x + sin_y * rotated_x.z;
    let final_z = -sin_y * rotated_x.x + cos_y * rotated_x.z;
    let rotated_y = vec3<f32>(tmp_x, rotated_x.y, final_z);

    let final_x = cos_z * rotated_y.x - sin_z * rotated_y.y;
    let final_y = sin_z * rotated_y.x + cos_z * rotated_y.y;
    return vec3<f32>(final_x, final_y, rotated_y.z);
}

fn project(v: vec3<f32>, scale_factor: f32) -> vec2<i32> {
    return vec2<i32>(
        i32(v.x * scale_factor + uniforms.canvas_width / 2.0),
        i32(-v.y * scale_factor + uniforms.canvas_height / 2.0)
    );
}

@compute @workgroup_size(64, 1, 1)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let index = id.x;
    if (index >= arrayLength(&source_surfels)) {
        return;
    }

    let surfel = source_surfels[index];
    let object_angles = vec3<f32>(uniforms.angle_x, uniforms.angle_y, uniforms.angle_z);
    let camera_angles = vec3<f32>(-uniforms.c_angle_x, -uniforms.c_angle_y, -uniforms.c_angle_z);

    let world_position = rotate(surfel.position_radius.xyz, object_angles)
        + vec3<f32>(uniforms.ref_x, uniforms.ref_y, uniforms.ref_z);
    let world_normal = rotate(surfel.normal.xyz, object_angles);

    let camera_position = rotate(
        vec3<f32>(world_position.x, world_position.y, world_position.z - uniforms.camera_z),
        camera_angles
    ) + vec3<f32>(uniforms.camera_x, uniforms.camera_y, uniforms.camera_z);

    let denominator = uniforms.camera_z - uniforms.ref_z;
    var scale_factor = 0.0;
    if (denominator != 0.0) {
        scale_factor = uniforms.scale / denominator;
    }
    var screen = vec4<f32>(0.0);

    if (uniforms.camera_z - camera_position.z >= uniforms.z_offset
        && denominator != 0.0
        && scale_factor != 0.0)
    {
        let projected = project(camera_position, scale_factor);
        screen = vec4<f32>(
            f32(projected.x) + 0.5,
            f32(projected.y) + 0.5,
            camera_position.z,
            scale_factor
        );
    }

    let tangent_camera = rotate(rotate(surfel.tangent.xyz, object_angles), camera_angles);
    let bitangent_camera = rotate(rotate(surfel.bitangent.xyz, object_angles), camera_angles);
    let axis_u = vec4<f32>(
        tangent_camera.x * scale_factor,
        -tangent_camera.y * scale_factor,
        0.0,
        0.0
    );
    let axis_v = vec4<f32>(
        bitangent_camera.x * scale_factor,
        -bitangent_camera.y * scale_factor,
        0.0,
        0.0
    );

    transformed_surfels[index] = TransformedSurfel(
        screen,
        vec4<f32>(world_position, surfel.position_radius.w),
        vec4<f32>(world_normal, 0.0),
        axis_u,
        axis_v,
        surfel.color,
        surfel.material_id
    );
}
