using System;
using System.Collections.Generic;
using System.Text;

namespace ZEngine.Interop
{
    // Thin, safe-ish helpers around the native function table.
    internal static unsafe class Native
    {
        internal static NativeApi Api;

        static readonly Dictionary<string, byte[]> s_cache = new();

        // UTF-8 + NUL, cached (for identifiers such as type and property names).
        internal static byte[] Id(string s)
        {
            if (!s_cache.TryGetValue(s, out byte[]? b))
            {
                b = Encoding.UTF8.GetBytes(s + "\0");
                if (s_cache.Count < 4096) s_cache[s] = b;
            }
            return b;
        }

        static readonly byte[] s_empty = { 0 };
        internal static byte[] Utf8(string s)
        {
            if (s.Length == 0) return s_empty;
            var b = new byte[Encoding.UTF8.GetByteCount(s) + 1];   // one allocation, NUL-terminated (no "s + \0" string first)
            Encoding.UTF8.GetBytes(s, b);
            return b;
        }

        internal static string Read(delegate* unmanaged[Cdecl]<uint, byte*, int, int> fn, uint id)
        {
            byte* buf = stackalloc byte[256];
            int n = fn(id, buf, 256);
            if (n < 256) return Encoding.UTF8.GetString(buf, n);
            byte[] big = new byte[n + 1];
            fixed (byte* p = big) fn(id, p, big.Length);
            return Encoding.UTF8.GetString(big, 0, n);
        }

        internal static int WriteUtf8(string s, byte* buf, int cap)
        {
            int need = Encoding.UTF8.GetByteCount(s);
            if (buf != null && cap > 0)
            {
                int n = Math.Min(need, cap - 1);
                if (n == need) Encoding.UTF8.GetBytes(s, new Span<byte>(buf, n));
                else
                {
                    byte[] tmp = Encoding.UTF8.GetBytes(s);
                    for (int i = 0; i < n; i++) buf[i] = tmp[i];
                }
                buf[n] = 0;
            }
            return need;
        }

        internal static string FromUtf8(byte* p) => p == null ? string.Empty : Marshal_PtrToStringUTF8(p);

        static string Marshal_PtrToStringUTF8(byte* p)
        {
            int len = 0;
            while (p[len] != 0) len++;
            return Encoding.UTF8.GetString(p, len);
        }

        // ---- property helpers --------------------------------------------------
        internal static float GetFloat(uint comp, string name, float def = 0f)
        {
            float v = def;
            fixed (byte* n = Id(name)) Api.PropGetFloat(comp, n, &v);
            return v;
        }
        internal static void SetFloat(uint comp, string name, float v)
        {
            fixed (byte* n = Id(name)) Api.PropSetFloat(comp, n, v);
        }
        internal static int GetInt(uint comp, string name, int def = 0)
        {
            int v = def;
            fixed (byte* n = Id(name)) Api.PropGetInt(comp, n, &v);
            return v;
        }
        internal static void SetInt(uint comp, string name, int v)
        {
            fixed (byte* n = Id(name)) Api.PropSetInt(comp, n, v);
        }
        internal static bool GetBool(uint comp, string name, bool def = false)
        {
            int v = def ? 1 : 0;
            fixed (byte* n = Id(name)) Api.PropGetBool(comp, n, &v);
            return v != 0;
        }
        internal static void SetBool(uint comp, string name, bool v)
        {
            fixed (byte* n = Id(name)) Api.PropSetBool(comp, n, v ? 1 : 0);
        }
        // Engine services by name (see N_EngineCall in the native bridge).
        internal static bool Service(string service, string a1 = "", string a2 = "", float f = 0f)
        {
            fixed (byte* s = Id(service))
            fixed (byte* x = Utf8(a1))
            fixed (byte* y = Utf8(a2)) return Api.EngineCall(s, x, y, f, null, null, 0) != 0;
        }
        internal static float ServiceFloat(string service, string a1 = "", float f = 0f)
        {
            float r = f;
            fixed (byte* s = Id(service))
            fixed (byte* x = Utf8(a1))
            fixed (byte* y = s_empty) Api.EngineCall(s, x, y, f, &r, null, 0);
            return r;
        }
        internal static string ServiceString(string service, string a1 = "", string a2 = "")
        {
            byte* buf = stackalloc byte[1024];
            int n;
            fixed (byte* s = Id(service))
            fixed (byte* x = Utf8(a1))
            fixed (byte* y = Utf8(a2)) n = Api.EngineCall(s, x, y, 0f, null, buf, 1024);
            if (n == 0) return a2;
            int len = 0;
            while (len < 1023 && buf[len] != 0) len++;
            return Encoding.UTF8.GetString(buf, len);
        }

