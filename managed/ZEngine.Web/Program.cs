using System.Runtime.InteropServices;
using ZEngine.Interop;

namespace ZEngine.Web
{
    // The .NET entry of the web player. Mono (browser-wasm) runs Main; the engine is linked into the same module
    // (dotnet.native.wasm, the zengine-player library built as a static library): Main starts it with the address of
    // NativeEntry.Initialize, the engine exchanges its function tables through it, schedules its frames with
    // requestAnimationFrame and returns. The runtime stays alive after Main for the frames' calls into C#.
    static unsafe class Program
    {
        [DllImport("libzengine_player")]
        static extern int zengine_web_main(delegate* unmanaged[Cdecl]<void*, void*, int> initialize);

        static int Main() => zengine_web_main(&NativeEntry.Initialize);
    }
}
