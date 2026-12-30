using System;
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using System.Text;

namespace ZEngine.Interop
{
    // Bound by the native host through hostfxr (UnmanagedCallersOnly). Exchanges the two function tables. In the
    // NativeAOT flavor (ZENGINE_AOT: no Roslyn) the game library exports Initialize as `zengine_initialize`; the web
    // player (ZENGINE_WEB) passes its address to the engine at startup (managed/ZEngine.Web).
    public static unsafe class NativeEntry
    {
        const ulong ExpectedNativeApiSize = 0; // validated against sizeof at runtime
#if ZENGINE_WEB
        const string AotNoCompiler = "a web player has no C# compiler: its scripts are compiled by the editor's build";
#elif ZENGINE_AOT
        const string AotNoCompiler = "a NativeAOT player has no C# compiler: its scripts are compiled into the game library";
#endif

#if ZENGINE_AOT && !ZENGINE_WEB
        [UnmanagedCallersOnly(EntryPoint = "zengine_initialize", CallConvs = new[] { typeof(CallConvCdecl) })]
#else
        [UnmanagedCallersOnly(CallConvs = new[] { typeof(CallConvCdecl) })]
#endif
        public static int Initialize(void* nativeApi, void* managedApi)
        {
            try
            {
                NativeApi* native = (NativeApi*)nativeApi;
                if (native->Size < (ulong)sizeof(NativeApi))
                    return 0;   // native table is older than what this assembly expects
                Native.Api = *native;

                ManagedApi* m = (ManagedApi*)managedApi;
                m->Size = (ulong)sizeof(ManagedApi);
                m->CreateScript = &CreateScript;
                m->ApplyFields = &ApplyFields;
                m->Invoke = &Invoke;
                m->DestroyScript = &DestroyScript;
                m->GetFields = &GetFields;
                m->LoadScripts = &LoadScripts;
                m->UnloadScripts = &UnloadScripts;
                m->CompileScripts = &CompileScripts;
                m->ListScriptTypes = &ListScriptTypes;
                m->DescribeType = &DescribeType;
                m->Shutdown = &Shutdown;
                m->InvokeCollision = &InvokeCollision;
                m->InvokeEvent = &InvokeEvent;
                m->CompileProject = &CompileProject;
                m->TestCommand = &TestCommand;
                m->Call = &Call;
                m->FrameUpdate = &FrameUpdate;
                m->MessageMask = &MessageMask;
                m->AnimationEvent = &AnimationEvent;
                m->EditorTick = &EditorTick;
                m->InvokeBatch = &InvokeBatch;
                m->SyncFrameState = &SyncFrameState;
                m->UitkEvent = &UitkEvent;
                m->UitkListOp = &UitkListOp;
                Time.ResetFrameCache();
                Screen.ResetFrameCache();
                Camera.InvalidateMainCache();
                return 1;
            }
            catch (Exception)
            {
                return 0;
            }
        }

        [UnmanagedCallersOnly(CallConvs = new[] { typeof(CallConvCdecl) })]
        static nint CreateScript(uint goId, uint compId, byte* typeName)
        {
            try { return ScriptHost.CreateScript(goId, compId, Native.FromUtf8(typeName)); }
            catch (Exception e) { Report(e); return 0; }
        }

        [UnmanagedCallersOnly(CallConvs = new[] { typeof(CallConvCdecl) })]
        static void ApplyFields(nint handle, byte* json)
        {
            try { ScriptHost.ApplyFields(handle, Native.FromUtf8(json)); }
            catch (Exception e) { Report(e); }
        }

        [UnmanagedCallersOnly(CallConvs = new[] { typeof(CallConvCdecl) })]
        static int Invoke(nint handle, int message)
        {
            try { return ScriptHost.Invoke(handle, message); }
            catch (Exception e) { Report(e); return 1; }
        }

        [UnmanagedCallersOnly(CallConvs = new[] { typeof(CallConvCdecl) })]
        static int InvokeBatch(nint* handles, int count, int message)
        {
            try { return ScriptHost.InvokeBatch(handles, count, message); }
            catch (Exception e) { Report(e); return 1; }
        }

        [UnmanagedCallersOnly(CallConvs = new[] { typeof(CallConvCdecl) })]
        static void SyncFrameState(float* floats, int* ints)
        {
            if (floats == null || ints == null) return;
            bool active = ints[3] != 0;
            Time.SyncFrame(floats, ints[0], active);
            Screen.SyncFrame(ints[1], ints[2], active);
            if (!active) Camera.InvalidateMainCache();
        }