        // Editor commands may mutate assets. Fetch a larger response from the
        // same thread without re-executing the operation on buffer overflow.
        internal static string EditorStringOnce(string service, string a1 = "", string a2 = "")
        {
            const int Capacity = 4096;
            byte* buf = stackalloc byte[Capacity];
            int need;
            fixed (byte* s = Id("editor.once." + service))
            fixed (byte* x = Utf8(a1))
            fixed (byte* y = Utf8(a2))
                need = Api.EngineCall(s, x, y, 0f, null, buf, Capacity);
            if (need <= 0) return "";
            if (need <= Capacity) return Encoding.UTF8.GetString(buf, need - 1);

            byte[] result = GC.AllocateUninitializedArray<byte>(need);
            fixed (byte* s = Id("editor.takeReply"))
            fixed (byte* p = result)
                if (Api.EngineCall(s, null, null, 0f, null, p, need) != need)
                    throw new InvalidOperationException("The pending editor response was lost.");
            return Encoding.UTF8.GetString(result, 0, need - 1);
        }

        // String service whose reply may be long (editor queries). The service must be idempotent: a reply that did
        // not fit is requested again with a larger buffer. Editor services return the reply length + 1.
        [ThreadStatic] static byte[]? s_largeReply;

        internal static string ServiceStringLarge(string service, string a1 = "", string a2 = "")
        {
            byte[] s = Id(service), x = Utf8(a1), y = Utf8(a2);
            byte[] buf = s_largeReply ??= new byte[4096];   // reused between calls (grows to the largest reply)
            while (true)
            {
                int cap = buf.Length;
                buf[0] = 0;   // a reply that writes nothing reads as empty
                int n;
                fixed (byte* ps = s)
                fixed (byte* px = x)
                fixed (byte* py = y)
                fixed (byte* pb = buf) n = Api.EngineCall(ps, px, py, 0f, null, pb, cap);
                if (n == 0) return "";
                if (n <= cap || cap >= (64 << 20)) return Encoding.UTF8.GetString(buf, 0, Array.IndexOf(buf, (byte)0) is int z && z >= 0 ? z : cap);
                buf = s_largeReply = new byte[n + 1];
            }
        }

        // Reads a file from disk, falling back to the engine's mounted game.pak VFS when running from a packed build.
        internal static bool VfsFileExists(string path)
            => System.IO.File.Exists(path) || (Api.EngineCall != null && Service("fs.exists", path));

        internal static string? VfsReadText(string path)
        {
            if (System.IO.File.Exists(path)) return System.IO.File.ReadAllText(path);
            if (Api.EngineCall == null) return null;
            byte[] s = Id("fs.readText"), x = Utf8(path);
            byte[] buf = s_largeReply ??= new byte[4096];
            while (true)
            {
                int cap = buf.Length;
                buf[0] = 0;
                int n;
                fixed (byte* ps = s)
                fixed (byte* px = x)
                fixed (byte* py = s_empty)
                fixed (byte* pb = buf) n = Api.EngineCall(ps, px, py, 0f, null, pb, cap);
                if (n == 0) return null;
                if (n <= cap || cap >= (64 << 20))
                    return Encoding.UTF8.GetString(buf, 0, Array.IndexOf(buf, (byte)0) is int z && z >= 0 ? z : cap);
                buf = s_largeReply = new byte[n + 1];
            }
        }

