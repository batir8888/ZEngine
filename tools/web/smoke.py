#!/usr/bin/env python3
"""Headless browser smoke test for ZEngine web builds (WebGPU and WebGL 2).

Usage:
    python tools/web/smoke.py <web-build-dir> [--modes webgpu,webgl] [--timeout 15] [--out-dir <dir>]

Serves <web-build-dir> over local HTTP, opens it in headless Edge/Chrome for each
requested mode (default: WebGPU `/` and WebGL 2 `/?webgl`), captures a screenshot,
and fails if the browser logs JS/WASM/WebGPU errors or renders a blank frame.
"""

from __future__ import annotations

import argparse
import functools
import http.server
import os
import shutil
import struct
import subprocess
import sys
import tempfile
import threading
import zlib
from pathlib import Path


def find_browser() -> str | None:
    env = os.environ.get("ZENGINE_WEB_BROWSER")
    if env and Path(env).is_file():
        return env
    candidates = [
        shutil.which("msedge"),
        shutil.which("chrome"),
        shutil.which("chromium"),
        shutil.which("google-chrome"),
        r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
        r"C:\Program Files\Microsoft\Edge\Application\msedge.exe",
        r"C:\Program Files\Google\Chrome\Application\chrome.exe",
    ]
    for c in candidates:
        if c and Path(c).is_file():
            return c
    return None


class QuietHandler(http.server.SimpleHTTPRequestHandler):
    def log_message(self, fmt: str, *args) -> None:
        pass


def start_server(root: Path) -> tuple[http.server.ThreadingHTTPServer, int]:
    handler = functools.partial(QuietHandler, directory=str(root))
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), handler)
    port = server.server_address[1]
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    return server, port


def png_is_non_blank(path: Path) -> tuple[bool, int]:
    """Quick PNG check (std-lib only): returns (has_multiple_colors, unique_sample_count)."""
    data = path.read_bytes()
    if not data.startswith(b"\x89PNG\r\n\x1a\n"):
        return False, 0
    pos = 8
    idat = bytearray()
    width = height = 0
    while pos + 8 <= len(data):
        length, kind = struct.unpack(">I4s", data[pos : pos + 8])
        chunk = data[pos + 8 : pos + 8 + length]
        pos += 12 + length
        if kind == b"IHDR":
            width, height = struct.unpack(">II", chunk[:8])
        elif kind == b"IDAT":
            idat.extend(chunk)
        elif kind == b"IEND":
            break
    if width == 0 or height == 0 or not idat:
        return False, 0
    raw = zlib.decompress(bytes(idat))
    # Sample bytes spread across the image; a rendered scene has far more than 2 distinct byte values.
    step = max(1, len(raw) // 4096)
    samples = set(raw[::step])
    return len(samples) > 4, len(samples)


FATAL_MARKERS = (
    "Uncaught ",
    "RuntimeError:",
    "panicked at",
    "WebGPU error",
    "Validation error",
    "Failed to initialize",
)


def run_mode(browser: str, url: str, shot: Path, timeout: int) -> tuple[bool, str]:
    with tempfile.TemporaryDirectory(prefix="zengine-web-profile-") as profile:
        cmd = [
            browser,
            "--headless=new",
            "--no-first-run",
            "--no-default-browser-check",
            f"--user-data-dir={profile}",
            "--window-size=640,360",
            "--enable-unsafe-webgpu",
            "--enable-logging=stderr",
            "--v=0",
            "--virtual-time-budget=6000",
            f"--screenshot={shot}",
            url,
        ]
        try:
            proc = subprocess.run(cmd, capture_output=True, text=True, timeout=timeout)
        except subprocess.TimeoutExpired:
            return False, f"timed out after {timeout}s"

        log = (proc.stderr or "") + "\n" + (proc.stdout or "")
        bad_lines = [
            line.strip()
            for line in log.splitlines()
            if any(m in line for m in FATAL_MARKERS)
        ]
        if proc.returncode != 0:
            return False, f"browser exited with {proc.returncode}\n" + "\n".join(bad_lines[-10:])
        if not shot.is_file():
            return False, "screenshot was not written"
        non_blank, unique = png_is_non_blank(shot)
        if bad_lines:
            return False, "fatal console errors:\n" + "\n".join(bad_lines[:10])
        if not non_blank:
            return False, f"screenshot appears blank (only {unique} distinct byte values)"
        return True, f"ok ({shot.stat().st_size} bytes, {unique} unique sample values)"


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("build_dir", type=Path, help="Folder containing index.html and game.pak")
    parser.add_argument("--modes", default="webgpu,webgl", help="Comma-separated modes: webgpu,webgl")
    parser.add_argument("--timeout", type=int, default=30, help="Per-mode timeout in seconds")
    parser.add_argument("--out-dir", type=Path, default=None, help="Where to save screenshots (optional)")
    args = parser.parse_args()

    if not (args.build_dir / "index.html").is_file():
        print(f"error: {args.build_dir / 'index.html'} not found", file=sys.stderr)
        return 2

    browser = find_browser()
    if not browser:
        print("SKIP: no Edge/Chrome browser found (set ZENGINE_WEB_BROWSER)", file=sys.stderr)
        return 0

    server, port = start_server(args.build_dir)
    modes = [m.strip().lower() for m in args.modes.split(",") if m.strip()]
    tmp_dir = None if args.out_dir else tempfile.TemporaryDirectory(prefix="zengine-web-shots-")
    out_dir = args.out_dir or Path(tmp_dir.name)
    out_dir.mkdir(parents=True, exist_ok=True)

    failed = False
    try:
        for mode in modes:
            query = "?webgl" if mode == "webgl" else ""
            url = f"http://127.0.0.1:{port}/{query}"
            shot = out_dir / f"{mode}.png"
            ok, msg = run_mode(browser, url, shot, args.timeout)
            status = "PASS" if ok else "FAIL"
            print(f"[{status}] {mode}: {msg}")
            if not ok:
                failed = True
    finally:
        server.shutdown()
        if tmp_dir is not None:
            tmp_dir.cleanup()

    return 1 if failed else 0


if __name__ == "__main__":
    raise SystemExit(main())
