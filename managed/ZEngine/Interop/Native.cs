using System;
using System.Collections.Concurrent;
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using System.Text;

namespace ZEngine.Interop
{
    // Thin, safe-ish helpers around the native function table.
    internal static unsafe class Native
    {
        internal static NativeApi Api;

        static readonly ConcurrentDictionary<string, byte[]> s_cache = new(StringComparer.Ordinal);

        // UTF-8 + NUL, cached without lock contention (for identifiers such as type and property names).
        internal static byte[] Id(string s)
        {
            if (s_cache.TryGetValue(s, out byte[]? b)) return b;
            b = Utf8(s);
            s_cache.TryAdd(s, b);
            return b;
        }

        internal static readonly byte[] s_empty = { 0 };
        internal static byte[] Utf8(string s)
        {
            if (string.IsNullOrEmpty(s)) return s_empty;
            var b = new byte[Encoding.UTF8.GetByteCount(s) + 1];   // one allocation, NUL-terminated (no "s + \0" string first)
            Encoding.UTF8.GetBytes(s, b);
            return b;
        }

        // Encodes `s` + NUL terminator into `dst` on the stack without allocating when it fits.
        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        internal static bool TryUtf8(string? s, Span<byte> dst)
        {
            if (string.IsNullOrEmpty(s))
            {
                dst[0] = 0;
                return true;
            }
            if (s.Length * 3 + 1 <= dst.Length)
            {
                int n = Encoding.UTF8.GetBytes(s, dst);
                dst[n] = 0;
                return true;
            }
            int need = Encoding.UTF8.GetByteCount(s);
            if (need < dst.Length)
            {
                Encoding.UTF8.GetBytes(s, dst);
                dst[need] = 0;
                return true;
            }
            return false;
        }

