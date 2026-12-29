using System;
using System.Collections.Generic;
using System.Text;
using ZEngine.Interop;

namespace ZEngine
{
    // ------------------------------------------------------------------ attributes
    [AttributeUsage(AttributeTargets.Field | AttributeTargets.Property)]
    public sealed class SerializeFieldAttribute : Attribute { }

    [AttributeUsage(AttributeTargets.Field)]
    public sealed class HideInInspectorAttribute : Attribute { }

    // Base of field attributes that a PropertyDrawer can draw ([CustomPropertyDrawer(typeof(MyAttribute))]).
    [AttributeUsage(AttributeTargets.Field, Inherited = true, AllowMultiple = false)]
    public abstract class PropertyAttribute : Attribute
    {
        public int order { get; set; }
    }

    [AttributeUsage(AttributeTargets.Field)]
    public sealed class RangeAttribute : PropertyAttribute
    {
        public readonly float min, max;
        public RangeAttribute(float min, float max) { this.min = min; this.max = max; }
    }

    [AttributeUsage(AttributeTargets.Field)]
    public sealed class HeaderAttribute : PropertyAttribute
    {
        public readonly string header;
        public HeaderAttribute(string header) { this.header = header; }
    }

    [AttributeUsage(AttributeTargets.Field)]
    public sealed class TooltipAttribute : PropertyAttribute
    {
        public readonly string tooltip;
        public TooltipAttribute(string tooltip) { this.tooltip = tooltip; }
    }

    // Extra vertical space before the field in the Inspector.
    [AttributeUsage(AttributeTargets.Field, AllowMultiple = true)]
    public sealed class SpaceAttribute : PropertyAttribute
    {
        public readonly float height;
        public SpaceAttribute() { height = 8f; }
        public SpaceAttribute(float height) { this.height = height; }
    }

    // Clamps an int/float field to a minimum value in the Inspector.
    [AttributeUsage(AttributeTargets.Field)]
    public sealed class MinAttribute : PropertyAttribute
    {
        public readonly float min;
        public MinAttribute(float min) { this.min = min; }
    }

    // Multi-line text box for a string field.
    [AttributeUsage(AttributeTargets.Field)]
    public sealed class MultilineAttribute : PropertyAttribute
    {
        public readonly int lines;
        public MultilineAttribute() { lines = 3; }
        public MultilineAttribute(int lines) { this.lines = lines; }
    }

    // Resizable text area for a string field.
    [AttributeUsage(AttributeTargets.Field)]
    public sealed class TextAreaAttribute : PropertyAttribute
    {
        public readonly int minLines, maxLines;
        public TextAreaAttribute() { minLines = 3; maxLines = 3; }
        public TextAreaAttribute(int minLines, int maxLines) { this.minLines = minLines; this.maxLines = maxLines; }
    }

    [AttributeUsage(AttributeTargets.Class, AllowMultiple = true)]
    public sealed class RequireComponentAttribute : Attribute
    {
        public readonly Type[] types;
        public RequireComponentAttribute(params Type[] types) { this.types = types; }
    }

    [AttributeUsage(AttributeTargets.Class)]
    public sealed class DisallowMultipleComponentAttribute : Attribute { }

    // ------------------------------------------------------------------ Time
    public static unsafe class Time
    {
        internal static bool s_frameSyncActive;
        static float s_time, s_deltaTime, s_fixedDeltaTime, s_unscaledDeltaTime, s_unscaledTime, s_fixedTime, s_timeScale = 1f, s_captureDeltaTime;
        internal static int s_frameCount;

        internal static void SyncFrame(float* floats, int frameCount, bool active)
        {
            s_time = floats[0];
            s_deltaTime = floats[1];
            s_fixedDeltaTime = floats[2];
            s_unscaledDeltaTime = floats[3];
            s_unscaledTime = floats[4];
            s_fixedTime = floats[5];
            s_timeScale = floats[6];
            s_captureDeltaTime = floats[7];
            s_frameCount = frameCount;
            s_frameSyncActive = active;
        }

        internal static void ResetFrameCache()
        {
            s_frameSyncActive = false;
            s_timeScale = 1f;
            s_captureDeltaTime = 0f;
            s_frameCount = 0;
        }

        public static float time => s_frameSyncActive ? s_time : Native.Api.TimeTime();
        public static float deltaTime => s_frameSyncActive ? s_deltaTime : Native.Api.TimeDeltaTime();
        public static float fixedDeltaTime => s_frameSyncActive ? s_fixedDeltaTime : Native.Api.TimeFixedDeltaTime();
        public static int frameCount => s_frameSyncActive ? s_frameCount : Native.Api.TimeFrameCount();
        // Frame time without the time scale.
        public static float unscaledDeltaTime => s_frameSyncActive ? s_unscaledDeltaTime : Native.Api.TimeExtra(0, 0f);
        public static float timeScale
        {
            get => s_frameSyncActive ? s_timeScale : Native.Api.TimeGetScale();
            set
            {
                float clamped = MathF.Max(0f, value);
                s_timeScale = clamped;
                Native.Api.TimeSetScale(clamped);
            }
        }
        // Time of the last fixed step (it advances by fixedDeltaTime per FixedUpdate).
        public static float fixedTime => s_frameSyncActive ? s_fixedTime : Native.Api.TimeExtra(2, 0f);
        public static float fixedUnscaledDeltaTime => fixedDeltaTime;
        // Real seconds since play started, ignoring the time scale and pauses.
        public static float unscaledTime => s_frameSyncActive ? s_unscaledTime : Native.Api.TimeExtra(1, 0f);
        public static float timeSinceLevelLoad => time;
        public static float smoothDeltaTime => deltaTime;
        public static double timeAsDouble => time;
        // Recording: > 0 makes every frame advance by exactly this many seconds, however long it really took (frame
        // captures at a steady rate). 0 = real time. Reset when play mode ends.
        public static float captureDeltaTime
        {
            get => s_frameSyncActive ? s_captureDeltaTime : Native.Api.TimeExtra(3, 0f);
            set
            {
                float clamped = float.IsFinite(value) ? MathF.Max(0f, value) : 0f;
                s_captureDeltaTime = clamped;
                Native.Api.TimeExtra(4, clamped);
            }
        }
        // captureDeltaTime as frames per second (0 = off).
        public static int captureFramerate
        {
            get { float d = captureDeltaTime; return d > 0f ? (int)Math.Round(1.0 / d) : 0; }
            set => captureDeltaTime = value > 0 ? 1f / value : 0f;
        }

