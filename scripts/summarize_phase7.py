#!/usr/bin/env python3
"""Summarize the local Phase 7 renderer qualification artifacts."""
import argparse
import json
from pathlib import Path


def load_json(path: Path):
    if not path.is_file():
        return None
    return json.loads(path.read_text(encoding="utf-8"))


def fmt(value, digits=3):
    if value is None:
        return "n/a"
    return f"{value:.{digits}f}"


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--quality-dir", required=True)
    parser.add_argument("--performance-summary", required=True)
    parser.add_argument("--output", required=True)
    args = parser.parse_args()

    quality_dir = Path(args.quality_dir)
    performance_path = Path(args.performance_summary)
    output_path = Path(args.output)

    quality_records = []
    teapot_parity = load_json(quality_dir / "teapot-parity.json")
    for path in sorted(quality_dir.glob("*.json")):
        if path.name == "teapot-parity.json":
            continue
        data = load_json(path)
        if data is not None:
            quality_records.append(data)

    performance = load_json(performance_path)
    lines = [
        "# Phase 7 — Local Renderer Qualification Report",
        "",
        "This report summarizes the raw local qualification artifacts. It does not declare a renderer winner automatically.",
        "",
    ]

    if quality_records:
        commits = sorted({record.get("commit_sha", "unknown") for record in quality_records})
        lines += [
            f"**Commit(s):** {', '.join(commits)}",
            f"**Build profile(s):** {', '.join(sorted({record.get('build_profile', 'unknown') for record in quality_records}))}",
            "",
            "## Geometry and normal qualification",
            "",
            "| Shape | Surfels | Generation mean (ms) | Coverage p95 | Normal mean (deg) | Normal p95 (deg) |",
            "|---|---:|---:|---:|---:|---:|",
        ]
        for record in quality_records:
            coverage = record.get("coverage_distance", {})
            normals = (
                record.get("render_comparison", {})
                .get("oriented_surfel_qualification", {})
                .get("normal_angular_error_degrees", {})
            )
            generation = record.get("generation_ms", {})
            lines.append(
                "| {shape} | {count} | {generation} | {coverage} | {normal_mean} | {normal_p95} |".format(
                    shape=record.get("shape", "unknown"),
                    count=record.get("surfel_count", "n/a"),
                    generation=fmt(generation.get("mean")),
                    coverage=fmt(coverage.get("p95"), 5),
                    normal_mean=fmt(normals.get("mean")),
                    normal_p95=fmt(normals.get("p95")),
                )
            )

        lines += [
            "",
            "## Image quality and CPU frame cost",
            "",
            "| Shape | View | Surfel IoU | Pixel IoU | Surfel holes | Pixel holes | Surfel contour p95 (px) | Pixel contour p95 (px) | Surfel shading MAE | Pixel shading MAE | Legacy CPU p95 (ms) | Surfel CPU p95 (ms) | Legacy/surfel ratio |",
            "|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|",
        ]
        for record in quality_records:
            qualification = (
                record.get("render_comparison", {})
                .get("oriented_surfel_qualification", {})
            )
            for view in qualification.get("views", []):
                contour = view.get("symmetric_contour_distance_pixels", {})
                legacy_contour = view.get("legacy_symmetric_contour_distance_pixels", {})
                legacy = view.get("legacy_cpu_frame_ms", {})
                surfel = view.get("oriented_surfel_cpu_frame_ms", {})
                lines.append(
                    "| {shape} | {view} | {surfel_iou} | {pixel_iou} | {surfel_holes} | {pixel_holes} | {surfel_contour} | {pixel_contour} | {surfel_shading} | {pixel_shading} | {legacy_p95} | {surfel_p95} | {ratio} |".format(
                        shape=record.get("shape", "unknown"),
                        view=view.get("view", "unknown"),
                        surfel_iou=fmt(view.get("mask_iou"), 5),
                        pixel_iou=fmt(view.get("legacy_mask_iou"), 5),
                        surfel_holes=fmt(view.get("false_hole_fraction_inside_reference"), 5),
                        pixel_holes=fmt(view.get("legacy_false_hole_fraction_inside_reference"), 5),
                        surfel_contour=fmt(contour.get("p95"), 3),
                        pixel_contour=fmt(legacy_contour.get("p95"), 3),
                        surfel_shading=fmt(view.get("mean_shading_byte_error_on_overlap"), 3),
                        pixel_shading=fmt(view.get("legacy_mean_shading_byte_error_on_overlap"), 3),
                        legacy_p95=fmt(legacy.get("p95")),
                        surfel_p95=fmt(surfel.get("p95")),
                        ratio=fmt(view.get("legacy_over_surfel_mean_frame_time_ratio"), 3),
                    )
                )
    else:
        lines += ["No geometry-quality JSON artifacts were found.", ""]


    lines += ["", "## Teapot numerical parity", ""]
    if teapot_parity is None:
        lines.append("No deterministic teapot parity capture was found.")
    else:
        contour = teapot_parity.get("symmetric_contour_distance_pixels", {})
        legacy = teapot_parity.get("legacy_cpu_frame_ms", {})
        surfel = teapot_parity.get("oriented_surfel_cpu_frame_ms", {})
        lines += [
            f"**Commit / build:** {teapot_parity.get('commit_sha', 'unknown')} / {teapot_parity.get('build_profile', 'unknown')}",
            f"**Samples:** {teapot_parity.get('mesh_node_count', 'n/a')} MSH nodes; {teapot_parity.get('prepared_surfel_count', 'n/a')} prepared surfels",
            "",
            "| Mask IoU | Mean byte error | Max byte error | Different bytes | Contour p95 (px) | Legacy CPU p95 (ms) | Surfel CPU p95 (ms) | Legacy/surfel ratio |",
            "|---:|---:|---:|---:|---:|---:|---:|---:|",
            "| {iou} | {mae} | {maxerr} | {different} | {contour} | {legacy} | {surfel} | {ratio} |".format(
                iou=fmt(teapot_parity.get("mask_iou"), 6),
                mae=fmt(teapot_parity.get("mean_absolute_byte_error"), 3),
                maxerr=teapot_parity.get("max_byte_error", "n/a"),
                different=teapot_parity.get("different_bytes", "n/a"),
                contour=fmt(contour.get("p95"), 3),
                legacy=fmt(legacy.get("p95")),
                surfel=fmt(surfel.get("p95")),
                ratio=fmt(teapot_parity.get("legacy_over_surfel_mean_frame_time_ratio"), 3),
            ),
            "",
            f"Legacy image: {teapot_parity.get('legacy_png', 'n/a')}",
            f"Surfel image: {teapot_parity.get('surfel_png', 'n/a')}",
            f"Difference image: {teapot_parity.get('difference_png', 'n/a')}",
        ]

    lines += ["", "## Legacy CPU/WGPU performance matrix", ""]
    if performance is None:
        lines.append("No legacy performance matrix was found. Run the Phase 7 script without -SkipGpuMatrix.")
    else:
        environment = load_json(performance_path.parent / performance.get("environment", "environment.json")) or {}
        lines += [
            f"**Commit:** {environment.get('commit_sha', 'unknown')}",
            f"**Build profile:** {environment.get('build_profile', 'unknown')}",
            f"**OS / architecture:** {environment.get('os', 'unknown')} / {environment.get('architecture', 'unknown')}",
            "",
            "| Renderer | Scene | Samples | Resolution | Mean (ms) | p95 (ms) | Status | GPU adapter |",
            "|---|---|---:|---:|---:|---:|---|---|",
        ]
        for record in performance.get("results", []):
            timing = record.get("frame_total_ms", {})
            adapter = (record.get("gpu_adapter") or {}).get("adapter_name", "n/a")
            lines.append(
                "| {renderer} | {scene} | {samples} | {resolution} | {mean} | {p95} | {status} | {adapter} |".format(
                    renderer=record.get("renderer", "unknown"),
                    scene=record.get("scene", "unknown"),
                    samples=record.get("samples", "n/a"),
                    resolution=f"{record.get('width', '?')}x{record.get('height', '?')}",
                    mean=fmt(timing.get("mean")),
                    p95=fmt(timing.get("p95")),
                    status=record.get("status", "unknown"),
                    adapter=adapter,
                )
            )
        errors = performance.get("errors", [])
        if errors:
            lines += ["", f"**Matrix failures:** {len(errors)}"]
            for error in errors:
                lines.append(f"- {error.get('configuration_id', 'unknown')}: {error.get('error', 'unspecified error')}")
    lines += [
        "",
        "## Interpretation rules",
        "",
        "- The dense reference consists of 65,536 deterministic samples evaluated on the implicit field, with normals obtained from independent closed-form primitive gradients (the active primitive is selected by material attribution for the composite union). The reference and candidate are both rasterized by the production CPU oriented-surfel renderer; this isolates sampling/normal/coverage error, not differences between two independent rasterization algorithms.",
        "- Teapot similarity is a compatibility observation, not an analytic quality result.",
        "- A legacy/surfel mean-frame-time ratio above 1 means the measured CPU surfel frame was faster for that same sampled geometry and view. Preparation time is reported separately.",
        "- The legacy WGPU matrix uses synthetic workloads. It is a baseline for the existing Pixel/WGPU renderer, not a direct comparison against a native WGPU surfel implementation.",
        "- GPU values are wall-clock render-call times. They are not device execution times; no GPU speed claim should be based on them without timestamp-query instrumentation and validation.",
        "- This report applies no automatic pass/fail thresholds. Freeze thresholds only after inspecting repeatability, reference error, and target-device results.",
        "",
    ]

    output_path.parent.mkdir(parents=True, exist_ok=True)
    output_path.write_text("\n".join(lines), encoding="utf-8")
    print(f"wrote {output_path}")


if __name__ == "__main__":
    main()
