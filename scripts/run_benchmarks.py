#!/usr/bin/env python3
"""Run a repeatable CPU/GPU legacy-renderer benchmark matrix."""
import argparse
import csv
import json
import os
import platform
import subprocess
import sys
from pathlib import Path


def git_value(repo_root: Path, *arguments: str) -> str:
    try:
        return subprocess.check_output(
            ["git", *arguments],
            cwd=repo_root,
            text=True,
            stderr=subprocess.DEVNULL,
        ).strip()
    except (OSError, subprocess.CalledProcessError):
        return "unknown"


def parse_resolutions(value: str):
    parsed = []
    for token in value.split(","):
        try:
            width, height = (int(part) for part in token.lower().split("x", 1))
        except (ValueError, TypeError):
            raise argparse.ArgumentTypeError(f"invalid resolution: {token}")
        if width < 2 or height < 2:
            raise argparse.ArgumentTypeError(f"resolution must be at least 2x2: {token}")
        parsed.append((width, height))
    return parsed


def parse_counts(value: str):
    try:
        counts = [int(token) for token in value.split(",")]
    except ValueError as exc:
        raise argparse.ArgumentTypeError("sample counts must be comma-separated integers") from exc
    if not counts or any(count <= 0 for count in counts):
        raise argparse.ArgumentTypeError("sample counts must be positive")
    return counts


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--binary", default="target/release/perfectengine-benchmark")
    parser.add_argument("--renderers", default="cpu,gpu")
    parser.add_argument("--resolutions", default="800x600,1280x720")
    parser.add_argument("--sample-counts", default="10000,100000,350000")
    parser.add_argument("--stress-count", type=int, default=2000000)
    parser.add_argument("--include-stress", action="store_true")
    parser.add_argument("--scenes", default="synthetic-sphere,high-overlap")
    parser.add_argument("--warmup-frames", type=int, default=30)
    parser.add_argument("--measure-frames", type=int, default=120)
    parser.add_argument("--build-profile", default="unknown")
    parser.add_argument("--output-dir", default="results/phase7/performance")
    args = parser.parse_args()

    if args.warmup_frames < 0 or args.measure_frames < 2:
        parser.error("warmup frames must be non-negative and measured frames must be at least 2")

    repo_root = Path(__file__).resolve().parents[1]
    binary = Path(args.binary)
    if not binary.is_absolute():
        binary = repo_root / binary
    binary = binary.resolve()
    if not binary.is_file():
        parser.error(f"benchmark binary does not exist: {binary}")

    renderers = [value.strip() for value in args.renderers.split(",") if value.strip()]
    scenes = [value.strip() for value in args.scenes.split(",") if value.strip()]
    if not renderers or any(value not in {"cpu", "gpu", "gpu-surfel"} for value in renderers):
        parser.error("renderers must be a comma-separated subset of cpu,gpu,gpu-surfel")
    if not scenes:
        parser.error("at least one scene is required")

    resolutions = parse_resolutions(args.resolutions)
    counts = parse_counts(args.sample_counts)
    if args.include_stress:
        if args.stress_count <= 0:
            parser.error("stress count must be positive")
        counts.append(args.stress_count)

    output = Path(args.output_dir)
    if not output.is_absolute():
        output = repo_root / output
    output.mkdir(parents=True, exist_ok=True)

    records = []
    errors = []
    for renderer in renderers:
        for scene in scenes:
            for count in counts:
                for width, height in resolutions:
                    tag = f"{renderer}-{scene}-{count}-{width}x{height}"
                    destination = output / tag
                    destination.mkdir(parents=True, exist_ok=True)
                    command = [
                        str(binary),
                        "--renderer", renderer,
                        "--scene", scene,
                        "--samples", str(count),
                        "--width", str(width),
                        "--height", str(height),
                        "--warmup-frames", str(args.warmup_frames),
                        "--measure-frames", str(args.measure_frames),
                        "--output", str(destination / "summary.json"),
                    ]
                    try:
                        subprocess.run(command, check=True, cwd=repo_root)
                        data = json.loads((destination / "summary.json").read_text(encoding="utf-8"))
                        data["configuration_id"] = tag
                        records.append(data)
                    except (subprocess.CalledProcessError, OSError, ValueError) as exc:
                        failure = {
                            "configuration_id": tag,
                            "error": str(exc),
                            "command": command,
                        }
                        errors.append(failure)
                        (destination / "error.json").write_text(
                            json.dumps(failure, indent=2),
                            encoding="utf-8",
                        )

    environment = {
        "os": platform.platform(),
        "architecture": platform.machine(),
        "logical_cpu_count": os.cpu_count(),
        "python": sys.version,
        "binary": str(binary),
        "runner_version": 2,
        "build_profile": args.build_profile,
        "commit_sha": git_value(repo_root, "rev-parse", "HEAD"),
        "branch": git_value(repo_root, "branch", "--show-current"),
        "warmup_frames": args.warmup_frames,
        "measure_frames": args.measure_frames,
        "renderers": renderers,
        "scenes": scenes,
        "sample_counts": counts,
        "resolutions": [f"{width}x{height}" for width, height in resolutions],
    }
    (output / "environment.json").write_text(
        json.dumps(environment, indent=2),
        encoding="utf-8",
    )
    (output / "summary.json").write_text(
        json.dumps(
            {
                "environment": "environment.json",
                "results": records,
                "errors": errors,
            },
            indent=2,
        ),
        encoding="utf-8",
    )
    with (output / "summary.csv").open("w", newline="", encoding="utf-8") as stream:
        fields = [
            "configuration_id", "renderer", "scene", "samples",
            "width", "height", "status", "initialization_ms",
            "geometry_generation_ms", "renderer_load_ms", "estimated_gpu_buffer_bytes",
            "estimated_static_geometry_upload_bytes", "estimated_frame_input_upload_bytes_per_frame",
            "renderer_work_ms", "presentation_ms",

        ]
        writer = csv.DictWriter(stream, fieldnames=fields)
        writer.writeheader()
        for record in records:
            writer.writerow({key: record.get(key) for key in fields})

    print(f"wrote {len(records)} benchmark records and {len(errors)} errors to {output}")
    if errors:
        sys.exit(1)


if __name__ == "__main__":
    main()