        static readonly long s_startStamp = System.Diagnostics.Stopwatch.GetTimestamp();
        // (a browser page has no process: web players count from the first use)
        static readonly double s_startOffset = OperatingSystem.IsBrowser()
            ? 0.0
            : (DateTime.Now - System.Diagnostics.Process.GetCurrentProcess().StartTime).TotalSeconds;
        // Real seconds since the process started.
        public static float realtimeSinceStartup
            => (float)(s_startOffset + (double)(System.Diagnostics.Stopwatch.GetTimestamp() - s_startStamp) / System.Diagnostics.Stopwatch.Frequency);
    }

    // ------------------------------------------------------------------ Debug
    public static unsafe class Debug
    {
        static readonly object s_testLog = new();

        // Levels: 0 log, 1 warning, 2 error, 3 exception. Messages carry the script call stack (first line = message).
        static void Write(int level, string msg)
        {
            if (Testing.TestRunner.Active)
                lock (s_testLog) Testing.TestRunner.OnLog(level, msg);   // test output and LogAssert (jobs log from worker threads)
            fixed (byte* p = Native.Utf8(msg)) Native.Api.Log(level, p);
        }

        static void WriteWithStack(int level, string msg)
        {
            string trace = CallerStack(1);   // engine frames (Log*, this method; possibly inlined) are filtered out
            Write(level, trace.Length > 0 ? msg + "\n" + trace : msg);
        }

        // "Type.Method() (at Assets/Scripts/File.cs:12)" per frame; engine-internal frames are left out.
        internal static string FormatStack(System.Diagnostics.StackTrace st)
        {
            var sb = new StringBuilder();
            foreach (System.Diagnostics.StackFrame f in st.GetFrames())
                if (FormatFrame(f) is string line) sb.Append(line).Append('\n');
            return sb.ToString().TrimEnd();
        }

        static string? FormatFrame(System.Diagnostics.StackFrame f)
        {
            System.Reflection.MethodBase? m = f.GetMethod();
            if (m == null) return null;
            Type? t = m.DeclaringType;
            if (t != null && t.Assembly == typeof(Debug).Assembly) return null;   // ZEngine.dll internals
            if (t != null && (t.Namespace?.StartsWith("System", StringComparison.Ordinal) ?? false)) return null;
            string typeName = t == null ? "" : (t.FullName ?? t.Name).Replace('+', '.') + ".";
            string? file = f.GetFileName();
            return string.IsNullOrEmpty(file) ? typeName + m.Name + " ()"
                                              : typeName + m.Name + " () (at " + file.Replace('\\', '/') + ":" + f.GetFileLineNumber() + ")";
        }

        // The caller's stack, formatted like FormatStack. Reading file and line from the symbols is the expensive
        // part of a stack trace, so each call site (method, IL offset) is formatted once: later logs from the same
        // place take a cheap trace without file information and reuse the lines.
        static readonly Dictionary<(nint, int), string?> s_frameLines = new();
        [ThreadStatic] static StringBuilder? t_stack;

        internal static void ClearStackCache() { lock (s_frameLines) s_frameLines.Clear(); }   // scripts reloaded

        static string CallerStack(int skip)
        {
            var st = new System.Diagnostics.StackTrace(skip, false);
            System.Diagnostics.StackTrace? full = null;
            StringBuilder sb = t_stack ??= new StringBuilder();
            sb.Clear();
            int n = st.FrameCount;
            for (int i = 0; i < n; i++)
            {
                System.Diagnostics.StackFrame? f = st.GetFrame(i);
                System.Reflection.MethodBase? m = f?.GetMethod();
                if (f == null || m == null) continue;
                (nint, int) key;
                try { key = (m.MethodHandle.Value, f.GetILOffset()); }
                catch (InvalidOperationException) { key = (0, 0); }   // dynamic methods have no handle
                string? line = null;
                bool found = false;
                if (key.Item1 != 0) lock (s_frameLines) found = s_frameLines.TryGetValue(key, out line);
                if (!found)
                {
                    // Taken here, right below the cheap trace: the frames line up one to one.
                    full ??= new System.Diagnostics.StackTrace(skip, true);
                    line = FormatFrame(full.FrameCount == n ? full.GetFrame(i)! : f);
                    if (key.Item1 != 0) lock (s_frameLines) s_frameLines[key] = line;
                }
                if (line != null) sb.Append(line).Append('\n');
            }
            while (sb.Length > 0 && sb[sb.Length - 1] == '\n') sb.Length--;
            return sb.ToString();
        }

        internal static void ReportException(Exception e)
        {
            Exception ex = e is System.Reflection.TargetInvocationException tie && tie.InnerException != null ? tie.InnerException : e;
            string trace = FormatStack(new System.Diagnostics.StackTrace(ex, true));
            Write(3, $"{ex.GetType().Name}: {ex.Message}" + (trace.Length > 0 ? "\n" + trace : ""));
        }

        public static void Log(object? message) => WriteWithStack(0, message?.ToString() ?? "null");
        public static void LogWarning(object? message) => WriteWithStack(1, message?.ToString() ?? "null");
        public static void LogError(object? message) => WriteWithStack(2, message?.ToString() ?? "null");
        public static void LogException(Exception e) => ReportException(e);
        public static void LogFormat(string format, params object?[] args) => WriteWithStack(0, string.Format(format, args));
        public static void LogWarningFormat(string format, params object?[] args) => WriteWithStack(1, string.Format(format, args));
        public static void LogErrorFormat(string format, params object?[] args) => WriteWithStack(2, string.Format(format, args));
        public static void Assert(bool condition, string? message = null)
        {
            if (!condition) WriteWithStack(2, "Assertion failed" + (message != null ? ": " + message : ""));
        }

        // Lines are drawn in the editor's Scene and Game views for `duration` seconds (0 = one frame).
        public static void DrawLine(float3 start, float3 end, Color? color = null, float duration = 0f)
        {
            Color c = color ?? Color.white;
            float* a = stackalloc float[3] { start.x, start.y, start.z };
            float* b = stackalloc float[3] { end.x, end.y, end.z };
            float* col = stackalloc float[4] { c.r, c.g, c.b, c.a };
            Native.Api.DebugDrawLine(a, b, col, duration);
        }

        public static void DrawRay(float3 start, float3 dir, Color? color = null, float duration = 0f)
            => DrawLine(start, start + dir, color, duration);
    }

    // ------------------------------------------------------------------ Application
    public static unsafe class Application
    {
        public static bool isPlaying => (Native.Api.AppFlags() & 1) != 0;
        // True in dedicated server builds and batch runs (no window, graphics or audio).
        public static bool isBatchMode => (Native.Api.AppFlags() & 4) != 0;
        public static bool isEditor => (Native.Api.AppFlags() & 2) != 0;
        public static void Quit() => Native.Api.Quit();

