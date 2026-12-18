#!/usr/bin/env python3
"""Build the local Phase 11 capture report from native GPU/CPU comparison JSON."""
import argparse
import json
import platform
from pathlib import Path


def read_json(path: Path):
    try:
        return json.loads(path.read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError) as exc:
        return {"_error": str(exc)}


def number(values):
    values = [value for value in values if isinstance(value, (int, float))]
    return max(values) if values else None


def minimum(values):
    values = [value for value in values if isinstance(value, (int, float))]
    return min(values) if values else None


def fmt(value, digits=4):
    return "n/a" if value is None else f"{value:.{digits}f}"


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--quality-root", required=True)
    parser.add_argument("--output", required=True)
    parser.add_argument("--commit", default="unknown")
    args = parser.parse_args()

    root = Path(args.quality_root)
    output = Path(args.output)
    records = []
    errors = []
    for path in sorted(root.rglob("*-gpu.json")):
        record = read_json(path)
        if "_error" in record:
            errors.append(f"{path}: {record['_error']}")
            continue
        sampling_path = path.with_name(path.name.replace("-gpu.json", "-sampling.json"))
        sampling = read_json(sampling_path)
        if "_error" in sampling:
            errors.append(f"{sampling_path}: {sampling['_error']}")
            sampling = {}
        views = record.get("view_results", [])
        contours = [
            (view.get("symmetric_contour_distance_pixels") or {}).get("p95")
            for view in views
        ]
        scene_or_render_only = record.get("shape") in {
            "independent-overlap-layers",
            "procedural-object-scene",
            "coplanar-depth-tie",
            "translucent-single-layer",
            "scale-sweep",
            "closed-cavity-shell",
            "enclosed-channel",
        }
        records.append({
            "path": path,
            "record": record,
            "views": views,
            "sampling": sampling,
            "coverage_p95": None if scene_or_render_only else (sampling.get("coverage_distance") or {}).get("p95"),
            "coverage_max": None if scene_or_render_only else (sampling.get("coverage_distance") or {}).get("max"),
            "within_target_fraction": None if scene_or_render_only else sampling.get("coverage_within_target_error_fraction"),
            "min_iou": min((v.get("mask_iou", 0.0) for v in views), default=None),
            "min_recall": min((v.get("cpu_reference_recall", 0.0) for v in views), default=None),
            "min_precision": minimum(v.get("gpu_precision") for v in views),
            "max_byte_error": number(v.get("max_byte_error") for v in views),
            "max_contour_p95": number(contours),
            "max_shading_error": number(v.get("mean_shading_byte_error_on_overlap") for v in views),
        })

    adapters = {
        (r["record"].get("adapter", {}).get("name"),
         r["record"].get("adapter", {}).get("backend"),
         r["record"].get("adapter", {}).get("driver"))
        for r in records
    }
    total_views = sum(len(r["views"]) for r in records)
    missing_images = []
    for item in records:
        for view in item["views"]:
            for key in ("cpu_png", "gpu_png", "difference_png"):
                image_path = view.get(key)
                if not image_path or not Path(image_path).is_file():
                    missing_images.append(f"{item['record'].get('shape', 'unknown')} / {view.get('view', 'unknown')}: {key} ({image_path})")

    lines = [
        "# Phase 11 — Renderer Stabilization and Visual Coverage",
        "",
        f"**Commit:** `{args.commit}`  ",
        f"**Platform:** {platform.platform()} / {platform.machine()}  ",
        f"**Fixture comparisons:** {len(records)}  ",
        f"**Per-view comparisons:** {total_views}  ",
        "",
        "## Automated fixture results",
        "",
        "| Fixture | Surfels | Views | Coverage p95 | Within target | Min IoU | Min CPU recall | Min GPU precision | Max byte error | Max contour p95 (px) | Max shading error |",
        "|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|",
    ]
    for item in records:
        r = item["record"]
        lines.append(
            f"| {r.get('shape', item['path'].stem)} | {r.get('surfel_count', 'n/a')} | "
            f"{len(item['views'])} | {fmt(item['coverage_p95'])} | {fmt(item['within_target_fraction'])} | "
            f"{fmt(item['min_iou'])} | {fmt(item['min_recall'])} | "
            f"{fmt(item['min_precision'])} | {item['max_byte_error'] if item['max_byte_error'] is not None else 'n/a'} | "
            f"{fmt(item['max_contour_p95'], 2)} | {fmt(item['max_shading_error'])} |"
        )

    lines += ["", "## Adapter identities", ""]
    if adapters:
        lines += ["| Adapter | Backend | Driver |", "|---|---|---|"]
        for name, backend, driver in sorted(adapters, key=lambda item: str(item)):
            lines.append(f"| {name or 'n/a'} | {backend or 'n/a'} | {driver or 'n/a'} |")
    else:
        lines.append("No adapter metadata was available.")

    lines += [
        "",
        "## Capture interpretation",
        "",
        "- These comparisons use the same generated surfels in the CPU and native WGPU renderers; parity does not prove the underlying geometry is correct.",
        "- Review CPU, GPU, and difference PNGs directly. Pay particular attention to thin-feature loss, concavity, silhouettes, and maximum/contour errors.",
        "- Existing Phase 7/8 metric definitions and acceptance criteria are unchanged.",
        "- The Phase 11 PowerShell runner checks PNG SHA-256 repeatability between pass 1 and pass 2.",
        "",
        "## Manual qualification status",
        "",
        "- The user reports the original Phase 8/9 visual review and interactive camera/light/resize/minimize/restore/shutdown checks complete.",
        "- This report's added production-object, coplanar-tie, and translucent-layer captures still require visual inspection after the expanded run.",
        "- Translucency contract: alpha 0 is invisible; alpha 1 is opaque; one nearest fractional-alpha surface blends over the nearest opaque surface. Equal-depth ties select the earliest input surfel.",
        "- Multiple translucent layers are not composited; only the nearest translucent layer contributes per pixel.",
        "",
        "## Validation limitations",
        "",
        "This report is generated from local capture JSON. It does not certify interactive window behavior or replace human inspection of the PNGs.",
        "Run on Windows/Vulkan/GTX 650 with driver 475.14 for the intended target qualification.",
        "",
    ]
    if errors:
        lines += ["## Artifact errors", ""] + [f"- {error}" for error in errors] + [""]
    if len(records) != 17:
        lines += [f"**Incomplete fixture set:** found {len(records)} of 17 expected GPU fixture reports.", ""]
    if any(len(item["views"]) != 8 for item in records):
        lines += ["**Incomplete view set:** one or more fixtures did not produce all eight camera/light comparisons.", ""]
    if missing_images:
        lines += ["## Missing PNG artifacts", ""] + [f"- {path}" for path in missing_images] + [""]

    output.parent.mkdir(parents=True, exist_ok=True)
    output.write_text("\n".join(lines), encoding="utf-8")
    print(f"Wrote {output}")
    if len(records) != 17 or any(len(item["views"]) != 8 for item in records) or missing_images or errors:
        raise SystemExit(1)


if __name__ == "__main__":
    main()
