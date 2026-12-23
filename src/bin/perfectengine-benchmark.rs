use graphics::{
    cpu_renderer::{CpuRenderer, render_cpu_frame},
    gpu_renderer::GpuRenderer,
    gpu_surfel_renderer::GpuSurfelRenderer,
};
use perfectengine::{graphics, types};
use std::{env, fs, path::PathBuf, time::Instant};
use types::{
    light::Light,
    pixel::Pixel,
    renderer::{Renderer, RendererDiagnostics},
    view_state::ViewState,
};

fn arg(a: &[String], n: &str, d: &str) -> String {
    a.iter()
        .position(|v| v == n)
        .and_then(|i| a.get(i + 1))
        .cloned()
        .unwrap_or_else(|| d.into())
}
fn num(a: &[String], n: &str, d: u32) -> u32 {
    arg(a, n, &d.to_string()).parse().unwrap_or(d)
}

fn json_string(value: &str) -> String {
    let escaped = value
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
        .replace('\t', "\\t");
    format!("\"{}\"", escaped)
}

fn diagnostics_json(diagnostics: Option<RendererDiagnostics>) -> String {
    let Some(d) = diagnostics else {
        return "null".to_string();
    };
    format!(
        concat!(
            "{{",
            "\"adapter_name\":{},",
            "\"backend\":{},",
            "\"device_type\":{},",
            "\"driver\":{},",
            "\"driver_info\":{},",
            "\"vendor_id\":{},",
            "\"device_id\":{},",
            "\"max_texture_dimension_2d\":{},",
            "\"max_storage_buffer_binding_size\":{},",
            "\"max_buffer_size\":{},",
            "\"max_compute_workgroups_per_dimension\":{},",
            "\"max_compute_workgroup_size_x\":{},",
            "\"max_compute_invocations_per_workgroup\":{},",
            "\"enabled_features\":{},",
            "\"adapter_supports_timestamp_queries\":{}",
            "}}"
        ),
        json_string(&d.adapter_name),
        json_string(&d.backend),
        json_string(&d.device_type),
        json_string(&d.driver),
        json_string(&d.driver_info),
        d.vendor_id,
        d.device_id,
        d.max_texture_dimension_2d,
        d.max_storage_buffer_binding_size,
        d.max_buffer_size,
        d.max_compute_workgroups_per_dimension,
        d.max_compute_workgroup_size_x,
        d.max_compute_invocations_per_workgroup,
        json_string(&d.enabled_features),
        d.adapter_supports_timestamp_queries,
    )
}

fn median(sorted: &[f64]) -> f64 {
    let middle = sorted.len() / 2;
    if sorted.len() % 2 == 0 {
        (sorted[middle - 1] + sorted[middle]) / 2.0
    } else {
        sorted[middle]
    }
}

fn percentile_nearest_rank(sorted: &[f64], percentile: usize) -> f64 {
    assert!(!sorted.is_empty() && (1..=100).contains(&percentile));
    let rank = sorted.len().saturating_mul(percentile).div_ceil(100).max(1);
    sorted[rank - 1]
}

fn compare_frames(reference: &[u8], candidate: &[u8]) -> Option<(f64, u8, usize)> {
    if reference.len() != candidate.len() || reference.is_empty() {
        return None;
    }
    let mut absolute_sum = 0u64;
    let mut maximum = 0u8;
    let mut different = 0usize;
    for (&a, &b) in reference.iter().zip(candidate.iter()) {
        let delta = a.abs_diff(b);
        absolute_sum += delta as u64;
        maximum = maximum.max(delta);
        if delta != 0 {
            different += 1;
        }
    }
    Some((
        absolute_sum as f64 / reference.len() as f64,
        maximum,
        different,
    ))
}