        // Frame cap (<= 0 = uncapped; vertical sync may still limit the rate).
        public static unsafe int targetFrameRate
        {
            get => Native.Api.RuntimeStateOp(0, 0);
            set => Native.Api.RuntimeStateOp(1, value);
        }

        public static string dataPath => Native.ServiceString("app.dataPath");
        public static string persistentDataPath => Native.ServiceString("app.persistentDataPath");
        public static string productName => Native.ServiceString("app.productName");
        public static string companyName => Native.ServiceString("app.companyName");
        public static string version => Native.ServiceString("app.version");
    }

    public static class QualitySettings
    {
        // 0 = off, anything else = vertical sync on.
        public static unsafe int vSyncCount
        {
            get => Native.Api.RuntimeStateOp(2, 0);
            set => Native.Api.RuntimeStateOp(3, value);
        }

        // Anti-aliasing of the cameras that leave it to the project (Camera.antiAliasing = Default).
        public static unsafe AntiAliasingMode antiAliasing
        {
            get => (AntiAliasingMode)Native.Api.RuntimeStateOp(4, 0);
            set => Native.Api.RuntimeStateOp(5, (int)value);
        }

        // Mipmap streaming of textures imported with Streaming Mipmaps (Project Settings > Texture Streaming): the GPU
        // holds the mip levels their objects need, within the budget of all texture memory (megabytes), dropping at
        // most streamingMipmapsMaxLevelReduction levels of a texture.
        public static bool streamingMipmapsActive
        {
            get => Native.ServiceFloat("quality.getStreaming", "active") != 0f;
            set => Native.Service("quality.setStreaming", "active", "", value ? 1f : 0f);
        }
        public static float streamingMipmapsMemoryBudget
        {
            get => Native.ServiceFloat("quality.getStreaming", "budget", 512f);
            set => Native.Service("quality.setStreaming", "budget", "", value);
        }
        public static int streamingMipmapsMaxLevelReduction
        {
            get => (int)Native.ServiceFloat("quality.getStreaming", "maxReduction", 2f);
            set => Native.Service("quality.setStreaming", "maxReduction", "", value);
        }

        public static int count => (int)Native.ServiceFloat("quality.count", "", 4f);

        public static string[] names
        {
            get
            {
                int n = Math.Max(0, count);
                var result = new string[n];
                for (int i = 0; i < n; i++)
                    result[i] = Native.ServiceString("quality.getName", i.ToString(), "");
                return result;
            }
        }

        public static int GetQualityLevel() => (int)Native.ServiceFloat("quality.getLevel", "", 2f);
        public static void SetQualityLevel(int index) => Native.Service("quality.setLevel", "", "", index);

        public static float shadowDistance
        {
            get => Native.ServiceFloat("quality.getShadowDistance", "", 150f);
            set => Native.Service("quality.setShadowDistance", "", "", value);
        }

        public static int shadowCascades
        {
            get => (int)Native.ServiceFloat("quality.getShadowCascades", "", 4f);
            set => Native.Service("quality.setShadowCascades", "", "", value);
        }

        public static int shadowResolution
        {
            get => (int)Native.ServiceFloat("quality.getShadowResolution", "", 2048f);
            set => Native.Service("quality.setShadowResolution", "", "", value);
        }

        public static float lodBias
        {
            get => Native.ServiceFloat("quality.getLodBias", "", 1f);
            set => Native.Service("quality.setLodBias", "", "", value);
        }

        public static int anisotropicFiltering
        {
            get => (int)Native.ServiceFloat("quality.getAnisotropicFiltering", "", 8f);
            set => Native.Service("quality.setAnisotropicFiltering", "", "", value);
        }
    }

    // Screenshots of the game view.
    public static class ScreenCapture
    {
        // Writes the next rendered game frame (UI included) to a PNG file once the frame is drawn. A relative path is
        // taken from the project folder in the editor and from the working directory in a player. superSize above 1
        // is not supported (a warning; the capture is 1x). A dedicated server renders nothing and writes no file.
        public static void CaptureScreenshot(string filename, int superSize = 1)
        {
            if (string.IsNullOrEmpty(filename)) throw new ArgumentException("filename is empty", nameof(filename));
            Native.Service("screen.capture", filename, "", superSize);
        }
    }

    public enum FullScreenMode
    {
        ExclusiveFullScreen = 0,
        FullScreenWindow = 1,
        MaximizedWindow = 2,
        Windowed = 3
    }

    public struct Resolution : IEquatable<Resolution>
    {
        public int width;
        public int height;
        public int refreshRate;

        public Resolution(int width, int height, int refreshRate = 60)
        {
            this.width = width;
            this.height = height;
            this.refreshRate = refreshRate;
        }

        public bool Equals(Resolution other)
            => width == other.width && height == other.height && refreshRate == other.refreshRate;
        public override bool Equals(object? obj) => obj is Resolution other && Equals(other);
        public override int GetHashCode() => HashCode.Combine(width, height, refreshRate);
        public static bool operator ==(Resolution a, Resolution b) => a.Equals(b);
        public static bool operator !=(Resolution a, Resolution b) => !a.Equals(b);
        public override string ToString() => $"{width} x {height} @ {refreshRate}Hz";
    }

    public static unsafe class Screen
    {
        static bool s_frameSyncActive;
        static int s_width, s_height;

        internal static void SyncFrame(int w, int h, bool active)
        {
            s_width = w;
            s_height = h;
            s_frameSyncActive = active;
        }

        internal static void ResetFrameCache() => s_frameSyncActive = false;

        public static int width
        {
            get
            {
                if (s_frameSyncActive) return s_width;
                int* wh = stackalloc int[2];
                Native.Api.ScreenSize(wh);
                return wh[0];
            }
        }
        public static int height
        {
            get
            {
                if (s_frameSyncActive) return s_height;
                int* wh = stackalloc int[2];
                Native.Api.ScreenSize(wh);
                return wh[1];
            }
        }

        public static Rect safeArea
        {
            get
            {
                if (s_frameSyncActive) return new Rect(0f, 0f, Math.Max(0, s_width), Math.Max(0, s_height));
                if (Native.Api.BinaryOp != null)
                {
                    float* r = stackalloc float[4];
                    if (Native.Api.BinaryOp(14, null, null, null, 0, (byte*)r, 16) != 0)
                        return new Rect(r[0], r[1], r[2], r[3]);
                }
                return new Rect(0f, 0f, width, height);
            }
        }

        // Takes effect in standalone players (the editor's Game view ignores it).
        public static unsafe bool fullScreen
        {
            get => Native.Api.RuntimeStateOp(6, 0) != 0;
            set => Native.Api.RuntimeStateOp(7, value ? 1 : 0);
        }

