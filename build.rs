use wesl::Compiler;

fn main() {
    let compiler = Compiler::default();

    for (shader_path, artifact) in [
        ("src/graphics/raytracing_shader.wesl", "raytracing_shader"),
        ("src/graphics/lighting_shader.wesl", "lighting_shader"),
        ("src/graphics/projection_shader.wesl", "projection_shader"),
        (
            "src/graphics/projection_resolve_shader.wesl",
            "projection_resolve_shader",
        ),
        ("src/graphics/field_query_shader.wesl", "field_query_shader"),
        (
            "src/graphics/surfel_clear_shader.wesl",
            "surfel_clear_shader",
        ),
        (
            "src/graphics/surfel_transform_shader.wesl",
            "surfel_transform_shader",
        ),
        (
            "src/graphics/surfel_raster_shader.wesl",
            "surfel_raster_shader",
        ),
        (
            "src/graphics/surfel_resolve_shader.wesl",
            "surfel_resolve_shader",
        ),
        (
            "src/graphics/surfel_transparency_resolve_shader.wesl",
            "surfel_transparency_resolve_shader",
        ),
    ] {
        let compile_result = compiler
            .compile(shader_path)
            .unwrap_or_else(|error| panic!("WESL compilation failed for {shader_path}: {error}"));

        compile_result.emit_rerun_if_changed();
        compile_result.write_artifact(artifact);
    }
}