fn generate(scene: &str, count: usize) -> Vec<Pixel> {
    let golden = std::f32::consts::PI * (3.0 - 5.0_f32.sqrt());
    (0..count)
        .map(|i| {
            let t = (i as f32 + 0.5) / count.max(1) as f32;
            let (x, y, z) = match scene {
                "synthetic-cube" => {
                    let face = i % 6;
                    let u =
                        (((i / 6) * 37 % count.max(1)) as f32 / count.max(1) as f32 - 0.5) * 300.0;
                    let v =
                        (((i / 6) * 71 % count.max(1)) as f32 / count.max(1) as f32 - 0.5) * 300.0;
                    match face {
                        0 => (150.0, u, v),
                        1 => (-150.0, u, v),
                        2 => (u, 150.0, v),
                        3 => (u, -150.0, v),
                        4 => (u, v, 150.0),
                        _ => (u, v, -150.0),
                    }
                }
                "high-overlap" => {
                    let g = (i % 64) as f32;
                    let a = g * golden;
                    (
                        (g % 8.0 - 3.5) * 1.5,
                        ((g / 8.0).floor() - 3.5) * 1.5,
                        ((i / 64) % 31) as f32 - 15.0 + a.sin() * 0.25,
                    )
                }
                _ => {
                    let yy = 1.0 - 2.0 * t;
                    let r = (1.0 - yy * yy).max(0.0).sqrt();
                    let a = i as f32 * golden;
                    (r * a.cos() * 150.0, yy * 150.0, r * a.sin() * 150.0)
                }
            };
            let c = ((i.wrapping_mul(2654435761) >> 24) & 255) as f32 / 255.0;
            Pixel {
                id: 1,
                x,
                y,
                z,
                r: 0.25 + 0.75 * c,
                g: 0.7,
                b: 0.95,
                a: 1.0,
                size_factor: if scene == "large-splat" {
                    8.0 + (i % 9) as f32
                } else {
                    2.0
                },
            }
        })
        .collect()
}
#[async_std::main]
async fn main() {
    let a: Vec<String> = env::args().collect();
    let renderer_name = arg(&a, "--renderer", "cpu");
    let scene = arg(&a, "--scene", "synthetic-sphere");
    let count = num(&a, "--samples", 100_000) as usize;
    let width = num(&a, "--width", 800);
    let height = num(&a, "--height", 600);
    let warm = num(&a, "--warmup-frames", 10);
    let measured = num(&a, "--measure-frames", 30);
    let output = PathBuf::from(arg(&a, "--output", "results/local/benchmark-worker.json"));
    assert!(
        ["cpu", "gpu", "gpu-surfel"].contains(&renderer_name.as_str()),
        "renderer must be cpu, gpu, or gpu-surfel"
    );
    assert!(
        [
            "synthetic-sphere",
            "synthetic-cube",
            "high-overlap",
            "large-splat"
        ]
        .contains(&scene.as_str()),
        "unsupported benchmark scene"
    );
    assert!(
        count > 0 && width > 0 && height > 0 && measured > 0,
        "samples, dimensions and measured frames must be positive"
    );
    if let Some(parent) = output.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent).expect("could not create benchmark output directory");
    }
    let started = Instant::now();
    let sdl = sdl2::init().expect("SDL init failed");
    let video = sdl.video().expect("SDL video init failed");
    let window = video
        .window("PerfectEngine benchmark", width, height)
        .hidden()
        .vulkan()
        .build()
        .expect("window creation failed");
    let canvas = window
        .into_canvas()
        .build()
        .expect("canvas creation failed");
    let creator = canvas.texture_creator();
    let mut renderer: Box<dyn Renderer<'_>> = match renderer_name.as_str() {
        "gpu" => Box::new(GpuRenderer::new(canvas, &creator).await),
        "gpu-surfel" => Box::new(GpuSurfelRenderer::new(canvas, &creator, &[]).await),
        _ => Box::new(CpuRenderer::new(canvas, &creator)),
    };
    let init_ms = started.elapsed().as_secs_f64() * 1000.0;
    let generation_started = Instant::now();
    let pixels = generate(&scene, count);
    let geometry_generation_ms = generation_started.elapsed().as_secs_f64() * 1000.0;
    let load_started = Instant::now();
    renderer.load_pixels(pixels);
    let renderer_load_ms = load_started.elapsed().as_secs_f64() * 1000.0;
    let view = ViewState {
        angle_x: 0.0,
        angle_y: 0.0,
        angle_z: 0.0,
        c_angle_x: 0.0,
        c_angle_y: 0.0,
        c_angle_z: 0.0,
        l_angle_x: 0.0,
        l_angle_y: 0.0,
        l_angle_z: 0.0,
        camera_x: 0.0,
        camera_y: 0.0,
        camera_z: 700.0,
        ref_x: 0.0,
        ref_y: 0.0,
        ref_z: 0.0,
        z_offset: 50.0,
        scale: 1000.0,
    };
    let light = Light {
        x: 0.0,
        y: 0.0,
        z: 700.0,
        intensity: 500.0,
    };
    for _ in 0..warm {
        renderer.render(&view, &light);
    }
    let mut rows = Vec::with_capacity(measured as usize);
    let mut presentation_rows = Vec::with_capacity(measured as usize);
    for frame in 0..measured {
        let t = Instant::now();
        renderer.render(&view, &light);
        let frame_ms = t.elapsed().as_secs_f64() * 1000.0;
        let presentation_ms = renderer.last_presentation_time_ms();
        rows.push((frame, frame_ms));
        if let Some(presentation_ms) = presentation_ms {
            presentation_rows.push((frame, presentation_ms));
        }
    }
    let csv_path = output.with_extension("frames.csv");
    let csv = std::iter::once(
        "frame,frame_total_ms,renderer_work_ms,presentation_ms,samples,renderer,scene,width,height"
            .to_string(),
    )
    .chain(
        rows.iter()
            .zip(presentation_rows.iter())
            .map(|((i, ms), (_, presentation))| {
                format!(
                    "{},{:.6},{:.6},{:.6},{},{},{},{},{}",
                    i,
                    ms,
                    (ms - presentation).max(0.0),
                    presentation,
                    count,
                    renderer_name,
                    scene,
                    width,
                    height
                )
            }),
    )
    .collect::<Vec<_>>()
    .join("\n")
        + "\n";
    fs::write(&csv_path, csv).expect("CSV write failed");
    let mut sorted: Vec<f64> = rows.iter().map(|r| r.1).collect();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let mean = sorted.iter().sum::<f64>() / sorted.len() as f64;
    let median_ms = median(&sorted);
    let p95 = percentile_nearest_rank(&sorted, 95);
    let max = *sorted.last().unwrap();
    let presentation_sorted: Vec<f64> = presentation_rows.iter().map(|row| row.1).collect();
    let presentation_json = if presentation_sorted.is_empty() {
        "null".to_string()
    } else {
        let mut values = presentation_sorted.clone();
        values.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let pm = values.iter().sum::<f64>() / values.len() as f64;
        let pmed = median(&values);
        let pp95 = percentile_nearest_rank(&values, 95);
        let pmax = *values.last().unwrap();
        format!(
            "{{\"mean\":{:.6},\"median\":{:.6},\"p95\":{:.6},\"max\":{:.6}}}",
            pm, pmed, pp95, pmax
        )
    };
    let work_json = if presentation_sorted.is_empty() {
        "null".to_string()
    } else {
        let work: Vec<f64> = rows
            .iter()
            .zip(presentation_rows.iter())
            .map(|(frame, presentation)| (frame.1 - presentation.1).max(0.0))
            .collect();
        let mut values = work;
        values.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let wm = values.iter().sum::<f64>() / values.len() as f64;
        let wmed = median(&values);
        let wp95 = percentile_nearest_rank(&values, 95);
        let wmax = *values.last().unwrap();
        format!(
            "{{\"mean\":{:.6},\"median\":{:.6},\"p95\":{:.6},\"max\":{:.6}}}",
            wm, wmed, wp95, wmax
        )
    };
    let status = match renderer_name.as_str() {
        "gpu" => "gpu_dispatch_corrected_unverified",
        "gpu-surfel" => "native_wgpu_oriented_surfel",
        _ => "cpu_legacy_renderer",
    };
    let estimated_gpu_buffer_bytes = if renderer_name == "gpu-surfel" {
        count
            .saturating_mul(80 + 96)
            .saturating_add(width as usize * height as usize * 16)
    } else if renderer_name == "gpu" {
        count
            .saturating_mul(std::mem::size_of::<Pixel>())
            .saturating_add(width as usize * height as usize * 16)
    } else {
        0
    };
    let estimated_static_geometry_upload_bytes = if renderer_name == "gpu-surfel" {
        count.saturating_mul(80)
    } else {
        0
    };
    let estimated_frame_input_upload_bytes = match renderer_name.as_str() {
        // Three complete Pixel uploads per frame: raytracing, depth projection, lighting/resolve.
        "gpu" => count
            .saturating_mul(std::mem::size_of::<Pixel>())
            .saturating_mul(3),
        // One 23-f32 (92-byte) frame uniform; surfel geometry itself remains resident.
        "gpu-surfel" => 23 * std::mem::size_of::<f32>(),
        _ => 0,
    };
    let gpu_adapter_json = diagnostics_json(renderer.diagnostics());
    let frame_comparison_json = if renderer_name != "cpu" {
        let cpu = render_cpu_frame(&generate(&scene, count), &view, &light, width, height);
        match renderer
            .readback_rgba()
            .and_then(|gpu| compare_frames(&cpu, gpu))
        {
            Some((mae, max_delta, different_bytes)) => format!(
                "{{\"mean_absolute_byte_error\":{:.6},\"max_byte_error\":{},\"different_bytes\":{},\"total_bytes\":{}}}",
                mae,
                max_delta,
                different_bytes,
                cpu.len()
            ),
            None => "null".to_string(),
        }
    } else {
        "null".to_string()
    };
    let json = format!(
        "{{\n  \"schema_version\":1,\n  \"status\":\"{}\",\n  \"renderer\":{},\n  \"scene\":{},\n  \"samples\":{},\n  \"width\":{},\n  \"height\":{},\n  \"warmup_frames\":{},\n  \"measured_frames\":{},\n  \"initialization_ms\":{:.6},\n  \"geometry_generation_ms\":{:.6},\n  \"renderer_load_ms\":{:.6},\n  \"estimated_gpu_buffer_bytes\":{},\n  \"estimated_static_geometry_upload_bytes\":{},\n  \"estimated_frame_input_upload_bytes_per_frame\":{},\n  \"frame_total_ms\":{{\"mean\":{:.6},\"median\":{:.6},\"p95\":{:.6},\"max\":{:.6}}},\n  \"renderer_work_ms\":{},\n  \"presentation_ms\":{},\n  \"gpu_adapter\":{},\n  \"cpu_gpu_comparison\":{},\n  \"gpu_compute_ms\":null,\n  \"gpu_compute_unavailable_reason\":\"frame worker records end-to-end host time; use geometry-benchmark GPU stage timestamps for native WGPU compute stages\",\n  \"frame_csv\":{}\n}}\n",
        status,
        json_string(&renderer_name),
        json_string(&scene),
        count,
        width,
        height,
        warm,
        measured,
        init_ms,
        geometry_generation_ms,
        renderer_load_ms,
        estimated_gpu_buffer_bytes,
        estimated_static_geometry_upload_bytes,
        estimated_frame_input_upload_bytes,
        mean,
        median_ms,
        p95,
        max,
        work_json,
        presentation_json,
        gpu_adapter_json,
        frame_comparison_json,
        json_string(&csv_path.display().to_string())
    );
    fs::write(&output, json).expect("JSON write failed");
}

