#!/usr/bin/env python3
"""Summarize Phase 9 renderer profiles without silently declaring a winner."""
from __future__ import annotations

import argparse
import json
import math
import statistics
from pathlib import Path


def load_json(path: Path):
    if not path.is_file():
        return None
    try:
        return json.loads(path.read_text(encoding="utf-8-sig"))
    except (OSError, json.JSONDecodeError):
        return None


def num(value):
    return value if isinstance(value, (int, float)) and math.isfinite(value) else None


# Keep the explicit name used by the final qualification gates.
number = num


def fmt(value, digits=3):
    value = num(value)
    return "n/a" if value is None else f"{value:.{digits}f}"


def median(values):
    values = [v for v in values if num(v) is not None]
    return statistics.median(values) if values else None


def delta_percent(reference, candidate):
    if reference is None or candidate is None or reference <= 0:
        return None
    return (reference - candidate) / reference * 100.0


def read_native(quality_dir: Path):
    records, errors = [], []
    for path in sorted(quality_dir.glob("native-*.json")):
        data = load_json(path)
        if data is None:
            errors.append(f"Could not parse {path.name}")
        else:
            data["_path"] = str(path)
            records.append(data)
    return records, errors


def read_matrix(matrix_root: Path):
    grouped, errors = {}, []
    summaries = sorted(matrix_root.glob("*/summary.json"))
    for summary_path in summaries:
        run_name = summary_path.parent.name
        data = load_json(summary_path)
        if data is None:
            errors.append(f"{run_name}: summary.json missing or invalid")
            continue
        for error in data.get("errors", []):
            errors.append(
                f"{run_name}: {error.get('configuration_id', 'unknown')} — "
                f"{error.get('error', 'failed')}"
            )
        for record in data.get("results", []):
            key = (
                record.get("renderer"), record.get("scene"), record.get("samples"),
                record.get("width"), record.get("height"),
            )
            grouped.setdefault(key, []).append((run_name, record))
    return grouped, errors, len(summaries)


def native_section(records):
    lines = [
        "## Native WGPU stage profile and CPU-surfel parity",
        "",
        "| Fixture | Surfels | Repeat | Resolution | CPU p95 ms | GPU wall p95 ms | Clear p95 | Transform p95 | Depth p95 | Owner p95 | Shade p95 | Min IoU | Min recall | Min precision | Max contour p95 px |",
        "|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|",
    ]
    stages = {name: [] for name in ("clear", "transform", "depth", "owner", "shade")}
    timestamp_count = 0
    for data in records:
        views = data.get("view_results", [])
        cpu_p95 = median([v.get("cpu_frame_ms", {}).get("p95") for v in views])
        gpu_p95 = median([v.get("gpu_frame_ms_including_readback", {}).get("p95") for v in views])
        stage_values = {}
        for stage in stages:
            samples = [
                v.get("gpu_compute_stage_ms", {}).get(stage, {}).get("p95")
                for v in views if isinstance(v.get("gpu_compute_stage_ms"), dict)
            ]
            stage_values[stage] = median(samples)
            if stage_values[stage] is not None:
                stages[stage].append(stage_values[stage])
                timestamp_count += 1
        minima = {}
        for field in ("mask_iou", "cpu_reference_recall", "gpu_precision"):
            minima[field] = min(
                (num(v.get(field)) for v in views if num(v.get(field)) is not None),
                default=None,
            )
        contours = [
            v.get("symmetric_contour_distance_pixels", {}).get("p95")
            for v in views if isinstance(v.get("symmetric_contour_distance_pixels"), dict)
        ]
        max_contour = max((num(v) for v in contours if num(v) is not None), default=None)
        lines.append(
            "| {shape} | {count} | {repeat}x | {resolution} | {cpu} | {gpu} | {clear} | {transform} | {depth} | {owner} | {shade} | {iou} | {recall} | {precision} | {contour} |".format(
                shape=data.get("shape", "unknown"), count=data.get("surfel_count", "n/a"),
                repeat=data.get("repeat_factor", 1),
                resolution=f"{data.get('width', '?')}x{data.get('height', '?')}",
                cpu=fmt(cpu_p95), gpu=fmt(gpu_p95),
                clear=fmt(stage_values["clear"]), transform=fmt(stage_values["transform"]),
                depth=fmt(stage_values["depth"]), owner=fmt(stage_values["owner"]),
                shade=fmt(stage_values["shade"]), iou=fmt(minima["mask_iou"], 5),
                recall=fmt(minima["cpu_reference_recall"], 5),
                precision=fmt(minima["gpu_precision"], 5), contour=fmt(max_contour),
            )
        )
    if not records:
        lines.append("| No native fixture profiles found | — | — | — | — | — | — | — | — | — | — | — | — | — | — |")
    lines += [
        "",
        f"Native fixture profiles found: {len(records)}.",
        "GPU stage values are hardware timestamp-query durations when available. n/a means the adapter did not enable or support timestamp queries.",
        "GPU frame wall time includes submission, blocking image readback, and CPU copying; it is not pure device execution time.",
        "",
    ]
    if timestamp_count:
        lines += ["| Stage | Median fixture/view p95 (ms) |", "|---|---:|"]
        for name, values in stages.items():
            lines.append(f"| {name} | {fmt(median(values))} |")
        lines.append("")
    return lines


