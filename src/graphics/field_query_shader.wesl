struct FieldInstruction {
    opcode: u32,
    material_id: u32,
    reserved: vec2<u32>,
    params0: vec4<f32>,
    params1: vec4<f32>,
    params2: vec4<f32>,
};

struct Query {
    position: vec4<f32>,
};

struct FieldResult {
    value: f32,
    material_id: u32,
    lipschitz_bound: f32,
    distance_quality: u32,
};

struct Parameters {
    instruction_count: u32,
    query_count: u32,
    reserved: vec2<u32>,
};

@group(0) @binding(0) var<storage, read> instructions: array<FieldInstruction>;
@group(0) @binding(1) var<storage, read> queries: array<Query>;
@group(0) @binding(2) var<storage, read_write> results: array<FieldResult>;
@group(0) @binding(3) var<uniform> parameters: Parameters;

const MAX_VALUE_STACK: u32 = 16u;
const MAX_TRANSFORM_STACK: u32 = 8u;

fn inverse_rotate_euler(value: vec3<f32>, angles: vec3<f32>) -> vec3<f32> {
    let sin_z = sin(-angles.z);
    let cos_z = cos(-angles.z);
    let after_z = vec3<f32>(
        cos_z * value.x - sin_z * value.y,
        sin_z * value.x + cos_z * value.y,
        value.z
    );

    let sin_y = sin(-angles.y);
    let cos_y = cos(-angles.y);
    let after_y = vec3<f32>(
        cos_y * after_z.x + sin_y * after_z.z,
        after_z.y,
        -sin_y * after_z.x + cos_y * after_z.z
    );

    let sin_x = sin(-angles.x);
    let cos_x = cos(-angles.x);
    return vec3<f32>(
        after_y.x,
        cos_x * after_y.y - sin_x * after_y.z,
        sin_x * after_y.y + cos_x * after_y.z
    );
}

@compute @workgroup_size(64, 1, 1)
fn main(@builtin(global_invocation_id) global_id: vec3<u32>) {
    let query_index = global_id.x;
    if (query_index >= parameters.query_count) {
        return;
    }

    var local_position = queries[query_index].position.xyz;
    var value_stack: array<FieldResult, MAX_VALUE_STACK>;
    var transform_position_stack: array<vec3<f32>, MAX_TRANSFORM_STACK>;
    var transform_scale_stack: array<f32, MAX_TRANSFORM_STACK>;
    var value_stack_size = 0u;
    var transform_stack_size = 0u;

    for (var pc = 0u; pc < parameters.instruction_count; pc += 1u) {
        let instruction = instructions[pc];
        let p0 = instruction.params0;
        let p1 = instruction.params1;

        switch (instruction.opcode) {
            case 1u: {
                let center = p0.xyz;
                value_stack[value_stack_size] = FieldResult(
                    distance(local_position, center) - p0.w,
                    instruction.material_id,
                    1.0,
                    0u
                );
                value_stack_size += 1u;
            }
            case 2u: {
                let half_extents = vec3<f32>(p0.w, p1.x, p1.y);
                let q = abs(local_position - p0.xyz) - half_extents;
                let outside = length(max(q, vec3<f32>(0.0)));
                let inside = min(max(q.x, max(q.y, q.z)), 0.0);
                value_stack[value_stack_size] = FieldResult(
                    outside + inside - p1.z,
                    instruction.material_id,
                    1.0,
                    0u
                );
                value_stack_size += 1u;
            }
            case 3u: {
                let point_a = p0.xyz;
                let point_b = vec3<f32>(p0.w, p1.x, p1.y);
                let radius = p1.z;
                let pa = local_position - point_a;
                let ba = point_b - point_a;
                let denominator = dot(ba, ba);
                var h = 0.0;
                if (denominator > 1.1920929e-7) {
                    h = clamp(dot(pa, ba) / denominator, 0.0, 1.0);
                }
                value_stack[value_stack_size] = FieldResult(
                    length(pa - ba * h) - radius,
                    instruction.material_id,
                    1.0,
                    0u
                );
                value_stack_size += 1u;
            }
            case 4u: {
                let b = value_stack[value_stack_size - 1u];
                let a = value_stack[value_stack_size - 2u];
                var chosen = a;
                if (b.value < a.value) {
                    chosen = b;
                }
                chosen.lipschitz_bound = max(a.lipschitz_bound, b.lipschitz_bound);
                chosen.distance_quality = 1u;
                value_stack[value_stack_size - 2u] = chosen;
                value_stack_size -= 1u;
            }
            case 5u: {
                let b = value_stack[value_stack_size - 1u];
                let a = value_stack[value_stack_size - 2u];
                var chosen = a;
                if (b.value > a.value) {
                    chosen = b;
                }
                chosen.lipschitz_bound = max(a.lipschitz_bound, b.lipschitz_bound);
                chosen.distance_quality = 1u;
                value_stack[value_stack_size - 2u] = chosen;
                value_stack_size -= 1u;
            }
            case 6u: {
                let b = value_stack[value_stack_size - 1u];
                let a = value_stack[value_stack_size - 2u];
                let cut_value = -b.value;
                var result = a;
                if (cut_value > a.value) {
                    result.value = cut_value;
                    result.material_id = instruction.material_id;
                }
                result.lipschitz_bound = max(a.lipschitz_bound, b.lipschitz_bound);
                result.distance_quality = 1u;
                value_stack[value_stack_size - 2u] = result;
                value_stack_size -= 1u;
            }
            case 7u: {
                transform_position_stack[transform_stack_size] = local_position;
                transform_scale_stack[transform_stack_size] = p0.w;
                transform_stack_size += 1u;
                local_position = inverse_rotate_euler(
                    local_position - p0.xyz,
                    p1.xyz
                ) / p0.w;
            }
            case 8u: {
                transform_stack_size -= 1u;
                let scale = transform_scale_stack[transform_stack_size];
                let top = value_stack_size - 1u;
                var transformed = value_stack[top];
                transformed.value *= scale;
                value_stack[top] = transformed;
                local_position = transform_position_stack[transform_stack_size];
            }
            default: {
            }
        }
    }

    results[query_index] = value_stack[0];
}
