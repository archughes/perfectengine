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

struct Material {
    base_color_opacity: vec4<f32>,
    surface: vec4<f32>,
};

struct BatchParams {
    base_index: u32,
    padding0: u32,
    padding1: u32,
    padding2: u32,
};

@group(0) @binding(0) var<uniform> uniforms: Uniforms;
@group(0) @binding(1) var<storage, read> surfels: array<TransformedSurfel>;
@group(0) @binding(2) var<storage, read_write> transparency_buffer: array<atomic<u32>>;
@group(0) @binding(3) var<storage, read_write> output_image: array<u32>;
@group(0) @binding(4) var<uniform> batch: BatchParams;
@group(0) @binding(5) var<storage, read> materials: array<Material>;

fn material_color_opacity(surfel: TransformedSurfel) -> vec4<f32> {
    if (surfel.material_id.x != 0xffffffffu) {
        return materials[surfel.material_id.x].base_color_opacity;
    }
    return surfel.color;
}

fn smith_ggx_g1(n_dot_direction: f32, alpha: f32) -> f32 {
    let cosine = clamp(n_dot_direction, 0.0, 1.0);
    let alpha_squared = alpha * alpha;
    let root = sqrt(max(
        alpha_squared + (1.0 - alpha_squared) * cosine * cosine,
        0.0
    ));
    return (2.0 * cosine) / max(cosine + root, 1.0e-6);
}

fn shade_ggx(
    position: vec3<f32>,
    normal_input: vec3<f32>,
    view_position: vec3<f32>,
    light_position: vec3<f32>,
    light_intensity: f32,
    base_color: vec3<f32>,
    surface: vec4<f32>
) -> vec3<f32> {
    let clamped_base_color = clamp(base_color, vec3<f32>(0.0), vec3<f32>(1.0));
    let to_light = light_position - position;
    let distance = length(to_light);
    let to_view = view_position - position;
    let view_distance = length(to_view);
    if (distance <= 1.0e-6 || view_distance <= 1.0e-6) {
        return vec3<f32>(0.0);
    }

    let normal = normalize(normal_input);
    let light_direction = to_light / distance;
    let view_direction = to_view / view_distance;
    let n_dot_l = clamp(dot(normal, light_direction), 0.0, 1.0);
    let n_dot_v = clamp(dot(normal, view_direction), 0.0, 1.0);
    if (n_dot_l <= 0.0 || n_dot_v <= 0.0) {
        return vec3<f32>(0.0);
    }

    let half_sum = view_direction + light_direction;
    let half_length = length(half_sum);
    if (half_length <= 1.0e-6) {
        return vec3<f32>(0.0);
    }
    let half_vector = half_sum / half_length;
    let n_dot_h = clamp(dot(normal, half_vector), 0.0, 1.0);
    let v_dot_h = clamp(dot(view_direction, half_vector), 0.0, 1.0);

    let perceptual_roughness = max(surface.x, 0.045);
    let alpha = perceptual_roughness * perceptual_roughness;
    let alpha_squared = alpha * alpha;
    let distribution_denominator = n_dot_h * n_dot_h * (alpha_squared - 1.0) + 1.0;
    let distribution = alpha_squared
        / max(3.141592653589793 * distribution_denominator * distribution_denominator, 1.0e-8);

    let geometry_view = smith_ggx_g1(n_dot_v, alpha);
    let geometry_light = smith_ggx_g1(n_dot_l, alpha);
    let geometry = geometry_view * geometry_light;

    let metallic = clamp(surface.y, 0.0, 1.0);
    let specular_control = clamp(surface.z, 0.0, 1.0);
    let dielectric_f0 = 0.04 * specular_control;
    let f0 = vec3<f32>(dielectric_f0) * (1.0 - metallic) + clamped_base_color * metallic;
    let one_minus_v_dot_h = 1.0 - v_dot_h;
    let fresnel_weight = one_minus_v_dot_h * one_minus_v_dot_h
        * one_minus_v_dot_h * one_minus_v_dot_h * one_minus_v_dot_h;
    let fresnel = f0 + (vec3<f32>(1.0) - f0) * fresnel_weight;

    let diffuse = clamped_base_color * (1.0 - metallic) * (vec3<f32>(1.0) - fresnel)
        / 3.141592653589793;
    let specular_scale = distribution * geometry
        / max(4.0 * n_dot_v * n_dot_l, 1.0e-6);
    let specular = fresnel * specular_scale;
    let attenuation = clamp(max(light_intensity, 0.0) / max(distance, 1.0e-6), 0.0, 1.0);
    return (diffuse + specular) * n_dot_l * attenuation;
}

