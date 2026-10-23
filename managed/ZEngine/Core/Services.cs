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
        public static float time => Native.Api.TimeTime();
        public static float deltaTime => Native.Api.TimeDeltaTime();
        public static float fixedDeltaTime => Native.Api.TimeFixedDeltaTime();
        public static int frameCount => Native.Api.TimeFrameCount();
        // Frame time without the time scale.
        public static float unscaledDeltaTime { get { float s = timeScale; return s > 1e-6f ? deltaTime / s : Native.ServiceFloat("time.unscaledDelta"); } }
        public static float timeScale
        {
            get => Native.Api.TimeGetScale();
            set => Native.Api.TimeSetScale(value);
        }
        // Time of the last fixed step (it advances by fixedDeltaTime per FixedUpdate).
        public static float fixedTime => Native.ServiceFloat("time.fixedTime");
        public static float fixedUnscaledDeltaTime => fixedDeltaTime;
        // Real seconds since play started, ignoring the time scale and pauses.
        public static float unscaledTime => Native.ServiceFloat("time.unscaledTime");
        public static float timeSinceLevelLoad => time;
        public static float smoothDeltaTime => deltaTime;
        public static double timeAsDouble => time;
        // Recording: > 0 makes every frame advance by exactly this many seconds, however long it really took (frame
        // captures at a steady rate). 0 = real time. Reset when play mode ends.
        public static float captureDeltaTime
        {
            get => Native.ServiceFloat("time.getCaptureDelta");
            set => Native.Service("time.setCaptureDelta", "", "", value);
        }
        // captureDeltaTime as frames per second (0 = off).
        public static int captureFramerate
        {
            get { float d = captureDeltaTime; return d > 0f ? (int)Math.Round(1.0 / d) : 0; }
            set => captureDeltaTime = value > 0 ? 1f / value : 0f;
        }

        static readonly long s_startStamp = System.Diagnostics.Stopwatch.GetTimestamp();
        static readonly double s_startOffset = (DateTime.Now - System.Diagnostics.Process.GetCurrentProcess().StartTime).TotalSeconds;
        // Real seconds since the process started.
        public static float realtimeSinceStartup
            => (float)(s_startOffset + (double)(System.Diagnostics.Stopwatch.GetTimestamp() - s_startStamp) / System.Diagnostics.Stopwatch.Frequency);
    }

    // ------------------------------------------------------------------ Debug
    public static unsafe class Debug
    {
        // Levels: 0 log, 1 warning, 2 error, 3 exception. Messages carry the script call stack (first line = message).
        static void Write(int level, string msg)
        {
            if (Testing.TestRunner.Active) Testing.TestRunner.OnLog(level, msg);   // test output and LogAssert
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
        public static void DrawLine(Vector3 start, Vector3 end, Color? color = null, float duration = 0f)
        {
            Color c = color ?? Color.white;
            float* a = stackalloc float[3] { start.x, start.y, start.z };
            float* b = stackalloc float[3] { end.x, end.y, end.z };
            float* col = stackalloc float[4] { c.r, c.g, c.b, c.a };
            Native.Api.DebugDrawLine(a, b, col, duration);
        }

        public static void DrawRay(Vector3 start, Vector3 dir, Color? color = null, float duration = 0f)
            => DrawLine(start, start + dir, color, duration);
    }

    // ------------------------------------------------------------------ Application
    public static unsafe class Application
    {
        public static bool isPlaying => Native.ServiceFloat("app.isPlaying") != 0f;
        // True in dedicated server builds and batch runs (no window, graphics or audio).
        public static bool isBatchMode => Native.ServiceFloat("app.isBatchMode") != 0f;
        public static bool isEditor => Native.ServiceFloat("app.isEditor") != 0f;
        public static void Quit() => Native.Api.Quit();

        // Frame cap (<= 0 = uncapped; vertical sync may still limit the rate).
        public static int targetFrameRate
        {
            get => (int)Native.ServiceFloat("app.getTargetFrameRate", "", -1f);
            set => Native.Service("app.setTargetFrameRate", "", "", value);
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
        public static int vSyncCount
        {
            get => (int)Native.ServiceFloat("app.getVSync", "", 1f);
            set => Native.Service("app.setVSync", "", "", value);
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

    public static unsafe class Screen
    {
        public static int width { get { int* wh = stackalloc int[2]; Native.Api.ScreenSize(wh); return wh[0]; } }
        public static int height { get { int* wh = stackalloc int[2]; Native.Api.ScreenSize(wh); return wh[1]; } }

        // Takes effect in standalone players (the editor's Game view ignores it).
        public static bool fullScreen
        {
            set => Native.Service("screen.setFullscreen", "", "", value ? 1f : 0f);
        }
        public static void SetResolution(int width, int height, bool fullscreen)
            => Native.Service("screen.setResolution", height.ToString(), fullscreen ? "1" : "0", width);
    }

    public enum CursorLockMode { None = 0, Locked = 1, Confined = 2 }

    public static class Cursor
    {
        public static bool visible
        {
            get => Native.ServiceFloat("cursor.getVisible", "", 1f) != 0f;
            set => Native.Service("cursor.setVisible", "", "", value ? 1f : 0f);
        }
        public static CursorLockMode lockState
        {
            get => (CursorLockMode)(int)Native.ServiceFloat("cursor.getLock");
            set => Native.Service("cursor.setLock", "", "", (float)(int)value);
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

    public struct Scene
    {
        public string name;
        public string path;
        public int buildIndex;   // position in Build Settings, -1 when the scene is not part of the build
        public bool IsValid() => !string.IsNullOrEmpty(path);
    }

    public static unsafe class SceneManager
    {
        // Number of enabled scenes in Build Settings.
        public static int sceneCountInBuildSettings => (int)Native.ServiceFloat("scene.count");

        public static Scene GetActiveScene()
        {
            string path = Native.ServiceString("scene.activePath");
            return new Scene { name = Native.ServiceString("scene.activeName"), path = path, buildIndex = (int)Native.ServiceFloat("scene.indexOfPath", path, -1) };
        }

        // Scene at a Build Settings index (path of the scene file).
        public static string GetScenePathByBuildIndex(int buildIndex) => Native.ServiceString("scene.pathByIndex", buildIndex.ToString(System.Globalization.CultureInfo.InvariantCulture));

        public static void LoadScene(int buildIndex)
        {
            string p = GetScenePathByBuildIndex(buildIndex);
            if (string.IsNullOrEmpty(p)) { Debug.LogError($"Scene with build index {buildIndex} is not in Build Settings"); return; }
            LoadScene(p);
        }

        // Accepts a project-relative path or a bare scene name (matched against the build scenes first).
        public static void LoadScene(string nameOrPath) => TryLoadScene(nameOrPath);

        public static void LoadScene(SceneReference scene)
        {
            if (scene == null || !scene.IsValid) { Debug.LogError("LoadScene: the SceneReference is empty or its scene no longer exists"); return; }
            TryLoadScene(scene.path);
        }

        // Like LoadScene, but reports whether the scene file was found and the load was requested.
        public static bool TryLoadScene(string nameOrPath)
        {
            string p = ResolvePath(nameOrPath);
            if (p == null) { Debug.LogError($"LoadScene: scene '{nameOrPath}' was not found"); return false; }
            fixed (byte* s = Native.Utf8(p)) Native.Api.SceneLoad(s);
            return true;
        }

        // The load itself happens at the end of the frame; isDone becomes true once the scene is active.
        public static SceneLoadOperation LoadSceneAsync(string nameOrPath) => new SceneLoadOperation(TryLoadScene(nameOrPath) ? ResolvePath(nameOrPath) : null);
        public static SceneLoadOperation LoadSceneAsync(int buildIndex) => LoadSceneAsync(GetScenePathByBuildIndex(buildIndex));
        public static SceneLoadOperation LoadSceneAsync(SceneReference scene) => LoadSceneAsync(scene?.path ?? "");

        // The scene by file name or path; only the active scene exists at a time, so this is a lookup of that one.
        public static Scene GetSceneByName(string name)
        {
            Scene a = GetActiveScene();
            return a.IsValid() && a.name.Equals(name, StringComparison.OrdinalIgnoreCase) ? a : default;
        }
        public static Scene GetSceneByPath(string path)
        {
            Scene a = GetActiveScene();
            return a.IsValid() && Normalize(a.path) == Normalize(path) ? a : default;
        }
        public static Scene GetSceneByBuildIndex(int buildIndex)
        {
            string p = GetScenePathByBuildIndex(buildIndex);
            return string.IsNullOrEmpty(p) ? default : new Scene { name = System.IO.Path.GetFileNameWithoutExtension(p), path = p, buildIndex = buildIndex };
        }

        internal static string Normalize(string p) => (p ?? "").Replace('\\', '/').ToLowerInvariant();

        // Project-relative scene path for a name or path, or null when no such scene exists.
        internal static string ResolvePath(string nameOrPath)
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
    }

    public class SceneLoadOperation
    {
        readonly string _path;
        internal SceneLoadOperation(string path) { _path = path; }
        // False when the scene was not found (the load was never requested).
        public bool isValid => _path != null;
        public bool isDone => _path == null || SceneManager.Normalize(Native.ServiceString("scene.activePath")) == SceneManager.Normalize(_path);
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
        public int buildIndex => IsValid ? (int)Native.ServiceFloat("scene.indexOfPath", path, -1) : -1;
        public static implicit operator string(SceneReference r) => r?.path ?? "";
        public override string ToString() => path;
    }

    // ------------------------------------------------------------------ Random
    public static class Random
    {
        static System.Random s_rng = new();
        public static void InitState(int seed) => s_rng = new System.Random(seed);
        public static float value => (float)s_rng.NextDouble();
        public static float Range(float min, float max) => min + (max - min) * (float)s_rng.NextDouble();
        public static int Range(int minInclusive, int maxExclusive) => s_rng.Next(minInclusive, maxExclusive);
        public static Vector3 insideUnitSphere
        {
            get
            {
                while (true)
                {
                    var v = new Vector3(Range(-1f, 1f), Range(-1f, 1f), Range(-1f, 1f));
                    if (v.sqrMagnitude <= 1f) return v;
                }
            }
        }
        public static Vector3 onUnitSphere => insideUnitSphere.normalized;

        public static Vector2 insideUnitCircle
        {
            get
            {
                while (true)
                {
                    var v = new Vector2(Range(-1f, 1f), Range(-1f, 1f));
                    if (v.sqrMagnitude <= 1f) return v;
                }
            }
        }

        public static Vector2 onUnitCircle
        {
            get
            {
                float a = Range(0f, 2f * Mathf.PI);
                return new Vector2(MathF.Cos(a), MathF.Sin(a));
            }
        }

        // Uniformly distributed random rotation (Shoemake's method).
        public static Quaternion rotationUniform
        {
            get
            {
                float u1 = value, u2 = value * 2f * Mathf.PI, u3 = value * 2f * Mathf.PI;
                float a = MathF.Sqrt(1f - u1), b = MathF.Sqrt(u1);
                return new Quaternion(a * MathF.Sin(u2), a * MathF.Cos(u2), b * MathF.Sin(u3), b * MathF.Cos(u3));
            }
        }
        public static Quaternion rotation => rotationUniform;

        public static Color ColorHSV() => ColorHSV(0f, 1f, 0f, 1f, 0f, 1f, 1f, 1f);
        public static Color ColorHSV(float hueMin, float hueMax) => ColorHSV(hueMin, hueMax, 0f, 1f, 0f, 1f, 1f, 1f);
        public static Color ColorHSV(float hueMin, float hueMax, float saturationMin, float saturationMax)
            => ColorHSV(hueMin, hueMax, saturationMin, saturationMax, 0f, 1f, 1f, 1f);
        public static Color ColorHSV(float hueMin, float hueMax, float saturationMin, float saturationMax, float valueMin, float valueMax)
            => ColorHSV(hueMin, hueMax, saturationMin, saturationMax, valueMin, valueMax, 1f, 1f);
        public static Color ColorHSV(float hueMin, float hueMax, float saturationMin, float saturationMax, float valueMin, float valueMax,
                                     float alphaMin, float alphaMax)
        {
            Color c = Color.HSVToRGB(Range(hueMin, hueMax), Range(saturationMin, saturationMax), Range(valueMin, valueMax));
            c.a = Range(alphaMin, alphaMax);
            return c;
        }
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

    // First connected XInput controller.
    public static unsafe class Gamepad
    {
        public static bool isConnected => Native.Api.GamepadConnected() != 0;
        public static Vector2 leftStick => new(Native.Api.GamepadAxis(0), Native.Api.GamepadAxis(1));
        public static Vector2 rightStick => new(Native.Api.GamepadAxis(2), Native.Api.GamepadAxis(3));
        public static float leftTrigger => Native.Api.GamepadAxis(4);
        public static float rightTrigger => Native.Api.GamepadAxis(5);
        public static bool GetButton(GamepadButton b) => Native.Api.GamepadButton((int)b) != 0;
    }

    public enum TouchPhase { Began, Moved, Stationary, Ended, Canceled }

    // A finger on a touch screen (Input.GetTouch). Positions in pixels, bottom-left origin.
    public struct Touch
    {
        public int fingerId;
        public Vector2 position, deltaPosition, rawPosition;
        public TouchPhase phase;
        public float pressure, maximumPossiblePressure, radius, deltaTime;
        public int tapCount;
        public TouchType type;
    }

    public enum TouchType { Direct, Indirect, Stylus }

    // Pen / stylus state for the current frame (Pen.current).
    public sealed class Pen
    {
        public bool inRange, tip, eraser, barrelButton;
        public bool tipPressedThisFrame, tipReleasedThisFrame, barrelButtonPressedThisFrame;
        public Vector2 position, delta, tilt;
        public float pressure, twist;
        public static bool supported => Current().supportedFlag;
        bool supportedFlag;
        static Pen? s_pen;
        static int s_frame = -1;

        // Null when no pen is near the screen.
        public static Pen? current { get { Pen p = Current(); return p.inRange ? p : null; } }

        internal static Pen Current()
        {
            if (s_pen != null && s_frame == Time.frameCount) return s_pen;
            var p = new Pen();
            string[] v = Native.ServiceString("input.pen").Split(' ', StringSplitOptions.RemoveEmptyEntries);
            float F(int i) => i < v.Length ? float.Parse(v[i], System.Globalization.CultureInfo.InvariantCulture) : 0f;
            if (v.Length >= 16)
            {
                p.inRange = F(0) != 0; p.tip = F(1) != 0;
                p.position = new Vector2(F(2), F(3)); p.delta = new Vector2(F(4), F(5));
                p.pressure = F(6); p.tilt = new Vector2(F(7), F(8)); p.twist = F(9);
                p.eraser = F(10) != 0; p.barrelButton = F(11) != 0;
                p.tipPressedThisFrame = F(12) != 0; p.tipReleasedThisFrame = F(13) != 0; p.barrelButtonPressedThisFrame = F(14) != 0;
                p.supportedFlag = F(15) != 0;
            }
            s_pen = p;
            s_frame = Time.frameCount;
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
                var list = new List<Touch>();
                foreach (string rec in Native.ServiceString("input.touches").Split(';', StringSplitOptions.RemoveEmptyEntries))
                {
                    string[] f = rec.Split(' ', StringSplitOptions.RemoveEmptyEntries);
                    if (f.Length < 10) continue;
                    float F(int i) => float.Parse(f[i], System.Globalization.CultureInfo.InvariantCulture);
                    var t = new Touch
                    {
                        fingerId = (int)F(0), position = new Vector2(F(1), F(2)), deltaPosition = new Vector2(F(3), F(4)),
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
        public static Vector3 acceleration => Vector3.zero;
        public static Gyroscope gyro { get; } = new Gyroscope();

        public static bool GetKey(KeyCode key) => Native.Api.InputKeyDown((int)key) != 0;
        public static bool GetKeyDown(KeyCode key) => Native.Api.InputKeyPressed((int)key) != 0;
        public static bool GetKeyUp(KeyCode key) => Native.Api.InputKeyReleased((int)key) != 0;
        public static bool GetMouseButton(int button) => Native.Api.InputMouseDown(button) != 0;
        public static bool GetMouseButtonDown(int button) => Native.Api.InputMousePressed(button) != 0;
        public static bool GetMouseButtonUp(int button) => Native.Api.InputMouseReleased(button) != 0;

        // Bottom-left origin, in pixels.
        public static Vector3 mousePosition
        {
            get { float* v = stackalloc float[2]; Native.Api.InputMousePosition(v); return new Vector3(v[0], v[1], 0f); }
        }

        public static Vector2 mouseScrollDelta => new(0f, Native.Api.InputMouseWheel());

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
            public Vector3 rotationRate => Vector3.zero;
            public Vector3 gravity => new Vector3(0f, -1f, 0f);
            public Vector3 userAcceleration => Vector3.zero;
            public Quaternion attitude => Quaternion.identity;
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
                    s_horizontal = Mathf.MoveTowards(s_horizontal, Raw("Horizontal"), 8f * dt);
                    s_vertical = Mathf.MoveTowards(s_vertical, Raw("Vertical"), 8f * dt);
                }
                return axisName == "Horizontal" ? s_horizontal : s_vertical;
            }
            return Raw(axisName);
        }
    }
}