        public static unsafe FullScreenMode fullScreenMode
        {
            get => (FullScreenMode)Math.Clamp(Native.Api.RuntimeStateOp(8, 0), 0, 3);
            set => Native.Api.RuntimeStateOp(9, (int)value);
        }

        public static Resolution currentResolution
        {
            get
            {
                string s = Native.ServiceString("screen.currentResolution");
                if (TryParseResolution(s, out Resolution res)) return res;
                return new Resolution(Math.Max(1, width), Math.Max(1, height), 60);
            }
        }

        public static Resolution[] resolutions
        {
            get
            {
                string s = Native.ServiceString("screen.resolutions");
                if (string.IsNullOrEmpty(s)) return new[] { currentResolution };
                string[] parts = s.Split(';', StringSplitOptions.RemoveEmptyEntries);
                var list = new List<Resolution>(parts.Length);
                foreach (string part in parts)
                {
                    if (TryParseResolution(part, out Resolution res)) list.Add(res);
                }
                return list.Count > 0 ? list.ToArray() : new[] { currentResolution };
            }
        }

        public static void SetResolution(int width, int height, bool fullscreen)
            => SetResolution(width, height, fullscreen ? FullScreenMode.FullScreenWindow : FullScreenMode.Windowed, 0);

        public static void SetResolution(int width, int height, bool fullscreen, int preferredRefreshRate)
            => SetResolution(width, height, fullscreen ? FullScreenMode.FullScreenWindow : FullScreenMode.Windowed, preferredRefreshRate);

        public static void SetResolution(int width, int height, FullScreenMode fullscreenMode, int preferredRefreshRate = 0)
        {
            string kh = string.Create(System.Globalization.CultureInfo.InvariantCulture, $"{height} {Math.Max(0, preferredRefreshRate)}");
            string mv = ((int)fullscreenMode).ToString(System.Globalization.CultureInfo.InvariantCulture);
            Native.Service("screen.setResolutionMode", kh, mv, width);
        }

        private static bool TryParseResolution(string s, out Resolution res)
        {
            res = default;
            if (string.IsNullOrEmpty(s)) return false;
            int x = s.IndexOf('x');
            if (x <= 0) return false;
            int at = s.IndexOf('@', x + 1);
            ReadOnlySpan<char> span = s.AsSpan();
            ReadOnlySpan<char> wPart = span[..x];
            ReadOnlySpan<char> hPart = at > x ? span[(x + 1)..at] : span[(x + 1)..];
            ReadOnlySpan<char> hzPart = at > x ? span[(at + 1)..] : ReadOnlySpan<char>.Empty;
            if (!int.TryParse(wPart, System.Globalization.NumberStyles.Integer, System.Globalization.CultureInfo.InvariantCulture, out int w) ||
                !int.TryParse(hPart, System.Globalization.NumberStyles.Integer, System.Globalization.CultureInfo.InvariantCulture, out int h))
            {
                return false;
            }
            int hz = 60;
            if (!hzPart.IsEmpty)
            {
                int.TryParse(hzPart, System.Globalization.NumberStyles.Integer, System.Globalization.CultureInfo.InvariantCulture, out hz);
            }
            res = new Resolution(w, h, Math.Max(1, hz));
            return true;
        }
    }

    public enum CursorLockMode { None = 0, Locked = 1, Confined = 2 }
    public enum CursorMode { Auto = 0, ForceSoftware = 1 }

    public static class Cursor
    {
        public static unsafe bool visible
        {
            get => Native.Api.RuntimeStateOp(10, 0) != 0;
            set => Native.Api.RuntimeStateOp(11, value ? 1 : 0);
        }
        public static unsafe CursorLockMode lockState
        {
            get => (CursorLockMode)Native.Api.RuntimeStateOp(12, 0);
            set => Native.Api.RuntimeStateOp(13, (int)value);
        }
        public static void SetCursor(Texture2D? texture, float2 hotspot, CursorMode cursorMode = CursorMode.Auto)
        {
            string texRef = texture?.reference ?? "";
            string hs = string.Create(System.Globalization.CultureInfo.InvariantCulture, $"{hotspot.x} {hotspot.y}");
            Native.Service("cursor.setCursor", texRef, hs, (int)cursorMode);
        }
    }

    // Key/value storage that survives between runs (stored per company/product in the user's profile).
    public static class PlayerPrefs
    {
        public static bool HasKey(string key) => Native.ServiceFloat("prefs.has", key) != 0f;
        public static float GetFloat(string key, float defaultValue = 0f) => Native.ServiceFloat("prefs.getFloat", key, defaultValue);
        public static int GetInt(string key, int defaultValue = 0) => (int)Native.ServiceFloat("prefs.getFloat", key, defaultValue);
        public static string GetString(string key, string defaultValue = "") => Native.ServiceString("prefs.getString", key, defaultValue);
        public static void SetFloat(string key, float value) => Native.Service("prefs.setFloat", key, "", value);
        public static void SetInt(string key, int value) => Native.Service("prefs.setFloat", key, "", value);
        public static void SetString(string key, string value) => Native.Service("prefs.setString", key, value);
        public static void DeleteKey(string key) => Native.Service("prefs.delete", key);
        public static void DeleteAll() => Native.Service("prefs.deleteAll");
        public static void Save() => Native.Service("prefs.save");
    }

    public enum LoadSceneMode { Single = 0, Additive = 1 }

    public struct Scene
    {
        public int handle;
        public string name;
        public string path;
        public int buildIndex;   // position in Build Settings, -1 when the scene is not part of the build
        public bool isLoaded => handle > 0 && SceneManager.HasLoadedHandle(handle);
        public bool IsValid() => handle > 0 || !string.IsNullOrEmpty(path);
    }

    public static unsafe class SceneManager
    {
        internal static string ReadSceneStr(int op, int index = 0)
        {
            byte* buf = stackalloc byte[256];
            int n = Native.Api.SceneOp(op, index, null, buf, 256);
            if (n <= 0) return string.Empty;
            if (n < 256) return System.Text.Encoding.UTF8.GetString(buf, n);
            byte[] big = new byte[n + 1];
            fixed (byte* p = big) Native.Api.SceneOp(op, index, null, p, big.Length);
            return System.Text.Encoding.UTF8.GetString(big, 0, n);
        }

        internal static int IndexOfPath(string path)
        {
            fixed (byte* p = Native.Utf8(path ?? "")) return Native.Api.SceneOp(4, 0, p, null, 0);
        }
        internal static bool HasLoadedHandle(int handle) => Native.Api.SceneOp(14, handle, null, null, 0) != 0;
        internal static void RequestEndOfFrame() => Native.Api.SceneOp(15, 0, null, null, 0);
        internal static int PendingCount() => Native.Api.SceneOp(5, 0, null, null, 0);