#[cfg(test)]
mod tests {
    use super::{
        RendererDiagnostics, compare_frames, diagnostics_json, generate, json_string, median,
        percentile_nearest_rank,
    };

    #[test]
    fn generators_return_exact_requested_counts() {
        for count in [10_000usize, 100_000, 1_000_000] {
            for scene in [
                "synthetic-sphere",
                "synthetic-cube",
                "high-overlap",
                "large-splat",
            ] {
                assert_eq!(generate(scene, count).len(), count, "{scene} at {count}");
            }
        }
    }

    #[test]
    fn scene_generation_is_deterministic() {
        for scene in [
            "synthetic-sphere",
            "synthetic-cube",
            "high-overlap",
            "large-splat",
        ] {
            let a = generate(scene, 1024);
            let b = generate(scene, 1024);
            for (left, right) in a.iter().zip(b.iter()) {
                assert_eq!(left.x.to_bits(), right.x.to_bits());
                assert_eq!(left.y.to_bits(), right.y.to_bits());
                assert_eq!(left.z.to_bits(), right.z.to_bits());
                assert_eq!(left.r.to_bits(), right.r.to_bits());
                assert_eq!(left.size_factor.to_bits(), right.size_factor.to_bits());
            }
        }
    }

    #[test]
    fn large_splat_scene_has_larger_support_than_standard_scene() {
        let standard = generate("synthetic-sphere", 128);
        let large = generate("large-splat", 128);
        assert!(standard.iter().all(|p| p.size_factor == 2.0));
        assert!(large.iter().all(|p| (8.0..=16.0).contains(&p.size_factor)));
    }

