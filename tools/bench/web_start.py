"""Measure WebGL linking and a real C# input response on cold and warm starts.

python tools/bench/web_start.py --cli dist/zengine.exe --channel msedge
Use --site with the printed Web directory to repeat a measurement without rebuilding.
"""

import argparse
import json
from functools import partial
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
import subprocess
import tempfile
from threading import Thread

from playwright.sync_api import sync_playwright


BEHAVIOUR = """using ZEngine;
public class InputProbe : MonoBehaviour
{
    bool seen;

    void Update()
    {
        if (seen || !Input.GetKey(KeyCode.Space)) return;
        seen = true;
        transform.localScale = new float3(1, 3, 1);
        Debug.Log("PROBE-SPACE " + Time.frameCount);
    }
}
"""

# Measure in the browser clock. LINK_STATUS includes deferred compilation. Wait for the
# animation callback after a draw, both at startup and after Update processes Space.
PROBE = """
(() => {
    const m = window.probe = { linksMs: [], frames: 0, depth: [], pendingWrites: 0 };
    if (window.Cache) {
        const put = Cache.prototype.put;
        Cache.prototype.put = function(...args) {
            const writing = put.apply(this, args);
            m.pendingWrites++;
            return writing.finally(() => m.pendingWrites--);
        };
    }
    const gl = WebGL2RenderingContext.prototype, starts = new WeakMap();
    function before(proto, name, observe) {
        const original = proto[name];
        proto[name] = function(...args) {
            observe(...args);
            return original.apply(this, args);
        };
    }
    before(gl, 'linkProgram', p => starts.set(p, performance.now()));
    const get = gl.getProgramParameter;
    gl.getProgramParameter = function(p, param) {
        const result = get.call(this, p, param);
        if (param === this.LINK_STATUS && starts.has(p)) {
            m.linksMs.push(Math.round(performance.now() - starts.get(p)));
            starts.delete(p);
        }
        return result;
    };
    let drawn = false;
    for (const name of ['drawArrays', 'drawElements', 'drawArraysInstanced', 'drawElementsInstanced'])
        before(gl, name, () => drawn = true);
    if (window.GPUDevice) {
        before(GPUDevice.prototype, 'createTexture', d => {
            if (d.format.startsWith('depth') && !m.depth.includes(d.format)) m.depth.push(d.format);
        });
        before(GPUCanvasContext.prototype, 'getCurrentTexture', () => drawn = true);
    }
    before(console, 'log', (...args) => {
        if (args.join(' ').includes('PROBE-SPACE')) m.keyMs = performance.now();
    });
    function tick() {
        if (drawn) {
            m.frames++;
            m.firstMs ??= performance.now();
            if (m.keyMs) m.responseMs ??= performance.now();
            drawn = false;
        }
        requestAnimationFrame(tick);
    }
    requestAnimationFrame(tick);
})();
"""

# Exercise the same RHI on a device created without the optional depth feature.
NO_DEPTH32 = """
if (window.GPUAdapter) {
    const request = GPUAdapter.prototype.requestDevice;
    GPUAdapter.prototype.requestDevice = function(d) {
        return request.call(this, { ...d,
            requiredFeatures: d.requiredFeatures.filter(f => f !== 'depth32float-stencil8') });
    };
}
"""


def build(cli):
    root = Path(__file__).resolve().parents[2] / "Temp/WebStart"
    root.mkdir(parents=True, exist_ok=True)
    if not (root / ".gitignore").exists():
        (root / ".gitignore").write_text("*\n", encoding="utf-8")
    project = Path(tempfile.mkdtemp(prefix="run-", dir=root))
    site = project / "Temp/Web"

    def run(*args):
        result = subprocess.run([cli, "--json", *args], stdout=subprocess.PIPE, encoding="utf-8")
        if result.returncode:
            raise RuntimeError(result.stdout or f"CLI exit code {result.returncode}")

    run("project", "new", project, "--empty")
    (project / "Assets/InputProbe.cs").write_text(BEHAVIOUR, encoding="utf-8")
    run("-p", project, "asset", "refresh")
    run("-p", project, "scene", "component", "add", "Cube", "InputProbe")
    run("-p", project, "build", "--target", "web", "--out", site)
    return site


class Handler(SimpleHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_GET(self):
        if self.path == "/favicon.ico":
            self.send_response(204)
            self.end_headers()
            return
        if self.path.startswith("/game.pak") or ".wasm.z" in self.path:
            self.server.downloads.append(self.path.split("?")[0])
        super().do_GET()


def measure(browser, http, api):
    page = browser.new_page(viewport={"width": 640, "height": 360})
    page.set_default_timeout(90000)
    page.add_init_script(PROBE)
    if api == "webgpu-d24":
        page.add_init_script(NO_DEPTH32)
    url = f"http://127.0.0.1:{http.server_port}/" + ("?webgl" if api == "webgl" else "")
    errors = []

    def console(msg):
        if msg.type == "error" or "[error]" in msg.text or "[exception]" in msg.text:
            errors.append(msg.text)

    page.on("console", console)
    page.on("pageerror", lambda e: errors.append(str(e)))
    for run in ("cold", "warm"):
        http.downloads = []
        page.goto(url, wait_until="domcontentloaded")
        for marker in ("firstMs", "responseMs"):
            if marker == "responseMs":
                page.keyboard.down("Space")
            page.wait_for_function(f"probe.{marker} || !!document.querySelector('#status.error')")
            failure = page.locator("#status.error")
            if failure.count():
                raise RuntimeError(failure.inner_text())
        page.keyboard.up("Space")
        data = page.evaluate("probe")
        if errors:
            raise RuntimeError("\n".join(errors))
        if api == "webgl" and not data["linksMs"]:
            raise RuntimeError("No WebGL programs linked")
        if api.startswith("webgpu") and not data["depth"]:
            raise RuntimeError("No WebGPU depth attachment")
        if api == "webgpu-d24" and "depth24plus-stencil8" not in data["depth"]:
            raise RuntimeError("Depth fallback not exercised")
        if run == "warm" and http.downloads:
            data["refetched"] = http.downloads
        print(json.dumps(dict(api=api, run=run, downloads=len(http.downloads), **data)), flush=True)
        if run == "cold":
            # Do not cancel asynchronous Cache API writes by navigating away from the first frame.
            page.wait_for_function("probe.pendingWrites === 0")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    source = parser.add_mutually_exclusive_group(required=True)
    source.add_argument("--cli", type=Path)
    source.add_argument("--site", type=Path)
    parser.add_argument("--channel", default="msedge")
    parser.add_argument("--headed", action="store_true")
    parser.add_argument("--api", choices=["webgl", "webgpu", "webgpu-d24"], default="webgl")
    args = parser.parse_args()
    site = args.site or build(args.cli)
    print(site.resolve(), flush=True)
    with ThreadingHTTPServer(("127.0.0.1", 0), partial(Handler, directory=site)) as http, sync_playwright() as pw:
        Thread(target=http.serve_forever, daemon=True).start()
        try:
            with pw.chromium.launch(channel=args.channel, headless=not args.headed) as browser:
                measure(browser, http, args.api)
        finally:
            http.shutdown()


if __name__ == "__main__":
    main()