        // Number of enabled scenes in Build Settings.
        public static int sceneCountInBuildSettings => Native.Api.SceneOp(0, 0, null, null, 0);
        // Number of currently loaded scenes in runtime.
        public static int sceneCount => Math.Max(1, Native.Api.SceneOp(1, 0, null, null, 0));

        public static Scene GetSceneAt(int index)
        {
            int count = Native.Api.SceneOp(1, 0, null, null, 0);
            if (index < 0 || index >= count) return default;
            string path = ReadSceneStr(9, index);
            string name = ReadSceneStr(10, index);
            int handle = Native.Api.SceneOp(11, index, null, null, 0);
            return new Scene
            {
                handle = handle,
                name = name,
                path = path,
                buildIndex = string.IsNullOrEmpty(path) ? -1 : IndexOfPath(path),
            };
        }

        public static Scene GetActiveScene()
        {
            int activeHandle = Native.Api.SceneOp(2, 0, null, null, 0);
            int count = Native.Api.SceneOp(1, 0, null, null, 0);
            for (int i = 0; i < count; i++)
            {
                Scene s = GetSceneAt(i);
                if (s.handle == activeHandle) return s;
            }
            string path = ReadSceneStr(12);
            return new Scene
            {
                handle = activeHandle,
                name = ReadSceneStr(13),
                path = path,
                buildIndex = IndexOfPath(path),
            };
        }

        public static bool SetActiveScene(Scene scene) =>
            scene.handle > 0 && Native.Api.SceneOp(3, scene.handle, null, null, 0) != 0;

        // Scene at a Build Settings index (path of the scene file).
        public static string GetScenePathByBuildIndex(int buildIndex) => ReadSceneStr(8, buildIndex);

        public static void LoadScene(int buildIndex) => LoadScene(buildIndex, LoadSceneMode.Single);
        public static void LoadScene(int buildIndex, LoadSceneMode mode)
        {
            string p = GetScenePathByBuildIndex(buildIndex);
            if (string.IsNullOrEmpty(p)) { Debug.LogError($"Scene with build index {buildIndex} is not in Build Settings"); return; }
            TryLoadScene(p, mode);
        }

        // Accepts a project-relative path or a bare scene name (matched against the build scenes first).
        public static void LoadScene(string nameOrPath) => TryLoadScene(nameOrPath, LoadSceneMode.Single);
        public static void LoadScene(string nameOrPath, LoadSceneMode mode) => TryLoadScene(nameOrPath, mode);

        public static void LoadScene(SceneReference scene) => LoadScene(scene, LoadSceneMode.Single);
        public static void LoadScene(SceneReference scene, LoadSceneMode mode)
        {
            if (scene == null || !scene.IsValid) { Debug.LogError("LoadScene: the SceneReference is empty or its scene no longer exists"); return; }
            TryLoadScene(scene.path, mode);
        }

        // Like LoadScene, but reports whether the scene file was found and the load was requested.
        public static bool TryLoadScene(string nameOrPath) => TryLoadScene(nameOrPath, LoadSceneMode.Single);
        public static bool TryLoadScene(string nameOrPath, LoadSceneMode mode)
        {
            string? p = ResolvePath(nameOrPath);
            if (p == null) { Debug.LogError($"LoadScene: scene '{nameOrPath}' was not found"); return false; }
            if (mode == LoadSceneMode.Additive) { fixed (byte* s = Native.Utf8(p)) Native.Api.SceneOp(6, 0, s, null, 0); }
            else fixed (byte* s = Native.Utf8(p)) Native.Api.SceneLoad(s);
            return true;
        }

        // The load itself happens at the end of the frame; isDone becomes true once the scene is loaded.
        public static SceneLoadOperation LoadSceneAsync(string nameOrPath) => LoadSceneAsync(nameOrPath, LoadSceneMode.Single);
        public static SceneLoadOperation LoadSceneAsync(string nameOrPath, LoadSceneMode mode) => new SceneLoadOperation(TryLoadScene(nameOrPath, mode) ? ResolvePath(nameOrPath) : null);
        public static SceneLoadOperation LoadSceneAsync(int buildIndex) => LoadSceneAsync(buildIndex, LoadSceneMode.Single);
        public static SceneLoadOperation LoadSceneAsync(int buildIndex, LoadSceneMode mode) => LoadSceneAsync(GetScenePathByBuildIndex(buildIndex), mode);
        public static SceneLoadOperation LoadSceneAsync(SceneReference scene) => LoadSceneAsync(scene, LoadSceneMode.Single);
        public static SceneLoadOperation LoadSceneAsync(SceneReference scene, LoadSceneMode mode) => LoadSceneAsync(scene?.path ?? "", mode);

        public static SceneLoadOperation UnloadSceneAsync(Scene scene)
        {
            if (!scene.isLoaded) return new SceneLoadOperation(null);
            fixed (byte* s = Native.Utf8(scene.handle.ToString(System.Globalization.CultureInfo.InvariantCulture)))
                Native.Api.SceneOp(7, 0, s, null, 0);
            return new SceneLoadOperation(scene.path, scene.handle);
        }
        public static SceneLoadOperation UnloadSceneAsync(string sceneNameOrPath)
        {
            string? resolved = ResolvePath(sceneNameOrPath);
            Scene found = !string.IsNullOrEmpty(resolved) ? GetSceneByPath(resolved!) : GetSceneByName(sceneNameOrPath);
            if (!found.isLoaded) return new SceneLoadOperation(null);
            fixed (byte* s = Native.Utf8(found.handle.ToString(System.Globalization.CultureInfo.InvariantCulture)))
                Native.Api.SceneOp(7, 0, s, null, 0);
            return new SceneLoadOperation(found.path, found.handle);
        }
        public static SceneLoadOperation UnloadSceneAsync(int sceneBuildIndex)
        {
            string p = GetScenePathByBuildIndex(sceneBuildIndex);
            return string.IsNullOrEmpty(p) ? new SceneLoadOperation(null) : UnloadSceneAsync(p);
        }