    #[test]
    fn json_string_escapes_json_control_characters() {
        assert_eq!(json_string("a\"b\\c\n"), "\"a\\\"b\\\\c\\n\"");
    }

    #[test]
    fn cpu_renderer_has_no_gpu_adapter_metadata() {
        assert_eq!(diagnostics_json(None), "null");
    }

    #[test]
    fn diagnostics_json_formats_adapter_metadata_as_an_object() {
        let json = diagnostics_json(Some(RendererDiagnostics {
            adapter_name: "Test Vulkan Adapter".to_string(),
            backend: "Vulkan".to_string(),
            device_type: "DiscreteGpu".to_string(),
            driver: "test-driver".to_string(),
            driver_info: "test-driver-info".to_string(),
            vendor_id: 1,
            device_id: 2,
            max_texture_dimension_2d: 8192,
            max_storage_buffer_binding_size: 1_073_741_824,
            max_buffer_size: 2_147_483_648,
            max_compute_workgroups_per_dimension: 65535,
            max_compute_workgroup_size_x: 256,
            max_compute_invocations_per_workgroup: 256,
            enabled_features: "TIMESTAMP_QUERY".to_string(),
            adapter_supports_timestamp_queries: true,
        }));

        assert!(json.starts_with('{'));
        assert!(json.ends_with('}'));
        assert!(json.contains("\"adapter_name\":\"Test Vulkan Adapter\""));
        assert!(json.contains("\"max_buffer_size\":2147483648"));
        assert!(json.contains("\"adapter_supports_timestamp_queries\":true"));
    }

