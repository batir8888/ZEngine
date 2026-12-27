"""Create a fresh Arena project and verify two native clients against a dedicated server."""

import argparse
import base64
from contextlib import ExitStack
import json
import math
import os
from pathlib import Path
import re
import secrets
import socket
import subprocess
import sys
import time


def samples(log, side):
    pattern = rf"Arena {side} peer=(\d+) ack=(\d+) x=([-+0-9.eE]+)"
    return {(peer, int(ack)): float(x) for peer, ack, x in re.findall(pattern, log)}


def compare(server, clients):
    """Wait for both joins, reciprocal visibility and movement at matching input ticks."""
    peers = [re.search(r"Arena local peer=(\d+)", log) for log in clients]
    if not all(peers):
        return None
    ids = [match[1] for match in peers]
    if len(set(ids)) != 2 or set(ids) != set(re.findall(r"Arena joined peer=(\d+)", server)):
        return None
    authority = samples(server, "server")
    result = []
    for peer, other, log in zip(ids, reversed(ids), clients):
        if other not in re.findall(r"Arena remote peer=(\d+)", log):
            return None
        local = samples(log, "client")
        common = sorted(key for key in local.keys() & authority.keys() if key[0] == peer)
        for key in common:
            if not math.isclose(local[key], authority[key], abs_tol=1e-5):
                raise RuntimeError(f"peer={peer} ack={key[1]} client={local[key]} server={authority[key]}")
        if len({local[key] for key in common}) < 2:
            return None
        last = common[-1]
        result.append(f"peer={peer} saw={other} matched={len(common)} ack={last[1]} x={local[last]}")
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("project", type=Path, help="New directory for the sample and its logs")
    parser.add_argument("--cli", default="zengine", help="Path to the ZEngine CLI")
    parser.add_argument("--startup-timeout", type=int, default=300, help="Seconds per player, including the first frame")
    args = parser.parse_args()
    if args.startup_timeout <= 0:
        parser.error("--startup-timeout must be positive")
    project = args.project.absolute()
    project.mkdir(parents=True, exist_ok=False)
    env = os.environ.copy()
    for name in ("ZENGINE_PROJECT", "ZENGINE_SESSION"):
        env.pop(name, None)

    def run(*command):
        proc = subprocess.run([args.cli, "--json", *command], env=env, stdout=subprocess.PIPE,
                              encoding="utf-8", check=False)
        report = json.loads(proc.stdout)
        if proc.returncode or not report["ok"]:
            raise RuntimeError(f"{command}: {report.get('errors')}")
        return report["data"]

    run("project", "new", str(project), "--multiplayer")
    for role, opposite in (("Server", "Client"), ("Client", "Server")):
        build = run("-p", str(project), "scripts", "compile", "--" + role.lower(), "--strict")
        dlls = {p.name for p in Path(build["output"]).glob("*.dll")}
        if not {"Arena.Shared.dll", f"Arena.{role}.dll"} <= dlls or f"Arena.{opposite}.dll" in dlls:
            raise RuntimeError(f"Wrong assemblies for {role}: {sorted(dlls)}")

    # Keep the sample key out of command lines and logs. Let the OS choose a free loopback port.
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as probe:
        probe.bind(("127.0.0.1", 0))
        env["ZENGINE_SAMPLE_PORT"] = str(probe.getsockname()[1])
    env["ZENGINE_SAMPLE_KEY"] = base64.b64encode(secrets.token_bytes(32)).decode("ascii")
    env["ZENGINE_SAMPLE_AUTO"] = "1"
    prefix = "arena-" + secrets.token_hex(4)

    def session(role, *command):
        return run("-p", str(project), "--session", f"{prefix}-{role}", *command)

    def stop(role):
        if session(role, "player", "status").get("running"):
            session(role, "player", "stop")

    def logs(role):
        data = session(role, "player", "logs")
        if data.get("source") != "game" or data.get("truncated"):
            raise RuntimeError(f"{role}: no complete live log")
        for entry in data["entries"]:
            if entry["level"] in ("error", "exception"):
                raise RuntimeError(f"{role}: {entry['message']}")
        return "\n".join(entry["message"] for entry in data["entries"])

    print(f"Sessions: {prefix}-server, {prefix}-one, {prefix}-two. Logs: {project / 'Logs'}", flush=True)
    with ExitStack() as cleanup:
        for role in ("server", "one", "two"):
            flags = ("--server", "--tickrate", "60") if role == "server" else ("--headless", "--size", "640x360")
            # A startup timeout can leave the player running under the requested session name.
            cleanup.callback(stop, role)
            session(role, "--timeout", str(args.startup_timeout), "run", "--remote", "--no-compile", *flags)
        deadline = time.monotonic() + 15
        while time.monotonic() < deadline:
            matches = compare(logs("server"), [logs("one"), logs("two")])
            if matches:
                print(*matches, sep="\n")
                return
            time.sleep(0.25)
        raise RuntimeError("Missing joins, mutual visibility or matching movement. Check the three session logs.")


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, RuntimeError, KeyError) as error:
        sys.exit(f"Arena check failed: {error}")