        [UnmanagedCallersOnly(CallConvs = new[] { typeof(CallConvCdecl) })]
        static int UitkEvent(UitkEventData* data, byte* prevJson, byte* newJson)
        {
            if (data == null) return 0;
            try { return UIElements.UITK.DispatchEventFast(in *data, prevJson, newJson); }
            catch (Exception e) { Report(e); return 0; }
        }

        [UnmanagedCallersOnly(CallConvs = new[] { typeof(CallConvCdecl) })]
        static uint UitkListOp(int op, uint handle, uint item, int index, int* sel, int selLen)
        {
            try { return UIElements.UITK.ListOpFast(op, handle, item, index, sel, selLen); }
            catch (Exception e) { Report(e); return 0; }
        }

        [UnmanagedCallersOnly(CallConvs = new[] { typeof(CallConvCdecl) })]
        static void DestroyScript(nint handle)
        {
            try { ScriptHost.DestroyScript(handle); }
            catch (Exception e) { Report(e); }
        }

        [UnmanagedCallersOnly(CallConvs = new[] { typeof(CallConvCdecl) })]
        static int GetFields(nint handle, byte* buf, int cap)
        {
            try { return Native.WriteUtf8(ScriptHost.GetFieldsJson(handle), buf, cap); }
            catch (Exception e) { Report(e); return 0; }
        }

        [UnmanagedCallersOnly(CallConvs = new[] { typeof(CallConvCdecl) })]
        static int LoadScripts(byte* path)
        {
            try { return ScriptHost.Load(Native.FromUtf8(path)); }
            catch (Exception e) { Report(e); return 0; }
        }

        [UnmanagedCallersOnly(CallConvs = new[] { typeof(CallConvCdecl) })]
        static void UnloadScripts()
        {
            try
            {
                Time.ResetFrameCache();
                Screen.ResetFrameCache();
                Camera.InvalidateMainCache();
                ScriptHost.Unload();
            }
            catch (Exception e) { Report(e); }
        }

        [UnmanagedCallersOnly(CallConvs = new[] { typeof(CallConvCdecl) })]
        static int EditorTick(int flags, byte* reply, int cap)
        {
            try
            {
                Networking.WebRequestPump.Pump();
                string r = ZEngineEditor.EditorHost.Tick((flags & 1) != 0, (flags & 2) != 0, (flags & 4) != 0);
                if (r.Length == 0) return 0;
                s_lastCallReply = r;   // a reply that does not fit is fetched with {"cmd":"fetch"}
                return Native.WriteUtf8(r, reply, cap);
            }
            catch (Exception e) { Report(e); return 0; }
        }

        [UnmanagedCallersOnly(CallConvs = new[] { typeof(CallConvCdecl) })]
        static int MessageMask(nint handle)
        {
            try { return ScriptHost.MessageMask(handle); }
            catch (Exception e) { Report(e); return ~0; }
        }

        [UnmanagedCallersOnly(CallConvs = new[] { typeof(CallConvCdecl) })]
        static int AnimationEvent(uint go, byte* function, byte* str, float f, int i, float time)
        {
            try { return Lifecycle.AnimationEvent(go, Native.FromUtf8(function), Native.FromUtf8(str), f, i, time); }
            catch (Exception e) { Report(e); return 0; }
        }

        [UnmanagedCallersOnly(CallConvs = new[] { typeof(CallConvCdecl) })]
        static void FrameUpdate(int phase, float dt)
        {
            try { Lifecycle.FrameUpdate(phase, dt); }
            catch (Exception e) { Report(e); }
        }

        // Generic host commands (see Scripting/Lifecycle.cs). Same reply protocol as TestCommand: a reply that did not fit
        // is fetched again with {"cmd":"fetch"} (commands are not re-run).
        static string s_lastCallReply = "{}";

        [UnmanagedCallersOnly(CallConvs = new[] { typeof(CallConvCdecl) })]
        static int Call(byte* json, byte* buf, int cap)
        {
            try
            {
                string cmd = Native.FromUtf8(json);
                if (cmd == "{\"cmd\":\"fetch\"}") return Native.WriteUtf8(s_lastCallReply, buf, cap);
                s_lastCallReply = Lifecycle.Call(cmd);
                return Native.WriteUtf8(s_lastCallReply, buf, cap);
            }
            catch (Exception e) { Report(e); return Native.WriteUtf8("{\"error\":\"call failed\"}", buf, cap); }
        }

