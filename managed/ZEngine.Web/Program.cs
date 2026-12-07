using System.Runtime.InteropServices;
using ZEngine.Interop;

namespace ZEngine.Web
{
    // The .NET entry of the web player. Mono (browser-wasm) runs Main; the engine is linked into the same module
    // (dotnet.native.wasm, the zengine-player library built as a static library). Main only hands over the address of
    // NativeEntry.Initialize and returns: in multithreaded .NET WASM, Main runs on a background worker where DOM,
    // canvas, WebGPU/WebGL and requestAnimationFrame are unavailable. The page then invokes `_zengine_web_start` on
    // the browser's main thread, which starts the engine, exchanges the function tables and schedules the frame loop.
    static unsafe class Program
    {
        [DllImport("libzengine_player")]
        static extern void zengine_web_register(delegate* unmanaged[Cdecl]<void*, void*, int> initialize);

        static int Main()
        {
            zengine_web_register(&NativeEntry.Initialize);
            return 0;
        }
    }
}
