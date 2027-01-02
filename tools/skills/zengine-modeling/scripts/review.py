"""Inspect a ZModel (.zmodel) asset without rebuilding it. Requires Python 3.9+."""

import argparse
import json
from pathlib import Path
import subprocess
import sys


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("model", type=Path, help="Path to the .zmodel file")
    parser.add_argument("output", type=Path, help="New directory for PNGs and JSON reports")
    parser.add_argument("--cli", default="zmodel", help="Path to the zmodel CLI executable")
    parser.add_argument("--tile-size", type=int, default=256, help="Contact sheet tile size (64-2048)")
    parser.add_argument("--max-tris", type=int, help="Optional triangle budget passed to zmodel check")
    parser.add_argument("--open", dest="allow_open", action="store_true", help="Allow open boundaries in check")
    args = parser.parse_args()
    if not 64 <= args.tile_size <= 2048:
        parser.error("--tile-size must be between 64 and 2048")

    model = args.model.resolve(strict=True)
    output = args.output.resolve()
    output.mkdir(parents=True, exist_ok=False)
    print(output)

    def run(label, command, *params, allow_check_fail=False):
        cmd = [args.cli, command, str(model), *params]
        result = subprocess.run(cmd, stdout=subprocess.PIPE, stderr=subprocess.PIPE, encoding="utf-8")
        (output / (label + ".json")).write_text(result.stdout, encoding="utf-8")
        ok_codes = (0, 2) if allow_check_fail else (0,)
        if result.returncode not in ok_codes:
            err = (result.stderr or result.stdout)[:1200]
            raise RuntimeError(f"zmodel {command} exited with {result.returncode}: {err}")
        return json.loads(result.stdout)

    run("describe", "describe", "--json")

    check_flags = ["--json"]
    if args.max_tris is not None:
        check_flags.extend(["--max-tris", str(args.max_tris)])
    if args.allow_open:
        check_flags.append("--open")
    check = run("check", "check", *check_flags, allow_check_fail=True)

    summary = check["summary"]
    dimensions = " x ".join(f"{size:.6g}" for size in summary["dimensions"])
    print(f"passed={check['passed']}  estimated_tris={summary['estimated_tris']}  size={dimensions} m")
    for issue in check.get("issues", []):
        locations = issue.get("locations", [])
        where = f" at {locations[0]}" if locations else ""
        print(f"{issue['severity']} {issue['code']}: {issue['message']}{where}")

    # Render both clay and color previews even if check reported issues.
    for mode in ("clay", "color"):
        path = output / (mode + ".png")
        run(
            mode,
            "sheet",
            str(path),
            "--mode",
            mode,
            "--tile-size",
            str(args.tile_size),
            "--no-wireframe",
            "--json",
        )
        if not path.is_file() or not path.stat().st_size:
            raise RuntimeError(f"Missing preview: {path}")

    return 0 if check.get("passed") is True else 2


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (OSError, ValueError, RuntimeError, KeyError) as error:
        sys.exit(f"Review failed: {error}")