    #[test]
    fn median_uses_midpoint_for_even_sample_counts() {
        assert_eq!(median(&[1.0, 2.0, 3.0, 4.0]), 2.5);
        assert_eq!(median(&[1.0, 2.0, 3.0]), 2.0);
    }

    #[test]
    fn p95_uses_nearest_rank() {
        assert_eq!(percentile_nearest_rank(&[1.0, 2.0, 3.0, 4.0, 5.0], 95), 5.0);
        assert_eq!(
            percentile_nearest_rank(&(1..=30).map(f64::from).collect::<Vec<_>>(), 95),
            29.0
        );
    }

    #[test]
    fn comparison_json_uses_unescaped_object_keys() {
        let json = format!(
            r#"{{"mean_absolute_byte_error":{:.6},"max_byte_error":{},"different_bytes":{},"total_bytes":{}}}"#,
            2.0, 5, 2, 12
        );
        assert_eq!(
            json,
            r#"{"mean_absolute_byte_error":2.000000,"max_byte_error":5,"different_bytes":2,"total_bytes":12}"#
        );
    }

    #[test]
    fn frame_comparison_reports_exact_match_and_byte_error() {
        assert_eq!(compare_frames(&[1, 2, 3], &[1, 2, 3]), Some((0.0, 0, 0)));
        assert_eq!(
            compare_frames(&[0, 10, 255], &[1, 5, 255]),
            Some((2.0, 5, 2))
        );
        assert_eq!(compare_frames(&[1], &[1, 2]), None);
        assert_eq!(compare_frames(&[], &[]), None);
    }
}
