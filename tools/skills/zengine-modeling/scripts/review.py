"""Inspect a ZEngine model without rebuilding it. Requires Python 3.9+."""

import argparse
import json
from pathlib import Path
import subprocess
import sys


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("project", type=Path)
    parser.add_argument("model", help="Assets/...zmodel or absolute model path")
    parser.add_argument("output", type=Path, help="New directory for PNGs and reports")
    parser.add_argument("--cli", default="zengine", help="Path to the ZEngine CLI")
    parser.add_argument("--check-opts", type=Path, help="CheckOpts JSON file")
    parser.add_argument("--sheet-opts", type=Path, help="CPU SheetOpts JSON for both previews")
    parser.add_argument("--tile-size", type=int, help="Override tile size (128–2048)")
    args = parser.parse_args()
    if args.tile_size is not None and not 128 <= args.tile_size <= 2048:
        parser.error("--tile-size must be between 128 and 2048")
    project = args.project.resolve(strict=True)
    output = args.output.resolve()
    output.mkdir(parents=True, exist_ok=False)
    print(output)

    def run(label, command, *params):
        cmd = [args.cli, "-p", str(project), "model", command, args.model, *params, "--json"]
        result = subprocess.run(cmd, stdout=subprocess.PIPE, encoding="utf-8")
        (output / (label + ".json")).write_text(result.stdout, encoding="utf-8")
        if result.returncode:
            raise RuntimeError(f"{command} exited with {result.returncode}: {result.stdout[:1200]}")
        report = json.loads(result.stdout)
        if report.get("ok") is not True:
            raise RuntimeError(f"{command}: {report.get('errors')}")
        for warning in report.get("warnings", []):
            print(warning, file=sys.stderr)
        return report["data"]

    def options(path):
        return ["--opts", "@" + str(path.resolve(strict=True))] if path else []

    run("describe", "describe")
    check = run("check", "check", *options(args.check_opts))
    summary = check["summary"]
    dimensions = " x ".join(f"{size:.6g}" for size in summary["dimensions"])
    print(f"passed={check['passed']}  estimated_tris={summary['estimated_tris']}  size={dimensions} m")
    for issue in check["issues"]:
        locations = issue.get("locations", [])
        where = f" at {locations[0]}" if locations else ""
        print(f"{issue['severity']} {issue['code']}: {issue['message']}{where}")
    if summary["faces"] > 200_000:
        print("Static assembly contact check exceeds the 200,000 face limit.", file=sys.stderr)

    # Keep both previews even if the mesh failed inspection.
    sheet = options(args.sheet_opts)
    if args.tile_size is not None:
        sheet.extend(["--tile-size", str(args.tile_size)])
    for mode in ("clay", "color"):
        path = output / (mode + ".png")
        run(mode, "sheet", str(path), "--mode", mode, "--no-wireframe", *sheet)
        if not path.is_file() or not path.stat().st_size:
            raise RuntimeError(f"Missing preview: {path}")
    return 0 if check["passed"] is True else 2


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (OSError, ValueError, RuntimeError, KeyError) as error:
        sys.exit(f"Review failed: {error}")