def matrix_section(grouped, errors, run_count):
    gate_passed = False
    lines = [
        "## Same-input hidden-window CPU / legacy WGPU / native WGPU matrix",
        "",
        "Each mode receives the same deterministic Pixel input records, camera, light, resolution, hidden SDL window, texture update, and canvas presentation loop. Native surfels are created from those same Pixel positions/colors/sizes using a +Z tangent frame.",
        "",
        "| Scene | Samples | Resolution | CPU p95 | Legacy GPU p95 | Native GPU p95 | Native vs legacy | Legacy work p95 | Native work p95 | Legacy present p95 | Native present p95 | Native init | Native gen | Native load | Native buffers B | Legacy frame input B | Native static upload B | Native frame input B | Runs |",
        "|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|",
    ]
    config_keys = sorted({(key[1], key[2], key[3], key[4]) for key in grouped})
    core_configs = [
        (scene, samples, width, height)
        for scene in ("synthetic-sphere", "high-overlap")
        for samples in (10000, 100000, 350000)
        for width, height in ((640, 480), (1280, 720))
    ]
    core_config_set = set(core_configs)
    deltas_by_config, high_deltas, invalid_core_metrics = [], [], []
    paired_configs = 0
    paired_run_counts = {}
    for scene, samples, width, height in config_keys:
        legacy = {run: rec for run, rec in grouped.get(("gpu", scene, samples, width, height), [])}
        native = {run: rec for run, rec in grouped.get(("gpu-surfel", scene, samples, width, height), [])}
        cpu = {run: rec for run, rec in grouped.get(("cpu", scene, samples, width, height), [])}
        runs = sorted(set(legacy) & set(native))
        if not runs:
            continue
        paired_configs += 1
        paired_run_counts[(scene, samples, width, height)] = len(runs)
        legacy_p95_runs = [num(legacy[r].get("frame_total_ms", {}).get("p95")) for r in runs]
        native_p95_runs = [num(native[r].get("frame_total_ms", {}).get("p95")) for r in runs]
        deltas = [
            delta_percent(a, b) for a, b in zip(legacy_p95_runs, native_p95_runs)
        ]
        key = (scene, samples, width, height)
        if key in core_config_set and (len(deltas) < len(runs) or any(value is None for value in deltas)):
            invalid_core_metrics.append(key)
        delta = median(deltas)
        deltas_by_config.append((scene, samples, width, height, delta))
        if scene == "high-overlap" and samples == 350000 and width == 1280 and height == 720:
            high_deltas.extend(v for v in deltas if v is not None)
        legacy_p95 = median(legacy_p95_runs)
        native_p95 = median(native_p95_runs)
        legacy_present = median([
            (legacy[r].get("presentation_ms") or {}).get("p95") for r in runs
        ])
        native_present = median([
            (native[r].get("presentation_ms") or {}).get("p95") for r in runs
        ])
        cpu_p95 = median([
            cpu[r].get("frame_total_ms", {}).get("p95") for r in runs if r in cpu
        ])
        legacy_work = median([
            (legacy[r].get("renderer_work_ms") or {}).get("p95") for r in runs
        ])
        native_work = median([
            (native[r].get("renderer_work_ms") or {}).get("p95") for r in runs
        ])
        native_init = median([native[r].get("initialization_ms") for r in runs])
        native_generation = median([native[r].get("geometry_generation_ms") for r in runs])
        native_load = median([native[r].get("renderer_load_ms") for r in runs])
        native_mae = median([
            (native[r].get("cpu_gpu_comparison") or {}).get("mean_absolute_byte_error")
            for r in runs
        ])
        legacy_mae = median([
            (legacy[r].get("cpu_gpu_comparison") or {}).get("mean_absolute_byte_error")
            for r in runs
        ])
        memory = median([native[r].get("estimated_gpu_buffer_bytes") for r in runs])
        legacy_frame_input = median([
            legacy[r].get("estimated_frame_input_upload_bytes_per_frame") for r in runs
        ])
        native_static_upload = median([
            native[r].get("estimated_static_geometry_upload_bytes") for r in runs
        ])
        native_frame_input = median([
            native[r].get("estimated_frame_input_upload_bytes_per_frame") for r in runs
        ])
        lines.append(
            f"| {scene} | {samples:,} | {width}x{height} | {fmt(cpu_p95)} | "
            f"{fmt(legacy_p95)} | {fmt(native_p95)} | {fmt(delta, 2)}% | "
            f"{fmt(legacy_work)} | {fmt(native_work)} | {fmt(legacy_present)} | "
            f"{fmt(native_present)} | {fmt(native_init)} | {fmt(native_generation)} | "
            f"{fmt(native_load)} | {fmt(memory, 0)} | {fmt(legacy_frame_input, 0)} | "
            f"{fmt(native_static_upload, 0)} | {fmt(native_frame_input, 0)} | {len(runs)} |"
        )
    if not paired_configs:
        lines.append("| No paired native/legacy window results | — | — | — | — | — | — | — | — | — | — | — | — | — | — | — | — | — | — |")
    lines += [
        "",
        f"Window matrix runs discovered: {run_count}; paired configurations: {paired_configs}/{len(config_keys)}.",
        "Buffer footprints are source-layout estimates, not driver-reported resident-memory telemetry.",
        "",
    ]
    complete_core = sum(1 for key in core_configs if paired_run_counts.get(key, 0) >= 2)
    if len(high_deltas) < 2 or complete_core < len(core_configs) or invalid_core_metrics:
        lines += [
            "### Predeclared performance gate",
            "",
            f"Inconclusive: requires two paired repeat runs with valid p95 metrics for all 12 core configurations; found {len(high_deltas)} high-load repeat(s), {complete_core}/12 complete core configurations, and {len(invalid_core_metrics)} core configuration(s) with missing p95 values.",
            "",
        ]
    else:
        high_delta = median(high_deltas)
        regressions = [
            item for item in deltas_by_config
            if (item[0], item[1], item[2], item[3]) in core_config_set
            and not (item[0] == "high-overlap" and item[1] == 350000 and item[2] == 1280 and item[3] == 720)
            and item[4] is not None and item[4] < -5.0
        ]
        gate_passed = high_delta is not None and high_delta >= 10.0 and not regressions
        lines += [
            "### Predeclared performance gate",
            "",
            f"- High load (high-overlap, 350,000 samples, 1280x720): {fmt(high_delta, 2)}% p95 change; target is at least +10% improvement.",
            f"- Other paired configurations with more than 5% p95 regression: {len(regressions)}; target is zero.",
            f"- High-load gate: {'PASS' if high_delta is not None and high_delta >= 10.0 else 'NOT MET'}.",
            f"- Regression gate: {'PASS' if not regressions else 'NOT MET'}.",
            "",
        ]
        if regressions:
            lines.append("Regressions exceeding 5%:")
            for scene, samples, width, height, delta in regressions:
                lines.append(f"- {scene}, {samples:,} samples, {width}x{height}: {fmt(delta, 2)}% p95 change.")
            lines.append("")
    if errors:
        lines += ["### Matrix errors / unsupported configurations", ""]
        lines.extend(f"- {entry}" for entry in errors)
        lines.append("")
    return lines, gate_passed


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--quality-dir", required=True)
    parser.add_argument("--matrix-root", required=True)
    parser.add_argument("--capacity-json", required=True)
    parser.add_argument("--teapot-json", required=True)
    parser.add_argument("--output", required=True)
    parser.add_argument("--commit", default="unknown")
    args = parser.parse_args()

    quality_dir, matrix_root = Path(args.quality_dir), Path(args.matrix_root)
    capacity = load_json(Path(args.capacity_json))
    teapot = load_json(Path(args.teapot_json))
    native, quality_errors = read_native(quality_dir)
    grouped, matrix_errors, run_count = read_matrix(matrix_root)

    lines = [
        "# Phase 9 — Renderer Optimization Qualification",
        "",
        f"Commit: {args.commit}",
        "Build profile: release",
        "Renderer default: unchanged; Phase 10 owns the adoption decision.",
        "",
        "This report separates device timestamp measurements, host wall time, hidden-window timing, and setup costs. It does not weaken the Phase 7/8 correctness checks or infer performance from unrelated benchmarks.",
        "",
    ]
    lines.extend(native_section(native))
    matrix_lines, matrix_gate_passed = matrix_section(grouped, matrix_errors, run_count)
    lines.extend(matrix_lines)

    required_fixtures = {"sphere", "rounded-box", "capsule", "composite"}
    required_resolutions = {(640, 480), (1280, 720)}
    native_core = {
        (record.get("shape"), record.get("width"), record.get("height")): record
        for record in native
    }
    fixture_gaps = []
    for fixture in sorted(required_fixtures):
        for width, height in sorted(required_resolutions):
            record = native_core.get((fixture, width, height))
            views = record.get("view_results", []) if record is not None else []
            complete_views = len(views) == 8 and all(
                all(
                    number(view.get(field)) is not None
                    for field in ("mask_iou", "cpu_reference_recall", "gpu_precision", "mean_absolute_byte_error")
                )
                for view in views
            )
            if not complete_views:
                fixture_gaps.append(f"{fixture} at {width}x{height} (expected 8 complete view/light metric records)")

    lines += ["## Native WGPU teapot profile", ""]
    if teapot is None:
        lines.append("No native WGPU teapot capture found.")
    else:
        cpu, gpu = teapot.get("cpu_frame_ms", {}), teapot.get("gpu_frame_ms_including_readback", {})
        lines += [
            f"- MSH nodes / prepared surfels: {teapot.get('mesh_node_count', 'n/a')} / {teapot.get('surfel_count', 'n/a')}.",
            f"- Resolution: {teapot.get('width', '?')}x{teapot.get('height', '?')}.",
            f"- CPU preparation: {fmt(teapot.get('cpu_preparation_ms'))} ms; GPU initialization: {fmt(teapot.get('gpu_initialization_ms'))} ms; surfel upload: {fmt(teapot.get('gpu_upload_ms'))} ms.",
            f"- CPU p95: {fmt(cpu.get('p95'))} ms; native GPU wall p95 including readback: {fmt(gpu.get('p95'))} ms.",
            f"- IoU / recall / precision: {fmt(teapot.get('mask_iou'), 5)} / {fmt(teapot.get('cpu_reference_recall'), 5)} / {fmt(teapot.get('gpu_precision'), 5)}.",
            f"- Mean byte error: {fmt(teapot.get('mean_absolute_byte_error'), 4)}; max byte error: {teapot.get('max_byte_error', 'n/a')}; shading error: {fmt(teapot.get('mean_shading_byte_error_on_overlap'), 4)}.",
            f"- Contour metrics: {json.dumps(teapot.get('symmetric_contour_distance_pixels'))}.",
            f"- GPU compute stages: {json.dumps(teapot.get('gpu_compute_stage_ms'))}.",
            f"- Estimated GPU buffer footprint: {teapot.get('estimated_gpu_buffer_bytes', 'n/a')} bytes (source-layout estimate).",
        ]
    lines.append("")

    lines += ["## 350,000-surfel pass-grouping A/B", ""]
    if capacity is None:
        lines.append("No 350k pass A/B capture found.")
    else:
        before = capacity.get("per_batch_passes", {}).get("wall_ms", {})
        after = capacity.get("grouped_passes", {}).get("wall_ms", {})
        lines += [
            f"- Adapter: {capacity.get('adapter', {}).get('name', 'unknown')} ({capacity.get('adapter', {}).get('backend', 'unknown')}).",
            f"- Surfels / batches: {capacity.get('surfel_budget', 'n/a')} / {capacity.get('batch_count', 'n/a')}.",
            f"- Per-batch pass p95: {fmt(before.get('p95'))} ms; grouped pass p95: {fmt(after.get('p95'))} ms.",
            f"- p95 wall-time improvement: {fmt(capacity.get('p95_wall_improvement_percent'), 2)}%.",
            f"- Output bit-identical: {capacity.get('outputs_identical', False)}; resize passed: {capacity.get('resize_640x480_passed', False)}.",
            f"- Per-batch GPU stages: {json.dumps(capacity.get('per_batch_passes', {}).get('gpu_compute_stage_ms'))}.",
            f"- Grouped GPU stages: {json.dumps(capacity.get('grouped_passes', {}).get('gpu_compute_stage_ms'))}.",
            "Both modes use identical data, shaders, adapter, timestamp instrumentation, and warmup/measurement counts.",
        ]
    lines.append("")

    lines += [
        "## Interpretation and evidence limits",
        "",
        "- GPU stage values are hardware timestamp-query durations and are reported only when supported. Native off-screen wall time includes submission and blocking readback. Hidden-window matrix time also includes texture upload and canvas presentation calls.",
        "- Legacy WGPU Pixel and native WGPU surfel modes use the same generated inputs and host presentation loop, but their representations and raster algorithms differ. Frame timing is the direct performance comparison; CPU-image errors are separate diagnostics.",
        "- Native analytic fixtures and teapot compare against the CPU oriented-surfel renderer. They do not independently establish quality against a second rasterizer or dense reference.",
        "- Buffer footprints are estimates derived from source layouts, not actual driver resident-memory measurements.",
        "- Phase 8 parity thresholds remain provisional: a second-run Phase 8 review and independent PNG visual sign-off were not collected. This report therefore shows metrics rather than silently freezing new thresholds.",
        "- The predeclared high-load gate is high-overlap, 350,000 samples, 1280x720. Do not select another workload if that gate fails.",
        "- No renderer-default change is part of Phase 9. A failed or inconclusive performance gate means keep native surfels as an opt-in capability/quality path.",
        "",
    ]
    if quality_errors:
        lines += ["## Native capture errors", ""]
        lines.extend(f"- {error}" for error in quality_errors)
        lines.append("")

    output = Path(args.output)
    output.parent.mkdir(parents=True, exist_ok=True)
    output.write_text("\n".join(lines), encoding="utf-8")
    print(f"wrote {output}")

    capacity_passed = (
        capacity is not None
        and capacity.get("outputs_identical") is True
        and capacity.get("resize_640x480_passed") is True
        and capacity.get("empty_scene_transparent") is True
        and number(capacity.get("surfel_budget")) == 350000
        and number(capacity.get("batch_count")) is not None
        and capacity.get("batch_count", 0) > 1
        and number(capacity.get("per_batch_passes", {}).get("wall_ms", {}).get("p95")) is not None
        and number(capacity.get("grouped_passes", {}).get("wall_ms", {}).get("p95")) is not None
    )
    teapot_passed = (
        teapot is not None
        and number(teapot.get("surfel_count")) is not None
        and all(
            number(teapot.get(field)) is not None
            for field in ("mask_iou", "cpu_reference_recall", "gpu_precision", "mean_absolute_byte_error")
        )
        and number(teapot.get("cpu_frame_ms", {}).get("p95")) is not None
        and number(teapot.get("gpu_frame_ms_including_readback", {}).get("p95")) is not None
    )
    quality_passed = not fixture_gaps
    overall_passed = matrix_gate_passed and quality_passed and teapot_passed and capacity_passed
    if not overall_passed:
        print("Phase 9 qualification gate: NOT PASSED")
        if not matrix_gate_passed:
            print("- Same-input performance matrix gate is failed or inconclusive.")
        if fixture_gaps:
            print("- Missing native fixture captures: " + "; ".join(fixture_gaps))
        if not teapot_passed:
            print("- Native WGPU teapot capture is missing or invalid.")
        if not capacity_passed:
            print("- 350k exact-output multi-batch A/B or lifecycle result is missing/failed.")
        raise SystemExit(1)
    print("Phase 9 qualification gate: PASS")


if __name__ == "__main__":
    main()
