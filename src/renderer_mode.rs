#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RendererMode {
    LegacyGpu,
    LegacyCpu,
    OrientedSurfelCpu,
    AdaptiveSurfelCpu,
    OrientedSurfelGpu,
}

impl RendererMode {
    pub fn parse(value: &str) -> Result<Self, String> {
        match value {
            "legacy-gpu" => Ok(Self::LegacyGpu),
            "legacy-cpu" => Ok(Self::LegacyCpu),
            "surfel-cpu" => Ok(Self::OrientedSurfelCpu),
            "surfel-adaptive-cpu" => Ok(Self::AdaptiveSurfelCpu),
            "surfel-gpu" => Ok(Self::OrientedSurfelGpu),
            _ => Err(format!(
                "Unknown renderer '{value}'. Expected legacy-gpu, legacy-cpu, surfel-cpu, surfel-adaptive-cpu, or surfel-gpu."
            )),
        }
    }

    pub fn uses_gpu(self) -> bool {
        matches!(self, Self::LegacyGpu | Self::OrientedSurfelGpu)
    }

    pub fn cpu_fallback(self) -> Self {
        match self {
            Self::LegacyGpu => Self::LegacyCpu,
            Self::OrientedSurfelGpu => Self::OrientedSurfelCpu,
            cpu_mode => cpu_mode,
        }
    }

    pub fn uses_oriented_surfels(self) -> bool {
        matches!(
            self,
            Self::OrientedSurfelCpu | Self::AdaptiveSurfelCpu | Self::OrientedSurfelGpu
        )
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::LegacyGpu => "Legacy WGPU Pixel/WESL",
            Self::LegacyCpu => "Legacy CPU Pixel",
            Self::OrientedSurfelCpu => "CPU oriented surfels",
            Self::AdaptiveSurfelCpu => "Experimental adaptive CPU surfels",
            Self::OrientedSurfelGpu => "Native WGPU oriented surfels",
        }
    }
}

/// Resolves the explicit selector and compatibility aliases. The renderer=
/// selector takes precedence over historical scene aliases, while
/// mixing it with the old gpu/cpu backend switches is rejected as ambiguous.
pub fn parse_renderer_mode(args: &[String]) -> Result<RendererMode, String> {
    let mut explicit = None;
    let mut legacy_backend = None;
    let mut scene_alias = None;
    let mut has_field_demo = false;
    let mut has_legacy_teapot_alias = false;
    let mut has_cpu_surfel_demo_alias = false;
    let mut has_native_surfel_demo_alias = false;

    for arg in args {
        if let Some(value) = arg.strip_prefix("renderer=") {
            if explicit.is_some() {
                return Err("Specify renderer= only once.".to_string());
            }
            explicit = Some(RendererMode::parse(value)?);
            continue;
        }

        match arg.as_str() {
            "gpu" => {
                if legacy_backend == Some(RendererMode::LegacyCpu) {
                    return Err("Do not combine 'gpu' and 'cpu'.".to_string());
                }
                legacy_backend = Some(RendererMode::LegacyGpu);
            }
            "cpu" => {
                if legacy_backend == Some(RendererMode::LegacyGpu) {
                    return Err("Do not combine 'gpu' and 'cpu'.".to_string());
                }
                legacy_backend = Some(RendererMode::LegacyCpu);
            }
            "teapot" => {
                // Keep the historical teapot command on the legacy Pixel renderer.
                // Users can select native surfels explicitly with renderer=surfel-gpu.
                has_legacy_teapot_alias = true;
            }
            "gpu-surfel-demo" => {
                scene_alias = Some(RendererMode::OrientedSurfelGpu);
                has_field_demo = true;
                has_native_surfel_demo_alias = true;
            }
            "teapot-surfel" => {
                scene_alias = Some(RendererMode::OrientedSurfelCpu);
            }
            "surfel-demo" => {
                has_field_demo = true;
                has_cpu_surfel_demo_alias = true;
            }
            _ => {}
        }
    }

    if has_cpu_surfel_demo_alias && has_native_surfel_demo_alias {
        return Err("Choose either 'surfel-demo' or 'gpu-surfel-demo', not both.".to_string());
    }

    if has_field_demo && scene_alias.is_none() {
        scene_alias = Some(if legacy_backend == Some(RendererMode::LegacyGpu) {
            RendererMode::LegacyGpu
        } else {
            // Historically "cpu surfel-demo" selected the direct CPU
            // oriented-surfel reference, not the legacy CPU Pixel renderer.
            RendererMode::OrientedSurfelCpu
        });
    }

    if explicit.is_some() && legacy_backend.is_some() {
        return Err(
            "Use either renderer=... or the legacy 'gpu'/'cpu' switch, not both.".to_string(),
        );
    }
    if explicit.is_none()
        && scene_alias == Some(RendererMode::OrientedSurfelGpu)
        && legacy_backend == Some(RendererMode::LegacyCpu)
    {
        return Err("'gpu-surfel-demo' requires WGPU; do not combine it with 'cpu'.".to_string());
    }
    if explicit.is_none()
        && scene_alias == Some(RendererMode::OrientedSurfelCpu)
        && legacy_backend == Some(RendererMode::LegacyGpu)
    {
        return Err("'teapot-surfel' uses the CPU reference; use renderer=surfel-gpu to select native WGPU.".to_string());
    }

    Ok(explicit
        .or(scene_alias)
        .or(legacy_backend)
        .unwrap_or(if has_field_demo {
            RendererMode::OrientedSurfelCpu
        } else if has_legacy_teapot_alias {
            RendererMode::LegacyGpu
        } else {
            RendererMode::OrientedSurfelGpu
        }))
}

