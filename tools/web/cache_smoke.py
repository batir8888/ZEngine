"""Check the player template's Cache API with a local, no-store server.
Usage: python tools/web/cache_smoke.py firefox [msedge webkit ...] (Playwright).
"""
import collections
import http.server
import json
from pathlib import Path
import struct
import sys
import threading
import tempfile
import zlib

from playwright.sync_api import sync_playwright


template = (Path(__file__).resolve().parents[2] / "rust/crates/zengine-player/web/index.html").read_text(encoding="utf-8")
loader = template[template.index("  const BUILD ="):template.index("  // Whether the page got an integrated")]


def deflate(data):
    compressor = zlib.compressobj(wbits=-15)
    return compressor.compress(data) + compressor.flush()


class Handler(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        path = self.path.split("?")[0]
        build = self.server.build
        if path == "/":
            data = ("<script>" + loader.replace("{{BUILD_VERSION}}", build) + "</script>").encode()
            mime = "text/html"
        elif path == "/game.pak":
            payload = deflate(build.encode())
            index = json.dumps([dict(path="Main.scene", size=len(build), packed=len(payload))]).encode()
            data = b"ZENGPAK2" + struct.pack("<I", len(index)) + index + payload
            mime = "application/octet-stream"
        elif path == "/player.wasm.z":
            data = deflate(bytes.fromhex("0061736d01000000"))
            mime = "application/octet-stream"
        else:
            self.send_error(404)
            return
        self.server.hits[self.path] += 1
        self.send_response(200)
        self.send_header("Content-Type", mime)
        self.send_header("Content-Length", str(len(data)))
        self.send_header("Cache-Control", "no-store")
        self.end_headers()
        self.wfile.write(data)

    def log_message(self, fmt, *args):
        pass


def check(engine, **launch_options):
    with tempfile.TemporaryDirectory() as profile, http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server:
        server.hits = collections.Counter()
        threading.Thread(target=server.serve_forever, daemon=True).start()
        context = engine.launch_persistent_context(profile, **launch_options)
        try:
            page = context.new_page()
            for build in ("a", "a", "b", "b"):
                server.build = build
                page.goto(f"http://127.0.0.1:{server.server_port}/")
                scene = page.evaluate("""async () => {
                    let result;
                    await loadPak("game.pak", () => {}, (name, bytes) => result = new TextDecoder().decode(bytes));
                    await WebAssembly.compileStreaming(fetchWasm("player.wasm"));
                    return result;
                }""")
                assert scene == build, (scene, build)
                page.wait_for_function("""async () => {
                    const keys = await (await store).keys();
                    return keys.length === 2 && keys.every(k => new URL(k.url).searchParams.get("v") === BUILD);
                }""")
                for name in ("game.pak", "player.wasm.z"):
                    assert server.hits[f"/{name}?v={build}"] == 1, server.hits
            print(launch_options.get("channel", engine.name), context.browser.version, "OK", dict(server.hits))
        finally:
            context.close()
            server.shutdown()


if __name__ == "__main__":
    with sync_playwright() as pw:
        for name in sys.argv[1:] or ["firefox"]:
            if name == "msedge":
                check(pw.chromium, channel=name)
            else:
                check(getattr(pw, name))