        internal static byte[]? VfsReadBytes(string path)
        {
            if (System.IO.File.Exists(path)) return System.IO.File.ReadAllBytes(path);
            if (Api.EngineCall == null) return null;
            string b64 = ServiceStringLarge("fs.readBase64", path);
            if (b64.Length == 0) return null;
            return Convert.FromBase64String(b64);
        }

        internal static float3 GetVec3(uint comp, string name)
        {
            float* v = stackalloc float[3];
            v[0] = v[1] = v[2] = 0f;
            fixed (byte* n = Id(name)) Api.PropGetVec3(comp, n, v);
            return new float3(v[0], v[1], v[2]);
        }
        internal static void SetVec3(uint comp, string name, float3 value)
        {
            float* v = stackalloc float[3] { value.x, value.y, value.z };
            fixed (byte* n = Id(name)) Api.PropSetVec3(comp, n, v);
        }
        // Number result of a service taking two string arguments (`fallback` when the service is unknown).
        internal static float ServiceValue(string service, string a1, string a2, float fallback = 0f)
        {
            float r = fallback;
            fixed (byte* s = Id(service))
            fixed (byte* x = Utf8(a1))
            fixed (byte* y = Utf8(a2)) Api.EngineCall(s, x, y, 0f, &r, null, 0);
            return r;
        }

        internal static float2 GetVec2(uint comp, string name)
        {
            float* v = stackalloc float[3];
            v[0] = v[1] = v[2] = 0f;
            fixed (byte* n = Id(name)) Api.PropGetVec3(comp, n, v);
            return new float2(v[0], v[1]);
        }
        internal static void SetVec2(uint comp, string name, float2 value)
        {
            float* v = stackalloc float[3] { value.x, value.y, 0f };
            fixed (byte* n = Id(name)) Api.PropSetVec3(comp, n, v);
        }
        internal static Color GetColor(uint comp, string name)
        {
            float* c = stackalloc float[4];
            c[0] = c[1] = c[2] = c[3] = 1f;
            fixed (byte* n = Id(name)) Api.PropGetColor(comp, n, c);
            return new Color(c[0], c[1], c[2], c[3]);
        }
        internal static void SetColor(uint comp, string name, Color v)
        {
            float* c = stackalloc float[4] { v.r, v.g, v.b, v.a };
            fixed (byte* n = Id(name)) Api.PropSetColor(comp, n, c);
        }
        internal static bool Call(uint comp, string method, string arg = "", float f = 0f)
        {
            fixed (byte* m = Id(method))
            fixed (byte* a = Utf8(arg)) return Api.CompCall(comp, m, a, f, null) != 0;
        }
        internal static float CallFloat(uint comp, string method, string arg = "", float def = 0f)
        {
            float r = def;
            fixed (byte* m = Id(method))
            fixed (byte* a = Utf8(arg)) Api.CompCall(comp, m, a, 0f, &r);
            return r;
        }
        internal static string CallString(uint comp, string method)
        {
            byte* buf = stackalloc byte[256];
            int n;
            fixed (byte* m = Id(method)) n = Api.CompQueryString(comp, m, buf, 256);
            return n <= 0 ? string.Empty : Encoding.UTF8.GetString(buf, Math.Min(n, 255));
        }
        internal static string GetString(uint comp, string name)
        {
            byte* buf = stackalloc byte[512];
            int len;
            fixed (byte* n = Id(name)) len = Api.PropGetString(comp, n, buf, 512);
            if (len < 0) return string.Empty;
            if (len < 512) return Encoding.UTF8.GetString(buf, len);
            byte[] big = new byte[len + 1];
            fixed (byte* p = big)
            fixed (byte* n = Id(name)) Api.PropGetString(comp, n, p, big.Length);
            return Encoding.UTF8.GetString(big, 0, len);
        }
        internal static void SetString(uint comp, string name, string v)
        {
            fixed (byte* n = Id(name))
            fixed (byte* s = Utf8(v)) Api.PropSetString(comp, n, s);
        }
    }
}
