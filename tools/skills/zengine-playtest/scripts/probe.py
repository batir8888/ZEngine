"""Capture a ZEngine player before, during and after a held key or mouse click."""

import argparse
import json
from pathlib import Path
import subprocess
import sys
import uuid


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("project", type=Path)
    parser.add_argument("output", type=Path, help="New folder for screenshots and the command log")
    parser.add_argument("--cli", default="zengine")
    parser.add_argument("--scene", help="Assets/...scene (default: first build scene)")
    parser.add_argument("--size", default="1280x720")
    parser.add_argument("--watch", help="Object path present throughout the run")
    parser.add_argument("--frames", type=int, default=15, help="Steps with input held")
    parser.add_argument("--after", type=int, default=5, help="Steps after release")
    action = parser.add_mutually_exclusive_group()
    action.add_argument("--key", help="Key name, e.g. D or Space")
    action.add_argument("--click", type=int, nargs=2, metavar=("X", "Y"), help="Left click in pixels from top left")
    args = parser.parse_args()
    if min(args.frames, args.after) < 1:
        parser.error("step counts must be positive")

    project = args.project.resolve(strict=True)
    if not (project / "ProjectSettings/ProjectSettings.json").is_file():
        parser.error(f"not a ZEngine project: {project}")
    output = args.output.resolve()
    output.mkdir(parents=True, exist_ok=False)
    session = "probe-" + uuid.uuid4().hex[:12]
    print(f"{session}  {output}", flush=True)
    cli = [args.cli, "-p", str(project), "--session", session, "--json"]

    def run(*command):
        result = subprocess.run([*cli, *command], stdout=subprocess.PIPE, encoding="utf-8")
        report = json.loads(result.stdout)
        with (output / "commands.jsonl").open("a", encoding="utf-8") as log:
            log.write(json.dumps({"args": command, "report": report}, ensure_ascii=False) + "\n")
        for warning in report.get("warnings", []):
            print(warning, file=sys.stderr)
        if result.returncode or not report["ok"]:
            raise RuntimeError(f"{command}: {report.get('errors')}")
        return report["data"]

    def capture(label):
        status = run("player", "status")
        if not status["running"] or status["session"] != session or status["playMode"] != "paused":
            raise RuntimeError(f"Unexpected player state: {status}")
        position = ""
        if args.watch:
            obj = run("scene", "get", args.watch, "--component", "Transform", "--game")
            position = obj["component"]["props"]["position"]
        path = output / (label + ".png")
        run("player", "screenshot", str(path))
        if not path.is_file() or not path.stat().st_size:
            raise RuntimeError(f"Missing screenshot: {path}")
        print(f"{label}: frame={status['frame']} time={status['time']:.4f} {position}")

    scene = ["--scene", args.scene] if args.scene else []
    button = []
    if args.key:
        button = ["--key", args.key]
    elif args.click:
        x, y = args.click
        # A synthetic click reaches the game even while the OS cursor is captured.
        locked = run("project", "settings", "get", "defaultCursorLocked")["value"]
        visible = run("project", "settings", "get", "defaultCursorVisible")["value"]
        print(f"Project defaults: defaultCursorLocked={locked} defaultCursorVisible={visible}")
        if locked or not visible:
            print("Check that menu code releases and shows the cursor on entry.", file=sys.stderr)
        print("Headless clicks cannot verify the runtime OS cursor. Test in a focused player window.", file=sys.stderr)
        button = ["--mouse-x", str(x), "--mouse-y", str(y), "--mouse-button", "0"]

    run("run", "--remote", "--headless", "--size", args.size, *scene)
    try:
        run("player", "pause")
        capture("before")
        if button:
            run("player", "input", *button, "--down", "true")
        run("player", "step", str(args.frames))
        capture("during")
        if button:
            run("player", "input", *button, "--down", "false")
        run("player", "step", str(args.after))
        capture("after")
        errors = run("player", "logs", "--level", "error")
        if errors["entries"] or errors.get("truncated"):
            print("Check player errors or incomplete logs in commands.jsonl", file=sys.stderr)
            return 2
        return 0
    finally:
        run("player", "stop")


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (OSError, ValueError, RuntimeError, KeyError) as error:
        sys.exit(f"Probe failed: {error}")