fn shade_rgb(surfel: TransformedSurfel) -> vec3<u32> {
    let position = surfel.world_position_radius.xyz;
    let normal = surfel.world_normal.xyz;
    let base_color_opacity = material_color_opacity(surfel);
    var surface = vec4<f32>(1.0, 0.0, 0.0, 0.0);
    if (surfel.material_id.x != 0xffffffffu) {
        surface = materials[surfel.material_id.x].surface;
    }

    var rgb: vec3<f32>;
    if (uniforms.lighting_model == 1u) {
        rgb = shade_ggx(
            position,
            normal,
            vec3<f32>(uniforms.camera_x, uniforms.camera_y, uniforms.camera_z),
            vec3<f32>(uniforms.light_x, uniforms.light_y, uniforms.light_z),
            uniforms.intensity,
            base_color_opacity.rgb,
            surface
        );
    } else {
        let to_light = vec3<f32>(uniforms.light_x, uniforms.light_y, uniforms.light_z) - position;
        let distance_sq = dot(to_light, to_light);
        let inverse_distance = inverseSqrt(max(distance_sq, 1.17549435e-38));
        let diffuse = max(dot(normal, to_light) * inverse_distance, 0.0);
        let attenuation = clamp(max(uniforms.intensity, 0.0) * inverse_distance, 0.0, 1.0);
        let brightness = 0.18 + 0.82 * diffuse * attenuation;
        rgb = base_color_opacity.rgb * brightness;
    }
    rgb = clamp(rgb, vec3<f32>(0.0), vec3<f32>(1.0));
    return vec3<u32>(
        u32(rgb.r * 255.0),
        u32(rgb.g * 255.0),
        u32(rgb.b * 255.0)
    );
}

fn blend_owned_pixel(x: i32, y: i32, global_index: u32, surfel: TransformedSurfel) {
    let width = i32(uniforms.canvas_width);
    let height = i32(uniforms.canvas_height);
    if (x < 0 || y < 0 || x >= width || y >= height) {
        return;
    }

    let index = u32(y * width + x);
    let pixel_count = u32(width * height);
    if (atomicLoad(&transparency_buffer[pixel_count + index]) != global_index) {
        return;
    }

    let foreground = shade_rgb(surfel);
    let alpha = clamp(material_color_opacity(surfel).a, 0.0, 1.0);
    let inverse_alpha = 1.0 - alpha;
    let background = output_image[index];

    let background_red = (background >> 24u) & 255u;
    let background_green = (background >> 16u) & 255u;
    let background_blue = (background >> 8u) & 255u;
    let background_alpha = background & 255u;

    let background_alpha_normalized = f32(background_alpha) / 255.0;
    let output_alpha = alpha + background_alpha_normalized * inverse_alpha;
    var red = 0u;
    var green = 0u;
    var blue = 0u;
    if (output_alpha > 0.0) {
        red = u32(
            (f32(foreground.r) * alpha
                + f32(background_red) * background_alpha_normalized * inverse_alpha)
                / output_alpha
        );
        green = u32(
            (f32(foreground.g) * alpha
                + f32(background_green) * background_alpha_normalized * inverse_alpha)
                / output_alpha
        );
        blue = u32(
            (f32(foreground.b) * alpha
                + f32(background_blue) * background_alpha_normalized * inverse_alpha)
                / output_alpha
        );
    }
    let out_alpha = u32(output_alpha * 255.0);

    // Store straight-alpha color: RGB remains unattenuated over a transparent background.
    // SDL RGBA8888 on little-endian hosts stores bytes as A,B,G,R.
    output_image[index] =
        (min(red, 255u) << 24u)
        | (min(green, 255u) << 16u)
        | (min(blue, 255u) << 8u)
        | min(out_alpha, 255u);
}

fn resolve_transparent_footprint(surfel: TransformedSurfel, local_index: u32) {
    let screen = surfel.screen_depth_scale;
    if (screen.w == 0.0) {
        return;
    }

    let global_index = batch.base_index + local_index;
    let alpha = clamp(material_color_opacity(surfel).a, 0.0, 1.0);
    if (alpha <= 0.0 || alpha >= 1.0) {
        return;
    }

    if (surfel.world_position_radius.w * abs(screen.w) < 0.75) {
        blend_owned_pixel(i32(screen.x - 0.5), i32(screen.y - 0.5), global_index, surfel);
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
                blend_owned_pixel(x, y, global_index, surfel);
            }
        }
    }
}

@compute @workgroup_size(64, 1, 1)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= arrayLength(&surfels)) {
        return;
    }
    resolve_transparent_footprint(surfels[id.x], id.x);
}
