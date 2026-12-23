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

    // Surfel world shaders share modules through WESL imports. The splatter is
    // built twice: with 64-bit atomics and as a two-pass 32-bit fallback.
    for (name, artifact, atomic64) in [
        ("traverse", "world_traverse", false),
        ("splat", "world_splat_64", true),
        ("splat", "world_splat_32", false),
        ("hzb", "world_hzb", false),
        ("resolve", "world_resolve", false),
        ("sky", "world_sky", false),
        ("shade", "world_shade", false),
        ("post", "world_post", false),
    ] {
        let path = format!("src/world/shaders/{name}.wesl");
        let mut compiler = Compiler::default();
        compiler.options.features.flags.insert("atomic64".to_owned(), atomic64.into());
        let compile_result = compiler
            .compile(&path)
            .unwrap_or_else(|error| panic!("WESL compilation failed for {path}: {error}"));
        compile_result.emit_rerun_if_changed();
        compile_result.write_artifact(artifact);
    }
}
