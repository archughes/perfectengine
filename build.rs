fn main() {
    let wesl = wesl::Wesl::new("src/graphics");

    for (module, artifact) in [
        ("package::raytracing_shader", "raytracing_shader"),
        ("package::lighting_shader", "lighting_shader"),
        ("package::projection_shader", "projection_shader"),
        ("package::projection_resolve_shader", "projection_resolve_shader"),
    ] {
        let module = module.parse().expect("valid WESL module path");
        wesl.build_artifact(&module, artifact);
    }
}