        // The scene by file name or path among loaded scenes.
        public static Scene GetSceneByName(string name)
        {
            int count = Native.Api.SceneOp(1, 0, null, null, 0);
            for (int i = 0; i < count; i++)
            {
                Scene s = GetSceneAt(i);
                if (s.IsValid() && s.name.Equals(name, StringComparison.OrdinalIgnoreCase)) return s;
            }
            return default;
        }
        public static Scene GetSceneByPath(string path)
        {
            string target = Normalize(path);
            int count = Native.Api.SceneOp(1, 0, null, null, 0);
            for (int i = 0; i < count; i++)
            {
                Scene s = GetSceneAt(i);
                if (s.IsValid() && Normalize(s.path) == target) return s;
            }
            return default;
        }
        public static Scene GetSceneByBuildIndex(int buildIndex)
        {
            string p = GetScenePathByBuildIndex(buildIndex);
            return string.IsNullOrEmpty(p) ? default : new Scene { name = System.IO.Path.GetFileNameWithoutExtension(p), path = p, buildIndex = buildIndex };
        }

        internal static bool HasLoadedPath(string path)
        {
            string target = Normalize(path);
            int count = Native.Api.SceneOp(1, 0, null, null, 0);
            for (int i = 0; i < count; i++)
            {
                if (Normalize(GetSceneAt(i).path) == target) return true;
            }
            return false;
        }

        internal static string Normalize(string p) => (p ?? "").Replace('\\', '/').ToLowerInvariant();

        // Project-relative scene path for a name or path, or null when no such scene exists.
        internal static string? ResolvePath(string nameOrPath)
        {
            if (string.IsNullOrWhiteSpace(nameOrPath)) return null;
            string wanted = nameOrPath.Replace('\\', '/');
            if (!wanted.EndsWith(".scene", StringComparison.OrdinalIgnoreCase)) wanted += ".scene";
            bool bare = !wanted.Contains('/');
            // Scenes of the build win: by exact path, or by file name for a bare name.
            for (int i = 0; i < sceneCountInBuildSettings; i++)
            {
                string p = GetScenePathByBuildIndex(i);
                if (string.IsNullOrEmpty(p)) continue;
                if (Normalize(p) == Normalize(wanted)) return p;
                if (bare && System.IO.Path.GetFileName(p).Equals(wanted, StringComparison.OrdinalIgnoreCase)) return p;
            }
            string candidate = bare ? "Assets/Scenes/" + wanted : wanted;
            return Native.ServiceString("asset.refFromPath", candidate).Length > 0 ? candidate : null;
        }

        public static event Action<Scene, LoadSceneMode>? sceneLoaded;
        public static event Action<Scene, Scene>? activeSceneChanged;
        public static event Action<Scene>? sceneUnloaded;

        static Scene MakeScene(string name, string path, int handle)
            => new()
            {
                name = name,
                path = path,
                handle = handle,
                buildIndex = string.IsNullOrEmpty(path) ? -1 : IndexOfPath(path),
            };

        internal static void OnSceneLoaded(string name, string path, int handle, int mode)
        {
            try { sceneLoaded?.Invoke(MakeScene(name, path, handle), (LoadSceneMode)mode); }
            catch (Exception e) { Debug.ReportException(e); }
        }

        internal static void OnActiveSceneChanged(string oldName, string oldPath, int oldHandle, string newName, string newPath, int newHandle)
        {
            try { activeSceneChanged?.Invoke(MakeScene(oldName, oldPath, oldHandle), MakeScene(newName, newPath, newHandle)); }
            catch (Exception e) { Debug.ReportException(e); }
        }

        internal static void OnSceneUnloaded(string name, string path, int handle)
        {
            try { sceneUnloaded?.Invoke(MakeScene(name, path, handle)); }
            catch (Exception e) { Debug.ReportException(e); }
        }

        internal static void ResetEvents()
        {
            sceneLoaded = null;
            activeSceneChanged = null;
            sceneUnloaded = null;
        }
    }

    public class SceneLoadOperation
    {
        readonly string? _path;
        readonly int _unloadHandle;
        internal SceneLoadOperation(string? path, int unloadHandle = 0) { _path = path; _unloadHandle = unloadHandle; }
        // False when the scene was not found (the load/unload was never requested).
        public bool isValid => _path != null;
        public bool isDone
        {
            get
            {
                if (_path == null) return true;
                if (_unloadHandle > 0) return !SceneManager.HasLoadedHandle(_unloadHandle);
                return SceneManager.HasLoadedPath(_path) && SceneManager.PendingCount() == 0;
            }
        }
        public float progress => isDone ? 1f : 0f;
    }

    // Reference to a scene asset by GUID: it survives renaming and moving the scene file.
    // Use it as a serialized script field and assign a scene to it in the Inspector.
    [Serializable]
    public sealed class SceneReference
    {
        internal readonly string guid;
        internal SceneReference(string guid) { this.guid = guid ?? ""; }

        // Project-relative scene path, empty when the scene no longer exists.
        public string path => string.IsNullOrEmpty(guid) ? "" : Native.ServiceString("asset.pathFromRef", guid);
        public string name => System.IO.Path.GetFileNameWithoutExtension(path);
        public bool IsValid => path.Length > 0;
        // Position in Build Settings, -1 when the scene is not part of the build.
        public int buildIndex => IsValid ? SceneManager.IndexOfPath(path) : -1;
        public static implicit operator string(SceneReference r) => r?.path ?? "";
        public override string ToString() => path;
    }

    // ------------------------------------------------------------------ Input
    // Values are Win32 virtual-key codes.
    public enum KeyCode
    {
        None = 0, Backspace = 8, Tab = 9, Return = 13, Escape = 27, Space = 32,
        PageUp = 33, PageDown = 34, End = 35, Home = 36,
        LeftArrow = 37, UpArrow = 38, RightArrow = 39, DownArrow = 40,
        Insert = 45, Delete = 46,
        Alpha0 = 48, Alpha1, Alpha2, Alpha3, Alpha4, Alpha5, Alpha6, Alpha7, Alpha8, Alpha9,
        A = 65, B, C, D, E, F, G, H, I, J, K, L, M, N, O, P, Q, R, S, T, U, V, W, X, Y, Z,
        Keypad0 = 96, Keypad1, Keypad2, Keypad3, Keypad4, Keypad5, Keypad6, Keypad7, Keypad8, Keypad9,
        F1 = 112, F2, F3, F4, F5, F6, F7, F8, F9, F10, F11, F12,
        LeftShift = 16, RightShift = 16, LeftControl = 17, RightControl = 17, LeftAlt = 18, RightAlt = 18,
        // Gamepad: A, B, X, Y, LB, RB, Back, Start, left stick, right stick, d-pad up/down/left/right.
        JoystickButton0 = 330, JoystickButton1, JoystickButton2, JoystickButton3, JoystickButton4, JoystickButton5,
        JoystickButton6, JoystickButton7, JoystickButton8, JoystickButton9, JoystickButton10, JoystickButton11,
        JoystickButton12, JoystickButton13,
    }

