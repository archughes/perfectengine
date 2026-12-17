#!/usr/bin/env python3
"""Summarize local Phase 8 native WGPU surfel qualification artifacts."""
import argparse
import json
import platform
from pathlib import Path


def load(path: Path):
    if not path.is_file():
        return None
    try:
        return json.loads(path.read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError) as exc:
        return {"_error": str(exc), "_path": str(path)}


def fmt(value, digits=3):
    return "n/a" if value is None else f"{value:.{digits}f}"


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--quality-dir", required=True)
    parser.add_argument("--output", required=True)
    parser.add_argument("--commit", default="unknown")
    args = parser.parse_args()

    root = Path(args.quality_dir)
    output = Path(args.output)
    records = []
    errors = []
    for path in sorted(root.glob("*-gpu.json")):
        record = load(path)
        if record is None:
            continue
        if "_error" in record:
            errors.append(f"{path.name}: {record['_error']}")
        else:
            records.append(record)

    smoke_path = root / "capacity-smoke.json"
    smoke = load(smoke_path)
    if smoke and "_error" in smoke:
        errors.append(f"{smoke_path.name}: {smoke['_error']}")

    adapters = {
        (r.get("adapter", {}).get("name"), r.get("adapter", {}).get("backend"),
         r.get("adapter", {}).get("driver"))
        for r in records
    }
    lines = [
        "# Phase 8 — Native WGPU Oriented-Surfel Qualification",
        "",
        f"**Commit:** {args.commit}  ",
        f"**Platform:** {platform.platform()} / {platform.machine()}  ",
        f"**Fixtures captured:** {len(records)} of 4  ",
        "",
        "This report compares the native WGPU compute path against the production CPU oriented-surfel renderer using the same prepared geometry, camera, and light configurations.",
        "",
    ]

    if adapters:
        lines += ["## Adapter", "", "| Name | Backend | Driver |", "|---|---|---|"]
        for name, backend, driver in sorted(adapters, key=lambda item: str(item)):
            lines.append(f"| {name or 'n/a'} | {backend or 'n/a'} | {driver or 'n/a'} |")
        if len(adapters) > 1:
            lines += ["", "**Warning:** more than one adapter/driver identity appears in the fixture outputs."]
    elif records:
        lines += ["## Adapter", "", "Adapter metadata is missing from the available GPU records."]

    lines += [
        "",
        "## Fixture summary",
        "",
        "| Fixture | Surfels | Min IoU | Min CPU recall | Max byte error | Max contour p95 (px) | CPU p95 mean (ms) | GPU p95 mean incl. readback (ms) |",
        "|---|---:|---:|---:|---:|---:|---:|---:|",
    ]
    all_views = 0
    for record in records:
        views = record.get("view_results", [])
        all_views += len(views)
        min_iou = min((v.get("mask_iou", 0.0) for v in views), default=None)
        min_recall = min((v.get("cpu_reference_recall", 0.0) for v in views), default=None)
        max_error = max((v.get("max_byte_error", 0) for v in views), default=None)
        max_contour = max(
            ((v.get("symmetric_contour_distance_pixels") or {}).get("p95", 0.0) for v in views),
            default=None,
        )
        cpu_p95 = (
            sum(v.get("cpu_frame_ms", {}).get("p95", 0.0) for v in views) / len(views)
            if views else None
        )
        gpu_p95 = (
            sum(v.get("gpu_frame_ms_including_readback", {}).get("p95", 0.0) for v in views) / len(views)
            if views else None
        )
        lines.append(
            f"| {record.get('shape', 'unknown')} | {record.get('surfel_count', 'n/a')} | "
            f"{fmt(min_iou, 5)} | {fmt(min_recall, 5)} | {max_error if max_error is not None else 'n/a'} | "
            f"{fmt(max_contour, 2)} | {fmt(cpu_p95)} | {fmt(gpu_p95)} |"
        )

    lines += [
        "",
        f"**View comparisons:** {all_views} (expected 32 across four fixtures).",
        "",
        "## Per-view parity",
        "",
        "| Fixture | View | IoU | CPU recall | GPU precision | Mean byte error | Shading error | Contour p95 (px) | CPU p95 (ms) | GPU p95 incl. readback (ms) |",
        "|---|---|---:|---:|---:|---:|---:|---:|---:|---:|",
    ]
    for record in records:
        for view in record.get("view_results", []):
            contour = view.get("symmetric_contour_distance_pixels") or {}
            cpu = view.get("cpu_frame_ms", {})
            gpu = view.get("gpu_frame_ms_including_readback", {})
            lines.append(
                f"| {record.get('shape', 'unknown')} | {view.get('view', 'unknown')} | "
                f"{fmt(view.get('mask_iou'), 5)} | {fmt(view.get('cpu_reference_recall'), 5)} | "
                f"{fmt(view.get('gpu_precision'), 5)} | {fmt(view.get('mean_absolute_byte_error'), 3)} | "
                f"{fmt(view.get('mean_shading_byte_error_on_overlap'), 3)} | {fmt(contour.get('p95'), 2)} | "
                f"{fmt(cpu.get('p95'))} | {fmt(gpu.get('p95'))} |"
            )

    lines += ["", "## Capacity and lifecycle smoke checks", ""]
    if smoke and "_error" not in smoke:
        adapter = smoke.get("adapter", {})
        budget = smoke.get("surfel_budget")
        budget_text = f"{budget:,}" if isinstance(budget, int) else "n/a"
        lines += [
            f"- Adapter: {adapter.get('name', 'n/a')} ({adapter.get('backend', 'n/a')}; {adapter.get('driver', 'n/a')})",
            f"- Empty scene transparent: {smoke.get('empty_scene_transparent')}",
            f"- Surfel budget: {budget_text}",
            f"- GPU batches used: {smoke.get('batch_count', 'n/a')}",
            f"- Repeated frame deterministic: {smoke.get('repeated_frame_deterministic')}",
            f"- Visible pixels at 350k: {smoke.get('nontransparent_pixels', 'n/a')}",
            f"- Resize to 640x480: {smoke.get('resize_640x480_passed')}",
        ]
    else:
        lines.append("Capacity smoke result not found; run the full Phase 8 runner.")

    lines += [
        "",
        "## Interpretation and evidence limits",
        "",
        "- GPU frame timing is host wall time for compute submission plus blocking buffer readback. It is not a device execution timestamp and excludes SDL texture upload/presentation.",
        "- CPU frame timing is the off-screen CPU raster path and excludes SDL presentation.",
        "- Pixel-byte errors include alpha and RGB bytes; shading error is measured only where both renderers cover a pixel.",
        "- This phase is correctness-focused. No GPU performance win is claimed; Phase 9 owns profile-backed optimization.",
        "- Phase 7's single target run is the current reference baseline. A second-run variance estimate and PNG review were not collected, so thresholds remain provisional rather than statistically frozen.",
        "",
    ]
    if errors:
        lines += ["## Artifact errors", ""] + [f"- {error}" for error in errors] + [""]
    if len(records) != 4:
        lines += [f"**Incomplete:** found {len(records)} fixture JSON files; four are required.", ""]
    if all_views != 32:
        lines += [f"**Incomplete:** found {all_views} view comparisons; 32 are required.", ""]
    if smoke is None:
        lines += ["**Incomplete:** capacity smoke JSON is missing.", ""]

    output.parent.mkdir(parents=True, exist_ok=True)
    output.write_text("\n".join(lines), encoding="utf-8")
    print(f"Wrote {output}")


if __name__ == "__main__":
    main()
