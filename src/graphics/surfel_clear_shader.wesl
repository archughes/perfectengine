struct ClearParams {
    width: u32,
    height: u32,
    padding: vec2<u32>,
};

@group(0) @binding(0) var<storage, read_write> depth_buffer: array<atomic<u32>>;
@group(0) @binding(1) var<storage, read_write> owner_buffer: array<atomic<u32>>;
@group(0) @binding(2) var<storage, read_write> output_image: array<u32>;
@group(0) @binding(3) var<uniform> params: ClearParams;
@group(0) @binding(4) var<storage, read_write> transparency_buffer: array<atomic<u32>>;

@compute @workgroup_size(8, 8, 1)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= params.width || id.y >= params.height) {
        return;
    }

    let index = id.y * params.width + id.x;
    atomicStore(&depth_buffer[index], 0u);
    atomicStore(&owner_buffer[index], 0xffffffffu);
    output_image[index] = 0u;
    if (params.padding.x != 0u) {
        let pixel_count = params.width * params.height;
        atomicStore(&transparency_buffer[index], 0u);
        atomicStore(&transparency_buffer[pixel_count + index], 0xffffffffu);
    }
}
