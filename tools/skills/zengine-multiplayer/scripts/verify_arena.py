"""Verify Arena with two native clients or a native player and a real browser (--web)."""

import argparse
import base64
from contextlib import ExitStack
from functools import partial
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
import json
import math
import os
from pathlib import Path
import re
import secrets
import socket
import subprocess
import sys
from threading import Thread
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


def browser_client(cleanup, directory, env, channel):
    from playwright.sync_api import sync_playwright

    class Handler(SimpleHTTPRequestHandler):
        def log_message(self, *_):
            pass

    http = cleanup.enter_context(ThreadingHTTPServer(("127.0.0.1", 0), partial(Handler, directory=directory)))
    Thread(target=http.serve_forever, daemon=True).start()
    cleanup.callback(http.shutdown)
    playwright = cleanup.enter_context(sync_playwright())
    browser = playwright.chromium.launch(channel=channel)
    cleanup.callback(browser.close)
    page = browser.new_page(viewport={"width": 640, "height": 360})
    lines = []
    page.on("console", lambda msg: lines.append(msg.text))
    page.on("pageerror", lambda error: lines.append(str(error)))
    # Initialize the origin without putting credentials in a URL or the published files.
    origin = f"http://127.0.0.1:{http.server_port}"
    page.route(origin + "/setup", lambda route: route.fulfill(content_type="text/html", body="<html></html>"))
    page.goto(origin + "/setup")
    settings = {
        "ZENGINE_SAMPLE_WS": f"ws://127.0.0.1:{env['ZENGINE_SAMPLE_WS_PORT']}/",
        "ZENGINE_SAMPLE_KEY": env["ZENGINE_SAMPLE_KEY"],
        "ZENGINE_SAMPLE_AUTO": "1",
    }
    if env.get("ZENGINE_SAMPLE_MODE") == "peer":
        settings["ZENGINE_SAMPLE_MODE"] = "peer"
    page.evaluate("settings => Object.assign(sessionStorage, settings) && true", settings)
    # Keep the network check independent of WebGPU availability in headless browsers.
    page.goto(origin + "/?webgl", wait_until="domcontentloaded")

    def logs():
        page.wait_for_timeout(100)
        return "\n".join(lines)
    return logs


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("project", type=Path, help="New directory for the sample and its logs")
    parser.add_argument("--cli", default="zengine", help="Path to the ZEngine CLI")
    parser.add_argument("--web", action="store_true", help="Build Web and use Playwright for the second client")
    parser.add_argument("--peer-hosted", action="store_true", help="Use matchmaking and a player-hosted simulation")
    parser.add_argument("--channel", help="Playwright Chromium channel, e.g. msedge")
    parser.add_argument("--startup-timeout", type=int, default=300, help="Seconds per player, including the first frame")
    args = parser.parse_args()
    if args.startup_timeout <= 0:
        parser.error("--startup-timeout must be positive")
    project = args.project.absolute()
    project.mkdir(parents=True, exist_ok=False)
    env = os.environ.copy()
    for name in ("ZENGINE_PROJECT", "ZENGINE_SESSION", "ZENGINE_MULTIPLAYER_MODE", "ZENGINE_SAMPLE_MODE",
                 "ZENGINE_SAMPLE_WS", "ZENGINE_SAMPLE_IP", "ZENGINE_SAMPLE_RELAY"):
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
    env.pop("ZENGINE_SAMPLE_WS_PORT", None)
    if args.peer_hosted:
        env["ZENGINE_SAMPLE_MODE"] = "peer"
        with socket.socket() as tcp, socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as udp:
            tcp.bind(("127.0.0.1", 0))
            udp.bind(tcp.getsockname())
            env["ZENGINE_SAMPLE_PORT"] = env["ZENGINE_SAMPLE_WS_PORT"] = str(tcp.getsockname()[1])
    if args.web:
        web_dir = project / "Temp" / "Web"
        run("-p", str(project), "build", "--target", "web", "--out", str(web_dir))
        if not args.peer_hosted:
            with socket.socket() as probe:
                probe.bind(("127.0.0.1", 0))
                env["ZENGINE_SAMPLE_WS_PORT"] = str(probe.getsockname()[1])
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

    roles = ("server", "one") if args.web else ("server", "one", "two")
    sessions = ", ".join(f"{prefix}-{role}" for role in roles)
    print(f"Sessions: {sessions}. Logs: {project / 'Logs'}", flush=True)
    with ExitStack() as cleanup:
        for role in roles:
            flags = ("--server", "--tickrate", "60") if role == "server" else ("--headless", "--size", "640x360")
            # A startup timeout can leave the player running under the requested session name.
            cleanup.callback(stop, role)
            session(role, "--timeout", str(args.startup_timeout), "run", "--remote", "--no-compile", *flags)
        second = browser_client(cleanup, web_dir, env, args.channel) if args.web else lambda: logs("two")
        deadline = time.monotonic() + (args.startup_timeout if args.web else 15)
        while time.monotonic() < deadline:
            clients = [logs("one"), second()]
            authority = logs("server")
            if args.peer_hosted:
                authority = next((log for log in clients if "Arena host peer=" in log), "")
            matches = compare(authority, clients)
            if matches:
                if args.peer_hosted:
                    if args.web and "route=Relay" not in clients[1]:
                        raise RuntimeError("The browser did not use the relay")
                    print("Matched by the coordinator. Authority runs on a player.")
                print(*matches, sep="\n")
                return
            time.sleep(0.25)
        if args.web:
            print(second()[-3000:], file=sys.stderr)
        raise RuntimeError("Missing joins, mutual visibility or matching movement. Check the session logs.")


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, RuntimeError, KeyError) as error:
        sys.exit(f"Arena check failed: {error}")