    public enum GamepadButton { A = 0, B, X, Y, LeftShoulder, RightShoulder, Back, Start, LeftStick, RightStick, DPadUp, DPadDown, DPadLeft, DPadRight }

    public enum GamepadType
    {
        Unknown = 0,
        Xbox = 1,
        DualShock = 2,
        DualSense = 3,
        Switch = 4,
        Generic = 5,
    }

    // First connected gamepad (XInput / DualShock / DualSense / Switch / generic).
    public static unsafe class Gamepad
    {
        public static bool isConnected => Native.Api.GamepadConnected() != 0;
        public static float2 leftStick => new(Native.Api.GamepadAxis(0), Native.Api.GamepadAxis(1));
        public static float2 rightStick => new(Native.Api.GamepadAxis(2), Native.Api.GamepadAxis(3));
        public static float leftTrigger => Native.Api.GamepadAxis(4);
        public static float rightTrigger => Native.Api.GamepadAxis(5);
        public static bool GetButton(GamepadButton b) => Native.Api.GamepadButton((int)b) != 0;

        static (GamepadType kind, int vendor, int product) ReadIds()
        {
            if (Native.Api.BinaryOp != null)
            {
                int* hdr = stackalloc int[3];
                if (Native.Api.BinaryOp(17, null, null, null, 0, (byte*)hdr, 12) >= 0)
                    return ((GamepadType)hdr[0], hdr[1], hdr[2]);
            }
            var info = ReadInfo();
            return (info.kind, info.vendor, info.product);
        }

        static (GamepadType kind, int vendor, int product, string name) ReadInfo()
        {
            if (Native.Api.BinaryOp != null)
            {
                byte* buf = stackalloc byte[268];
                int n = Native.Api.BinaryOp(17, null, null, null, 0, buf, 268);
                if (n >= 0)
                {
                    int* hdr = (int*)buf;
                    int copyLen = Math.Min(n, 256);
                    string nm = copyLen > 0 ? Encoding.UTF8.GetString(buf + 12, copyLen) : "";
                    return ((GamepadType)hdr[0], hdr[1], hdr[2], nm);
                }
            }
            string raw = Native.ServiceString("input.gamepadInfo");
            if (string.IsNullOrEmpty(raw)) return (GamepadType.Unknown, 0, 0, "");
            var parts = raw.Split('|', 4);
            int k = parts.Length > 0 && int.TryParse(parts[0], out int kv) ? kv : 0;
            int vid = parts.Length > 1 && int.TryParse(parts[1], out int vv) ? vv : 0;
            int pid = parts.Length > 2 && int.TryParse(parts[2], out int pv) ? pv : 0;
            string n2 = parts.Length > 3 ? parts[3] : "";
            return ((GamepadType)k, vid, pid, n2);
        }

        public static GamepadType type => ReadIds().kind;
        public static string name => ReadInfo().name;
        public static int vendorId => ReadIds().vendor;
        public static int productId => ReadIds().product;
        public static bool isPlayStation => type is GamepadType.DualShock or GamepadType.DualSense;
        public static bool isXbox => type == GamepadType.Xbox;
    }

    public enum TouchPhase { Began, Moved, Stationary, Ended, Canceled }

    // A finger on a touch screen (Input.GetTouch). Positions in pixels, bottom-left origin.
    public struct Touch
    {
        public int fingerId;
        public float2 position, deltaPosition, rawPosition;
        public TouchPhase phase;
        public float pressure, maximumPossiblePressure, radius, deltaTime;
        public int tapCount;
        public TouchType type;
    }

    public enum TouchType { Direct, Indirect, Stylus }

    // Pen / stylus state for the current frame (Pen.current).
    public sealed unsafe class Pen
    {
        public bool inRange, tip, eraser, barrelButton;
        public bool tipPressedThisFrame, tipReleasedThisFrame, barrelButtonPressedThisFrame;
        public float2 position, delta, tilt;
        public float pressure, twist;
        public static bool supported => Current().supportedFlag;
        bool supportedFlag;
        static readonly Pen s_pen = new();
        static int s_frame = -1;

        // Null when no pen is near the screen.
        public static Pen? current { get { Pen p = Current(); return p.inRange ? p : null; } }

        internal static Pen Current()
        {
            int frame = Time.frameCount;
            if (s_frame == frame) return s_pen;
            Pen p = s_pen;
            if (Native.Api.BinaryOp != null)
            {
                float* v = stackalloc float[16];
                if (Native.Api.BinaryOp(16, null, null, null, 0, (byte*)v, 64) != 0)
                {
                    p.inRange = v[0] != 0f; p.tip = v[1] != 0f;
                    p.position = new float2(v[2], v[3]); p.delta = new float2(v[4], v[5]);
                    p.pressure = v[6]; p.tilt = new float2(v[7], v[8]); p.twist = v[9];
                    p.eraser = v[10] != 0f; p.barrelButton = v[11] != 0f;
                    p.tipPressedThisFrame = v[12] != 0f; p.tipReleasedThisFrame = v[13] != 0f; p.barrelButtonPressedThisFrame = v[14] != 0f;
                    p.supportedFlag = v[15] != 0f;
                    s_frame = frame;
                    return p;
                }
            }
            string[] sv = Native.ServiceString("input.pen").Split(' ', StringSplitOptions.RemoveEmptyEntries);
            float F(int i) => i < sv.Length ? float.Parse(sv[i], System.Globalization.CultureInfo.InvariantCulture) : 0f;
            if (sv.Length >= 16)
            {
                p.inRange = F(0) != 0; p.tip = F(1) != 0;
                p.position = new float2(F(2), F(3)); p.delta = new float2(F(4), F(5));
                p.pressure = F(6); p.tilt = new float2(F(7), F(8)); p.twist = F(9);
                p.eraser = F(10) != 0; p.barrelButton = F(11) != 0;
                p.tipPressedThisFrame = F(12) != 0; p.tipReleasedThisFrame = F(13) != 0; p.barrelButtonPressedThisFrame = F(14) != 0;
                p.supportedFlag = F(15) != 0;
            }
            s_frame = frame;
            return p;
        }
    }

    public static unsafe class Input
    {
        static int s_axisFrame = -1;
        static float s_horizontal, s_vertical;
        static int s_touchFrame = -1;
        static Touch[] s_touches = Array.Empty<Touch>();