        // Test runner commands (see Testing/TestRunner.cs). Returns the UTF-8 length of the reply; when it does not fit,
        // the caller fetches the same reply again with {"cmd":"fetch"} and a larger buffer.
        [UnmanagedCallersOnly(CallConvs = new[] { typeof(CallConvCdecl) })]
        static int TestCommand(byte* json, byte* buf, int cap)
        {
            try { return Native.WriteUtf8(Testing.TestRunner.Command(Native.FromUtf8(json)), buf, cap); }
            catch (Exception e) { Report(e); return Native.WriteUtf8("{\"error\":\"" + e.Message.Replace("\"", "'") + "\"}", buf, cap); }
        }

        // options: {"projectRoot": "...", "outDir": "...", "platform": "Editor" | "WindowsStandalone64", "defines": ["A", ...]}
        [UnmanagedCallersOnly(CallConvs = new[] { typeof(CallConvCdecl) })]
        static int CompileProject(byte* optionsJson, byte* diag, int diagCap)
        {
            try
            {
                using var doc = System.Text.Json.JsonDocument.Parse(Native.FromUtf8(optionsJson));
                var root = doc.RootElement;
                string Get(string k) => root.TryGetProperty(k, out var v) ? v.GetString() ?? "" : "";
                var defines = new System.Collections.Generic.List<string>();
                if (root.TryGetProperty("defines", out var d) && d.ValueKind == System.Text.Json.JsonValueKind.Array)
                    foreach (var e in d.EnumerateArray()) defines.Add(e.GetString() ?? "");
                string platform = Get("platform");
                if (platform.Length == 0) platform = AssemblyLayout.EditorPlatform;
#if ZENGINE_AOT
                bool ok = false;
                string diagnostics = AotNoCompiler;
#else
                bool ok = ScriptCompiler.CompileProject(Get("projectRoot"), Get("outDir"), platform, defines, out string diagnostics);
#endif
                Native.WriteUtf8(diagnostics, diag, diagCap);
                return ok ? 1 : 0;
            }
            catch (Exception e)
            {
                Native.WriteUtf8("compiler crashed: " + e, diag, diagCap);
                return 0;
            }
        }

        [UnmanagedCallersOnly(CallConvs = new[] { typeof(CallConvCdecl) })]
        static int CompileScripts(byte* sourceDir, byte* outDll, byte* diag, int diagCap)
        {
            try
            {
#if ZENGINE_AOT
                bool ok = false;
                string diagnostics = AotNoCompiler;
#else
                bool ok = ScriptCompiler.Compile(Native.FromUtf8(sourceDir), Native.FromUtf8(outDll), out string diagnostics);
#endif
                Native.WriteUtf8(diagnostics, diag, diagCap);
                return ok ? 1 : 0;
            }
            catch (Exception e)
            {
                Native.WriteUtf8("compiler crashed: " + e, diag, diagCap);
                return 0;
            }
        }

        [UnmanagedCallersOnly(CallConvs = new[] { typeof(CallConvCdecl) })]
        static int ListScriptTypes(byte* buf, int cap)
        {
            try { return Native.WriteUtf8(ScriptHost.ListTypesJson(), buf, cap); }
            catch (Exception e) { Report(e); return 0; }
        }

        [UnmanagedCallersOnly(CallConvs = new[] { typeof(CallConvCdecl) })]
        static int DescribeType(byte* typeName, byte* buf, int cap)
        {
            try { return Native.WriteUtf8(ScriptHost.DescribeJson(Native.FromUtf8(typeName)), buf, cap); }
            catch (Exception e) { Report(e); return 0; }
        }

        [UnmanagedCallersOnly(CallConvs = new[] { typeof(CallConvCdecl) })]
        static void Shutdown()
        {
            try { ScriptHost.Unload(); }
            catch (Exception) { }
        }

        [UnmanagedCallersOnly(CallConvs = new[] { typeof(CallConvCdecl) })]
        static int InvokeCollision(nint handle, int kind, uint otherGo, float* data)
        {
            try { return ScriptHost.InvokeCollision(handle, kind, otherGo, data); }
            catch (Exception e) { Report(e); return 1; }
        }

        [UnmanagedCallersOnly(CallConvs = new[] { typeof(CallConvCdecl) })]
        static int InvokeEvent(uint comp, int kind, float value)
        {
            try { UI.UIEvents.Dispatch(comp, kind, value); return 1; }
            catch (Exception e) { Report(e); return 0; }
        }

        static void Report(Exception e)
        {
            try { Debug.LogError("Managed exception: " + e); } catch (Exception) { }
        }
    }
}