        internal static string Read(delegate* unmanaged[Cdecl]<uint, byte*, int, int> fn, uint id)
        {
            byte* buf = stackalloc byte[256];
            int n = fn(id, buf, 256);
            if (n < 256) return n <= 0 ? string.Empty : Encoding.UTF8.GetString(buf, n);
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

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        static string Marshal_PtrToStringUTF8(byte* p)
        {
            ReadOnlySpan<byte> span = MemoryMarshal.CreateReadOnlySpanFromNullTerminated(p);
            return span.Length == 0 ? string.Empty : Encoding.UTF8.GetString(span);
        }

        // ---- property helpers --------------------------------------------------
        static readonly ConcurrentDictionary<string, int> s_propKeys = new(StringComparer.Ordinal);
        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        internal static int PropKey(string name)
        {
            if (s_propKeys.TryGetValue(name, out int key)) return key;
            return PropKeySlow(name);
        }
        static int PropKeySlow(string name)
        {
            int key;
            byte* stack = stackalloc byte[128];
            if (TryUtf8(name, new Span<byte>(stack, 128))) key = Api.PropKey(stack);
            else fixed (byte* n = Utf8(name)) key = Api.PropKey(n);
            if (key >= 0) s_propKeys.TryAdd(name, key);
            return key;
        }
        internal static float GetFloat(uint comp, string name, float def = 0f)
        {
            float v = def;
            Api.PropGetK(comp, PropKey(name), 0, &v, null, null, 0);
            return v;
        }
        internal static void SetFloat(uint comp, string name, float v)
        {
            Api.PropSetK(comp, PropKey(name), 0, &v, 0, null);
        }
        internal static int GetInt(uint comp, string name, int def = 0)
        {
            int v = def;
            Api.PropGetK(comp, PropKey(name), 1, null, &v, null, 0);
            return v;
        }
        internal static void SetInt(uint comp, string name, int v)
        {
            Api.PropSetK(comp, PropKey(name), 1, null, v, null);
        }
        internal static bool GetBool(uint comp, string name, bool def = false)
        {
            int v = def ? 1 : 0;
            Api.PropGetK(comp, PropKey(name), 2, null, &v, null, 0);
            return v != 0;
        }
        internal static void SetBool(uint comp, string name, bool v)
        {
            Api.PropSetK(comp, PropKey(name), 2, null, v ? 1 : 0, null);
        }
        // Engine services by interned key (falling back to N_EngineCall when unavailable).
        static readonly ConcurrentDictionary<string, int> s_serviceKeys = new(StringComparer.Ordinal);
        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        internal static int ServiceKey(string service)
        {
            if (Api.ServiceKey == null) return -1;
            if (s_serviceKeys.TryGetValue(service, out int key)) return key;
            return ServiceKeySlow(service);
        }
        static int ServiceKeySlow(string service)
        {
            int key;
            byte* stack = stackalloc byte[128];
            if (TryUtf8(service, new Span<byte>(stack, 128))) key = Api.ServiceKey(stack);
            else fixed (byte* s = Utf8(service)) key = Api.ServiceKey(s);
            if (key >= 0) s_serviceKeys.TryAdd(service, key);
            return key;
        }
        static int CallService(string service, byte* x, byte* y, float f, float* r, byte* buf, int cap)
        {
            if (Api.ServiceK != null)
            {
                int key = ServiceKey(service);
                if (key >= 0) return Api.ServiceK(key, x, y, f, r, buf, cap);
            }
            fixed (byte* s = Id(service)) return Api.EngineCall(s, x, y, f, r, buf, cap);
        }
        internal static float ServiceKeyFloat(int key, string a1, string a2, float f = 0f)
        {
            if (key < 0 || Api.ServiceK == null) return 0f;
            float r = f;
            byte* sx = stackalloc byte[256];
            byte* sy = stackalloc byte[128];
            if (TryUtf8(a1, new Span<byte>(sx, 256)) && TryUtf8(a2, new Span<byte>(sy, 128)))
            {
                Api.ServiceK(key, sx, sy, f, &r, null, 0);
                return r;
            }
            fixed (byte* x = Utf8(a1))
            fixed (byte* y = Utf8(a2)) Api.ServiceK(key, x, y, f, &r, null, 0);
            return r;
        }
        // The block is already UTF-8. Pass it straight to the synchronous service.
        internal static void SetPropertyBlock(uint id, ReadOnlySpan<byte> block)
        {
            if (block.IsEmpty || block[^1] != 0) throw new ArgumentException("Expected terminated JSON", nameof(block));
            byte* key = stackalloc byte[11];
            id.TryFormat(new Span<byte>(key, 10), out int n, provider: System.Globalization.CultureInfo.InvariantCulture);
            key[n] = 0;
            fixed (byte* data = block) CallService("render.setBlock", key, data, 0, null, null, 0);
        }

        internal static bool Service(string service, string a1 = "", string a2 = "", float f = 0f)
        {
            byte* sx = stackalloc byte[256];
            byte* sy = stackalloc byte[256];
            if (TryUtf8(a1, new Span<byte>(sx, 256)) && TryUtf8(a2, new Span<byte>(sy, 256)))
                return CallService(service, sx, sy, f, null, null, 0) != 0;
            fixed (byte* x = Utf8(a1))
            fixed (byte* y = Utf8(a2)) return CallService(service, x, y, f, null, null, 0) != 0;
        }
        internal static float ServiceFloat(string service, string a1 = "", float f = 0f)
        {
            float r = f;
            byte* sx = stackalloc byte[256];
            if (TryUtf8(a1, new Span<byte>(sx, 256)))
            {
                byte zero = 0;
                CallService(service, sx, &zero, f, &r, null, 0);
                return r;
            }
            fixed (byte* x = Utf8(a1))
            fixed (byte* y = s_empty) CallService(service, x, y, f, &r, null, 0);
            return r;
        }
        internal static string ServiceString(string service, string a1 = "", string a2 = "")
        {
            byte* buf = stackalloc byte[1024];
            byte* sx = stackalloc byte[256];
            byte* sy = stackalloc byte[256];
            int n;
            if (TryUtf8(a1, new Span<byte>(sx, 256)) && TryUtf8(a2, new Span<byte>(sy, 256)))
                n = CallService(service, sx, sy, 0f, null, buf, 1024);
            else
                fixed (byte* x = Utf8(a1))
                fixed (byte* y = Utf8(a2)) n = CallService(service, x, y, 0f, null, buf, 1024);
            if (n == 0) return a2;
            int len = new ReadOnlySpan<byte>(buf, 1023).IndexOf((byte)0);
            if (len < 0) len = 1023;
            return len == 0 ? string.Empty : Encoding.UTF8.GetString(buf, len);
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
            int key = Api.ServiceK != null ? ServiceKey(service) : -1;
            byte[]? s = key < 0 ? Id(service) : null;
            byte* sx = stackalloc byte[256];
            byte* sy = stackalloc byte[256];
            bool sxOk = TryUtf8(a1, new Span<byte>(sx, 256));
            bool syOk = TryUtf8(a2, new Span<byte>(sy, 256));
            byte[]? hx = sxOk ? null : Utf8(a1);
            byte[]? hy = syOk ? null : Utf8(a2);
            byte[] buf = s_largeReply ??= new byte[4096];   // reused between calls (grows to the largest reply)
            while (true)
            {
                int cap = buf.Length;
                buf[0] = 0;   // a reply that writes nothing reads as empty
                int n;
                fixed (byte* fhx = hx)
                fixed (byte* fhy = hy)
                fixed (byte* pb = buf)
                {
                    byte* px = sxOk ? sx : fhx;
                    byte* py = syOk ? sy : fhy;
                    if (key >= 0) n = Api.ServiceK(key, px, py, 0f, null, pb, cap);
                    else fixed (byte* ps = s) n = Api.EngineCall(ps, px, py, 0f, null, pb, cap);
                }
                if (n == 0) return "";
                if (n <= cap || cap >= (64 << 20))
                {
                    int z = buf.AsSpan(0, cap).IndexOf((byte)0);
                    int len = z >= 0 ? z : cap;
                    return len == 0 ? "" : Encoding.UTF8.GetString(buf, 0, len);
                }
                buf = s_largeReply = new byte[n + 1];
            }
        }

        // Reads a file from disk, falling back to the engine's mounted game.pak VFS when running from a packed build.
        internal static bool VfsFileExists(string path)
            => System.IO.File.Exists(path) || ((Api.ServiceK != null || Api.EngineCall != null) && Service("fs.exists", path));

        internal static string? VfsReadText(string path)
        {
            if (System.IO.File.Exists(path)) return System.IO.File.ReadAllText(path);
            if (Api.ServiceK == null && Api.EngineCall == null) return null;
            int key = Api.ServiceK != null ? ServiceKey("fs.readText") : -1;
            byte[]? s = key < 0 ? Id("fs.readText") : null;
            byte* sx = stackalloc byte[512];
            bool sxOk = TryUtf8(path, new Span<byte>(sx, 512));
            byte[]? hx = sxOk ? null : Utf8(path);
            byte[] buf = s_largeReply ??= new byte[4096];
            byte zero = 0;
            while (true)
            {
                int cap = buf.Length;
                buf[0] = 0;
                int n;
                fixed (byte* fhx = hx)
                fixed (byte* pb = buf)
                {
                    byte* px = sxOk ? sx : fhx;
                    if (key >= 0) n = Api.ServiceK(key, px, &zero, 0f, null, pb, cap);
                    else fixed (byte* ps = s) n = Api.EngineCall(ps, px, &zero, 0f, null, pb, cap);
                }
                if (n == 0) return null;
                if (n <= cap || cap >= (64 << 20))
                {
                    int z = buf.AsSpan(0, cap).IndexOf((byte)0);
                    int len = z >= 0 ? z : cap;
                    return len == 0 ? "" : Encoding.UTF8.GetString(buf, 0, len);
                }
                buf = s_largeReply = new byte[n + 1];
            }
        }

        internal static byte[]? VfsReadBytes(string path)
        {
            if (System.IO.File.Exists(path)) return System.IO.File.ReadAllBytes(path);
            if (Api.BinaryOp != null)
            {
                byte[] scratch = s_largeReply ??= new byte[4096];
                byte* sx = stackalloc byte[512];
                int len;
                if (TryUtf8(path, new Span<byte>(sx, 512)))
                {
                    fixed (byte* pb = scratch)
                        len = Api.BinaryOp(0, sx, null, null, 0, pb, scratch.Length);
                }
                else
                {
                    fixed (byte* px = Utf8(path))
                    fixed (byte* pb = scratch)
                        len = Api.BinaryOp(0, px, null, null, 0, pb, scratch.Length);
                }
                if (len < 0) return null;
                if (len == 0) return Array.Empty<byte>();
                byte[] result = GC.AllocateUninitializedArray<byte>(len);
                if (len <= scratch.Length)
                {
                    Buffer.BlockCopy(scratch, 0, result, 0, len);
                }
                else
                {
                    fixed (byte* dst = result)
                    {
                        if (Api.BinaryOp(10, null, null, null, 0, dst, len) != len)
                            return null;
                    }
                }
                return result;
            }
            if (Api.ServiceK == null && Api.EngineCall == null) return null;
            string b64 = ServiceStringLarge("fs.readBase64", path);
            if (b64.Length == 0) return null;
            return Convert.FromBase64String(b64);
        }

        internal static float3 GetVec3(uint comp, string name)
        {
            float* v = stackalloc float[3];
            v[0] = v[1] = v[2] = 0f;
            Api.PropGetK(comp, PropKey(name), 3, v, null, null, 0);
            return new float3(v[0], v[1], v[2]);
        }
        internal static void SetVec3(uint comp, string name, float3 value)
        {
            float* v = stackalloc float[3] { value.x, value.y, value.z };
            Api.PropSetK(comp, PropKey(name), 3, v, 0, null);
        }
        // Number result of a service taking two string arguments (`fallback` when the service is unknown).
        internal static float ServiceValue(string service, string a1, string a2, float fallback = 0f)
        {
            float r = fallback;
            byte* sx = stackalloc byte[256];
            byte* sy = stackalloc byte[256];
            if (TryUtf8(a1, new Span<byte>(sx, 256)) && TryUtf8(a2, new Span<byte>(sy, 256)))
            {
                CallService(service, sx, sy, 0f, &r, null, 0);
                return r;
            }
            fixed (byte* x = Utf8(a1))
            fixed (byte* y = Utf8(a2)) CallService(service, x, y, 0f, &r, null, 0);
            return r;
        }

        internal static float2 GetVec2(uint comp, string name)
        {
            float* v = stackalloc float[3];
            v[0] = v[1] = v[2] = 0f;
            Api.PropGetK(comp, PropKey(name), 3, v, null, null, 0);
            return new float2(v[0], v[1]);
        }
        internal static void SetVec2(uint comp, string name, float2 value)
        {
            float* v = stackalloc float[3] { value.x, value.y, 0f };
            Api.PropSetK(comp, PropKey(name), 3, v, 0, null);
        }
        internal static Color GetColor(uint comp, string name)
        {
            float* c = stackalloc float[4];
            c[0] = c[1] = c[2] = c[3] = 1f;
            Api.PropGetK(comp, PropKey(name), 4, c, null, null, 0);
            return new Color(c[0], c[1], c[2], c[3]);
        }
        internal static void SetColor(uint comp, string name, Color v)
        {
            float* c = stackalloc float[4] { v.r, v.g, v.b, v.a };
            Api.PropSetK(comp, PropKey(name), 4, c, 0, null);
        }
        internal static bool Call(uint comp, string method, string arg = "", float f = 0f)
        {
            byte* sa = stackalloc byte[256];
            if (TryUtf8(arg, new Span<byte>(sa, 256)))
            {
                fixed (byte* m = Id(method)) return Api.CompCall(comp, m, sa, f, null) != 0;
            }
            fixed (byte* m = Id(method))
            fixed (byte* a = Utf8(arg)) return Api.CompCall(comp, m, a, f, null) != 0;
        }
        internal static float CallFloat(uint comp, string method, string arg = "", float def = 0f)
        {
            float r = def;
            byte* sa = stackalloc byte[256];
            if (TryUtf8(arg, new Span<byte>(sa, 256)))
            {
                fixed (byte* m = Id(method)) Api.CompCall(comp, m, sa, 0f, &r);
                return r;
            }
            fixed (byte* m = Id(method))
            fixed (byte* a = Utf8(arg)) Api.CompCall(comp, m, a, 0f, &r);
            return r;
        }
        internal static string CallString(uint comp, string method)
        {
            byte* buf = stackalloc byte[256];
            int n;
            byte* sm = stackalloc byte[128];
            if (TryUtf8(method, new Span<byte>(sm, 128))) n = Api.CompQueryString(comp, sm, buf, 256);
            else fixed (byte* m = Utf8(method)) n = Api.CompQueryString(comp, m, buf, 256);
            return n <= 0 ? string.Empty : Encoding.UTF8.GetString(buf, Math.Min(n, 255));
        }
        internal static string GetString(uint comp, string name)
        {
            int key = PropKey(name);
            byte* buf = stackalloc byte[512];
            int len = Api.PropGetK(comp, key, 5, null, null, buf, 512);
            if (len < 0) return string.Empty;
            if (len < 512) return len == 0 ? string.Empty : Encoding.UTF8.GetString(buf, len);
            byte[] big = new byte[len + 1];
            fixed (byte* p = big) Api.PropGetK(comp, key, 5, null, null, p, big.Length);
            return Encoding.UTF8.GetString(big, 0, len);
        }
        internal static void SetString(uint comp, string name, string v)
        {
            int key = PropKey(name);
            byte* sv = stackalloc byte[256];
            if (TryUtf8(v, new Span<byte>(sv, 256)))
            {
                Api.PropSetK(comp, key, 5, null, 0, sv);
                return;
            }
            fixed (byte* s = Utf8(v)) Api.PropSetK(comp, key, 5, null, 0, s);
        }
    }
}