        // ---- touch ---------------------------------------------------------------------------------------
        public static Touch[] touches
        {
            get
            {
                int frame = Time.frameCount;
                if (frame == s_touchFrame) return s_touches;
                s_touchFrame = frame;
                if (Native.Api.BinaryOp != null)
                {
                    const int MaxStack = 16;
                    float* buf = stackalloc float[MaxStack * 10];
                    int count = Native.Api.BinaryOp(15, null, null, null, 0, (byte*)buf, MaxStack * 40);
                    if (count <= 0)
                    {
                        s_touches = Array.Empty<Touch>();
                        return s_touches;
                    }
                    int n = Math.Min(count, MaxStack);
                    Touch[] arr = s_touches.Length == n ? s_touches : new Touch[n];
                    float dt = Time.deltaTime;
                    for (int i = 0; i < n; i++)
                    {
                        float* r = buf + i * 10;
                        float2 pos = new(r[1], r[2]);
                        arr[i] = new Touch
                        {
                            fingerId = (int)r[0],
                            position = pos,
                            rawPosition = pos,
                            deltaPosition = new float2(r[3], r[4]),
                            phase = (TouchPhase)(int)r[5],
                            pressure = r[6],
                            maximumPossiblePressure = 1f,
                            radius = r[7],
                            tapCount = (int)r[8],
                            deltaTime = dt,
                            type = TouchType.Direct,
                        };
                    }
                    s_touches = arr;
                    return s_touches;
                }
                var list = new List<Touch>();
                foreach (string rec in Native.ServiceString("input.touches").Split(';', StringSplitOptions.RemoveEmptyEntries))
                {
                    string[] f = rec.Split(' ', StringSplitOptions.RemoveEmptyEntries);
                    if (f.Length < 10) continue;
                    float F(int i) => float.Parse(f[i], System.Globalization.CultureInfo.InvariantCulture);
                    var t = new Touch
                    {
                        fingerId = (int)F(0), position = new float2(F(1), F(2)), deltaPosition = new float2(F(3), F(4)),
                        phase = (TouchPhase)(int)F(5), pressure = F(6), maximumPossiblePressure = 1f, radius = F(7), tapCount = (int)F(8),
                        deltaTime = Time.deltaTime, type = TouchType.Direct,
                    };
                    t.rawPosition = t.position;
                    list.Add(t);
                }
                s_touches = list.ToArray();
                return s_touches;
            }
        }
        public static int touchCount => touches.Length;
        public static Touch GetTouch(int index)
        {
            Touch[] t = touches;
            if (index < 0 || index >= t.Length) throw new ArgumentOutOfRangeException(nameof(index), "Index out of bounds (touchCount = " + t.Length + ")");
            return t[index];
        }
        public static bool touchSupported => Native.ServiceFloat("input.touchSupported") != 0f;
        public static bool stylusTouchSupported => Pen.supported;
        public static bool multiTouchEnabled { get; set; } = true;
        // Windows turns touches into mouse clicks as well (always on).
        public static bool simulateMouseWithTouches => true;

        // Desktop Windows has no motion sensors: these stay at rest.
        public static float3 acceleration => float3.zero;
        public static Gyroscope gyro { get; } = new Gyroscope();

        public static bool GetKey(KeyCode key) => Native.Api.InputKeyDown((int)key) != 0;
        public static bool GetKeyDown(KeyCode key) => Native.Api.InputKeyPressed((int)key) != 0;
        public static bool GetKeyUp(KeyCode key) => Native.Api.InputKeyReleased((int)key) != 0;
        public static bool GetMouseButton(int button) => Native.Api.InputMouseDown(button) != 0;
        public static bool GetMouseButtonDown(int button) => Native.Api.InputMousePressed(button) != 0;
        public static bool GetMouseButtonUp(int button) => Native.Api.InputMouseReleased(button) != 0;

        // Bottom-left origin, in pixels.
        public static float3 mousePosition
        {
            get { float* v = stackalloc float[2]; Native.Api.InputMousePosition(v); return new float3(v[0], v[1], 0f); }
        }

        public static float2 mouseScrollDelta => new(0f, Native.Api.InputMouseWheel());

        static float Raw(string axis)
        {
            switch (axis)
            {
                case "Horizontal":
                {
                    float k = (GetKey(KeyCode.D) || GetKey(KeyCode.RightArrow) ? 1f : 0f) - (GetKey(KeyCode.A) || GetKey(KeyCode.LeftArrow) ? 1f : 0f);
                    return k != 0f ? k : Native.Api.GamepadAxis(0);
                }
                case "Vertical":
                {
                    float k = (GetKey(KeyCode.W) || GetKey(KeyCode.UpArrow) ? 1f : 0f) - (GetKey(KeyCode.S) || GetKey(KeyCode.DownArrow) ? 1f : 0f);
                    return k != 0f ? k : Native.Api.GamepadAxis(1);
                }
                case "Look X": return Native.Api.GamepadAxis(2);
                case "Look Y": return Native.Api.GamepadAxis(3);
                case "Mouse X":
                    { float* d = stackalloc float[2]; Native.Api.InputMouseDelta(d); return d[0]; }
                case "Mouse Y":
                    { float* d = stackalloc float[2]; Native.Api.InputMouseDelta(d); return d[1]; }
                case "Mouse ScrollWheel":
                    return Native.Api.InputMouseWheel();
                case "Jump":
                    return GetKey(KeyCode.Space) || GetKey(KeyCode.JoystickButton0) ? 1f : 0f;
                case "Fire1":
                    return GetMouseButton(0) || GetKey(KeyCode.JoystickButton2) ? 1f : 0f;
                default:
                    return 0f;
            }
        }

        public static float GetAxisRaw(string axisName) => Raw(axisName);

        public sealed class Gyroscope
        {
            public bool enabled { get => false; set { } }
            public float3 rotationRate => float3.zero;
            public float3 gravity => new float3(0f, -1f, 0f);
            public float3 userAcceleration => float3.zero;
            public quaternion attitude => quaternion.identity;
        }

        public static float GetAxis(string axisName)
        {
            if (axisName == "Horizontal" || axisName == "Vertical")
            {
                int frame = Time.frameCount;
                if (frame != s_axisFrame)
                {
                    s_axisFrame = frame;
                    float dt = Time.deltaTime;
                    s_horizontal = math.movetowards(s_horizontal, Raw("Horizontal"), 8f * dt);
                    s_vertical = math.movetowards(s_vertical, Raw("Vertical"), 8f * dt);
                }
                return axisName == "Horizontal" ? s_horizontal : s_vertical;
            }
            return Raw(axisName);
        }
    }
}

namespace ZEngine.Serialization
{
    [AttributeUsage(AttributeTargets.Field, AllowMultiple = true, Inherited = false)]
    public sealed class FormerlySerializedAsAttribute : Attribute
    {
        public string oldName { get; }
        public FormerlySerializedAsAttribute(string oldName) { this.oldName = oldName; }
    }
}