#[cfg(test)]
mod tests {
    use super::{RendererMode, parse_renderer_mode};

    fn args(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_string()).collect()
    }

    #[test]
    fn all_renderer_modes_have_stable_explicit_names() {
        assert_eq!(
            RendererMode::parse("legacy-gpu").unwrap(),
            RendererMode::LegacyGpu
        );
        assert_eq!(
            RendererMode::parse("legacy-cpu").unwrap(),
            RendererMode::LegacyCpu
        );
        assert_eq!(
            RendererMode::parse("surfel-cpu").unwrap(),
            RendererMode::OrientedSurfelCpu
        );
        assert_eq!(
            RendererMode::parse("surfel-adaptive-cpu").unwrap(),
            RendererMode::AdaptiveSurfelCpu
        );
        assert_eq!(
            RendererMode::parse("surfel-gpu").unwrap(),
            RendererMode::OrientedSurfelGpu
        );
    }

    #[test]
    fn application_launch_defaults_to_native_wgpu_surfels() {
        assert_eq!(
            parse_renderer_mode(&args(&[])).unwrap(),
            RendererMode::OrientedSurfelGpu
        );
        assert_eq!(
            parse_renderer_mode(&args(&["gpu"])).unwrap(),
            RendererMode::LegacyGpu
        );
        assert_eq!(
            parse_renderer_mode(&args(&["cpu"])).unwrap(),
            RendererMode::LegacyCpu
        );
    }

    #[test]
    fn historical_surfel_aliases_keep_their_previous_renderer_choice() {
        assert_eq!(
            parse_renderer_mode(&args(&["surfel-demo"])).unwrap(),
            RendererMode::OrientedSurfelCpu
        );
        assert_eq!(
            parse_renderer_mode(&args(&["gpu-surfel-demo"])).unwrap(),
            RendererMode::OrientedSurfelGpu
        );
        assert_eq!(
            parse_renderer_mode(&args(&["teapot"])).unwrap(),
            RendererMode::LegacyGpu
        );
        assert_eq!(
            parse_renderer_mode(&args(&["renderer=surfel-gpu", "teapot"])).unwrap(),
            RendererMode::OrientedSurfelGpu
        );
        assert_eq!(
            parse_renderer_mode(&args(&["teapot-surfel"])).unwrap(),
            RendererMode::OrientedSurfelCpu
        );
        assert_eq!(
            parse_renderer_mode(&args(&["gpu", "surfel-demo"])).unwrap(),
            RendererMode::LegacyGpu
        );
        assert_eq!(
            parse_renderer_mode(&args(&["surfel-demo", "cpu"])).unwrap(),
            RendererMode::OrientedSurfelCpu
        );
        assert_eq!(
            parse_renderer_mode(&args(&["surfel-demo", "gpu"])).unwrap(),
            RendererMode::LegacyGpu
        );
        assert_eq!(
            parse_renderer_mode(&args(&["cpu", "surfel-demo"])).unwrap(),
            RendererMode::OrientedSurfelCpu
        );
        assert_eq!(
            parse_renderer_mode(&args(&["gpu", "gpu-surfel-demo"])).unwrap(),
            RendererMode::OrientedSurfelGpu
        );
        assert!(parse_renderer_mode(&args(&["cpu", "gpu-surfel-demo"])).is_err());
        assert!(parse_renderer_mode(&args(&["surfel-demo", "gpu-surfel-demo"])).is_err());
        assert!(parse_renderer_mode(&args(&["gpu-surfel-demo", "surfel-demo"])).is_err());
        assert!(parse_renderer_mode(&args(&["gpu", "teapot-surfel"])).is_err());
    }

    #[test]
    fn explicit_renderer_selection_is_independent_of_scene_aliases() {
        assert_eq!(
            parse_renderer_mode(&args(&["renderer=surfel-gpu", "surfel-demo"])).unwrap(),
            RendererMode::OrientedSurfelGpu
        );
        assert_eq!(
            parse_renderer_mode(&args(&["renderer=legacy-cpu", "gpu-surfel-demo"])).unwrap(),
            RendererMode::LegacyCpu
        );
    }

    #[test]
    fn gpu_modes_have_deterministic_matching_cpu_fallbacks() {
        assert_eq!(
            RendererMode::LegacyGpu.cpu_fallback(),
            RendererMode::LegacyCpu
        );
        assert_eq!(
            RendererMode::OrientedSurfelGpu.cpu_fallback(),
            RendererMode::OrientedSurfelCpu
        );
        assert_eq!(
            RendererMode::LegacyCpu.cpu_fallback(),
            RendererMode::LegacyCpu
        );
        assert_eq!(
            RendererMode::OrientedSurfelCpu.cpu_fallback(),
            RendererMode::OrientedSurfelCpu
        );
        assert_eq!(
            RendererMode::AdaptiveSurfelCpu.cpu_fallback(),
            RendererMode::AdaptiveSurfelCpu
        );
        assert!(!RendererMode::AdaptiveSurfelCpu.uses_gpu());
        assert!(RendererMode::AdaptiveSurfelCpu.uses_oriented_surfels());
    }

    #[test]
    fn adaptive_cpu_mode_is_an_explicit_cpu_only_selection() {
        assert_eq!(
            parse_renderer_mode(&args(&["renderer=surfel-adaptive-cpu"])).unwrap(),
            RendererMode::AdaptiveSurfelCpu
        );
        assert!(!RendererMode::AdaptiveSurfelCpu.uses_gpu());
        assert!(RendererMode::AdaptiveSurfelCpu.uses_oriented_surfels());
    }

    #[test]
    fn ambiguous_or_unknown_selection_is_rejected() {
        assert!(parse_renderer_mode(&args(&["gpu", "cpu"])).is_err());
        assert!(parse_renderer_mode(&args(&["renderer=surfel-cpu", "gpu"])).is_err());
        assert!(
            parse_renderer_mode(&args(&["renderer=surfel-cpu", "renderer=legacy-gpu"])).is_err()
        );
        assert!(parse_renderer_mode(&args(&["renderer=not-a-renderer"])).is_err());
    }
}
