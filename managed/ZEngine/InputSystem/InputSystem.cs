using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Runtime.CompilerServices;
using System.Text;
using System.Text.Json;
using ZEngine.Interop;

// Action-based input (FR-INP-01): .inputactions assets with action maps, bindings to device controls, composites,
// processors, interactions, control schemes and runtime rebinding.
namespace ZEngine.InputSystem
{
    public enum InputActionType { Value, Button, PassThrough }
    public enum InputActionPhase { Disabled, Waiting, Started, Performed, Canceled }

    // ------------------------------------------------------------------ controls
    // Raw device state by control path: "<Keyboard>/space", "<Mouse>/delta", "<Gamepad>/leftStick", ...
    public static unsafe class InputControls
    {
        static readonly Dictionary<string, int> s_keys = BuildKeys();

        static Dictionary<string, int> BuildKeys()
        {
            var k = new Dictionary<string, int>(StringComparer.OrdinalIgnoreCase)
            {
                ["space"] = 32, ["enter"] = 13, ["escape"] = 27, ["tab"] = 9, ["backspace"] = 8,
                ["leftArrow"] = 37, ["upArrow"] = 38, ["rightArrow"] = 39, ["downArrow"] = 40,
                ["leftShift"] = 16, ["rightShift"] = 16, ["shift"] = 16, ["leftCtrl"] = 17, ["rightCtrl"] = 17, ["ctrl"] = 17,
                ["leftAlt"] = 18, ["rightAlt"] = 18, ["alt"] = 18, ["pageUp"] = 33, ["pageDown"] = 34, ["home"] = 36, ["end"] = 35,
                ["insert"] = 45, ["delete"] = 46,
            };
            for (char c = 'a'; c <= 'z'; c++) k[c.ToString()] = char.ToUpperInvariant(c);
            for (int d = 0; d <= 9; d++) { k[d.ToString(CultureInfo.InvariantCulture)] = 48 + d; k["numpad" + d] = 96 + d; }
            for (int f = 1; f <= 12; f++) k["f" + f] = 111 + f;
            return k;
        }

        static readonly Dictionary<string, int> s_padButtons = new(StringComparer.OrdinalIgnoreCase)
        {
            ["buttonSouth"] = 0, ["buttonEast"] = 1, ["buttonWest"] = 2, ["buttonNorth"] = 3,
            ["leftShoulder"] = 4, ["rightShoulder"] = 5, ["select"] = 6, ["start"] = 7,
            ["leftStickPress"] = 8, ["rightStickPress"] = 9,
            ["dpad/up"] = 10, ["dpad/down"] = 11, ["dpad/left"] = 12, ["dpad/right"] = 13,
        };

        public static IEnumerable<string> AllControls()
        {
            foreach (string k in s_keys.Keys.Distinct(StringComparer.OrdinalIgnoreCase)) yield return "<Keyboard>/" + k;
            foreach (string m in new[] { "leftButton", "rightButton", "middleButton", "position", "delta", "scroll", "scroll/y" }) yield return "<Mouse>/" + m;
            foreach (string b in s_padButtons.Keys) yield return "<Gamepad>/" + b;
            foreach (string a in new[] { "leftStick", "rightStick", "leftStick/x", "leftStick/y", "rightStick/x", "rightStick/y", "leftTrigger", "rightTrigger", "dpad" })
                yield return "<Gamepad>/" + a;
            foreach (string c in new[] { "press", "primaryTouch/position", "primaryTouch/delta", "primaryTouch/press", "primaryTouch/pressure",
                                         "touch1/position", "touch1/press" })
                yield return "<Touchscreen>/" + c;
            foreach (string c in new[] { "tip", "pressure", "position", "delta", "tilt", "twist", "barrelButton", "eraser", "inRange" })
                yield return "<Pen>/" + c;
        }

        // Device name of a path ("Keyboard", "Mouse", "Gamepad"); empty when malformed.
        public static string DeviceOf(string path)
        {
            int a = path.IndexOf('<'), b = path.IndexOf('>');
            return a == 0 && b > 0 ? path[1..b] : "";
        }

        static string ControlOf(string path)
        {
            int b = path.IndexOf(">/", StringComparison.Ordinal);
            return b >= 0 ? path[(b + 2)..] : path;
        }

        internal enum ControlDevice : byte { None, Keyboard, MouseButton, MousePosition, MouseDelta, MouseScroll, MouseScrollY, GamepadButton, GamepadAxis, GamepadStick, GamepadDpad, Touchscreen, Pen }

        internal readonly struct ParsedControl
        {
            public readonly ControlDevice Device;
            public readonly int Code;
            public readonly int Sub;
            public ParsedControl(ControlDevice device, int code = 0, int sub = 0) { Device = device; Code = code; Sub = sub; }
        }

        static readonly Dictionary<string, ParsedControl> s_parsedControls = new(StringComparer.Ordinal);

        internal static ParsedControl Parse(string path)
        {
            if (string.IsNullOrEmpty(path)) return default;
            if (s_parsedControls.TryGetValue(path, out ParsedControl cached)) return cached;
            ParsedControl parsed = ParseSlow(path);
            if (s_parsedControls.Count < 4096) s_parsedControls[path] = parsed;
            return parsed;
        }

        static ParsedControl ParseSlow(string path)
        {
            ReadOnlySpan<char> span = path.AsSpan();
            int b = span.IndexOf('>');
            if (span.Length == 0 || span[0] != '<' || b <= 1) return default;
            ReadOnlySpan<char> device = span.Slice(1, b - 1);
            ReadOnlySpan<char> control = (b + 1 < span.Length && span[b + 1] == '/') ? span[(b + 2)..] : span;
            string ctrlStr = control.ToString();
            if (device.SequenceEqual("Keyboard"))
                return s_keys.TryGetValue(ctrlStr, out int vk) ? new ParsedControl(ControlDevice.Keyboard, vk) : default;
            if (device.SequenceEqual("Mouse"))
            {
                return ctrlStr switch
                {
                    "leftButton" => new ParsedControl(ControlDevice.MouseButton, 0),
                    "rightButton" => new ParsedControl(ControlDevice.MouseButton, 1),
                    "middleButton" => new ParsedControl(ControlDevice.MouseButton, 2),
                    "position" => new ParsedControl(ControlDevice.MousePosition),
                    "delta" => new ParsedControl(ControlDevice.MouseDelta),
                    "scroll" => new ParsedControl(ControlDevice.MouseScroll),
                    "scroll/y" => new ParsedControl(ControlDevice.MouseScrollY),
                    _ => default,
                };
            }
            if (device.SequenceEqual("Gamepad"))
            {
                if (s_padButtons.TryGetValue(ctrlStr, out int btn)) return new ParsedControl(ControlDevice.GamepadButton, btn);
                return ctrlStr switch
                {
                    "leftStick" => new ParsedControl(ControlDevice.GamepadStick, 0, 1),
                    "rightStick" => new ParsedControl(ControlDevice.GamepadStick, 2, 3),
                    "leftStick/x" => new ParsedControl(ControlDevice.GamepadAxis, 0),
                    "leftStick/y" => new ParsedControl(ControlDevice.GamepadAxis, 1),
                    "rightStick/x" => new ParsedControl(ControlDevice.GamepadAxis, 2),
                    "rightStick/y" => new ParsedControl(ControlDevice.GamepadAxis, 3),
                    "leftTrigger" => new ParsedControl(ControlDevice.GamepadAxis, 4),
                    "rightTrigger" => new ParsedControl(ControlDevice.GamepadAxis, 5),
                    "dpad" => new ParsedControl(ControlDevice.GamepadDpad),
                    _ => default,
                };
            }
            if (device.SequenceEqual("Touchscreen"))
            {
                int finger = ctrlStr.StartsWith("touch1", StringComparison.Ordinal) ? 1 : 0;
                int slash = ctrlStr.IndexOf('/');
                string part = slash >= 0 ? ctrlStr[(slash + 1)..] : ctrlStr;
                int sub = part switch { "press" => 0, "position" => 1, "delta" => 2, "pressure" => 3, _ => -1 };
                return sub >= 0 ? new ParsedControl(ControlDevice.Touchscreen, finger, sub) : default;
            }
            if (device.SequenceEqual("Pen"))
            {
                int sub = ctrlStr switch
                {
                    "tip" => 0, "pressure" => 1, "position" => 2, "delta" => 3, "tilt" => 4,
                    "twist" => 5, "barrelButton" => 6, "eraser" => 7, "inRange" => 8, _ => -1,
                };
                return sub >= 0 ? new ParsedControl(ControlDevice.Pen, sub) : default;
            }
            return default;
        }

        internal static float2 ReadParsed(in ParsedControl c)
        {
            switch (c.Device)
            {
                case ControlDevice.Keyboard:
                    return new float2(Native.Api.InputKeyDown(c.Code) != 0 ? 1f : 0f, 0f);
                case ControlDevice.MouseButton:
                    return new float2(Native.Api.InputMouseDown(c.Code) != 0 ? 1f : 0f, 0f);
                case ControlDevice.MousePosition:
                {
                    float* v = stackalloc float[2];
                    Native.Api.InputMousePosition(v);
                    return new float2(v[0], v[1]);
                }
                case ControlDevice.MouseDelta:
                {
                    float* d = stackalloc float[2];
                    Native.Api.InputMouseDelta(d);
                    return new float2(d[0], d[1]);
                }
                case ControlDevice.MouseScroll:
                    return new float2(0f, Native.Api.InputMouseWheel());
                case ControlDevice.MouseScrollY:
                    return new float2(Native.Api.InputMouseWheel(), 0f);
                case ControlDevice.GamepadButton:
                    return new float2(Native.Api.GamepadButton(c.Code) != 0 ? 1f : 0f, 0f);
                case ControlDevice.GamepadAxis:
                    return new float2(Native.Api.GamepadAxis(c.Code), 0f);
                case ControlDevice.GamepadStick:
                    return new float2(Native.Api.GamepadAxis(c.Code), Native.Api.GamepadAxis(c.Sub));
                case ControlDevice.GamepadDpad:
                    return new float2(
                        (Native.Api.GamepadButton(13) != 0 ? 1 : 0) - (Native.Api.GamepadButton(12) != 0 ? 1 : 0),
                        (Native.Api.GamepadButton(10) != 0 ? 1 : 0) - (Native.Api.GamepadButton(11) != 0 ? 1 : 0));
                case ControlDevice.Touchscreen:
                {
                    Touch[] ts = Input.touches;
                    Touch? t = null;
                    for (int i = 0; i < ts.Length; i++) if (ts[i].fingerId == c.Code) { t = ts[i]; break; }
                    bool down = t is { } tt && tt.phase != TouchPhase.Ended && tt.phase != TouchPhase.Canceled;
                    return c.Sub switch
                    {
                        0 => new float2(down ? 1f : 0f, 0f),
                        1 => t?.position ?? default,
                        2 => t?.deltaPosition ?? default,
                        3 => new float2(down ? t!.Value.pressure : 0f, 0f),
                        _ => default,
                    };
                }
                case ControlDevice.Pen:
                {
                    Pen p = Pen.Current();
                    return c.Code switch
                    {
                        0 => new float2(p.tip ? 1f : 0f, 0f),
                        1 => new float2(p.pressure, 0f),
                        2 => p.position,
                        3 => p.delta,
                        4 => p.tilt,
                        5 => new float2(p.twist, 0f),
                        6 => new float2(p.barrelButton ? 1f : 0f, 0f),
                        7 => new float2(p.eraser ? 1f : 0f, 0f),
                        8 => new float2(p.inRange ? 1f : 0f, 0f),
                        _ => default,
                    };
                }
                default:
                    return default;
            }
        }

        // Value of a control as a 2D vector (buttons and axes use x).
        public static float2 Read(string path)
        {
            ParsedControl c = Parse(path);
            return ReadParsed(in c);
        }

        public static bool IsButton(string path)
        {
            string device = DeviceOf(path), control = ControlOf(path);
            if (device == "Touchscreen") return control.EndsWith("press", StringComparison.Ordinal);
            if (device == "Pen") return control is "tip" or "barrelButton" or "eraser" or "inRange";
            return device == "Keyboard" || (device == "Mouse" && control.EndsWith("Button", StringComparison.Ordinal)) ||
                   (device == "Gamepad" && (s_padButtons.ContainsKey(control) || control.EndsWith("Trigger", StringComparison.Ordinal)));
        }

        // Tests can feed control values; overridden paths ignore the device.
        internal static readonly Dictionary<string, float2> Simulated = new(StringComparer.OrdinalIgnoreCase);

        internal static float2 Value(string path) => Simulated.Count > 0 && Simulated.TryGetValue(path, out float2 v) ? v : Read(path);

        internal static float2 Value(InputBinding b)
        {
            string ep = b.effectivePath;
            if (Simulated.Count > 0 && Simulated.TryGetValue(ep, out float2 v)) return v;
            return ReadParsed(in b.ResolveControl(ep));
        }
    }

    // ------------------------------------------------------------------ bindings
    public sealed class InputBinding
    {
        public string name = "";             // part name for composite parts ("up", "negative", "modifier"), else empty
        public string path = "";             // control path, or composite name ("2DVector", "1DAxis", "ButtonWithOneModifier")
        public string? overridePath;         // runtime rebinding
        public string processors = "";       // "invert;scale(factor=2)"
        public string interactions = "";     // "hold(duration=0.5)"
        public string groups = "";           // control schemes, ';'-separated
        public bool isComposite;
        public bool isPartOfComposite;
        public string effectivePath => string.IsNullOrEmpty(overridePath) ? path : overridePath!;

        string? _parsedPath;
        InputControls.ParsedControl _parsed;

        internal ref readonly InputControls.ParsedControl ResolveControl(string ep)
        {
            if (!ReferenceEquals(_parsedPath, ep))
            {
                _parsed = InputControls.Parse(ep);
                _parsedPath = ep;
            }
            return ref _parsed;
        }

        public static string MaskByGroup(string group) => group;
    }

    public struct CallbackContext
    {
        public InputAction action;
        public InputActionPhase phase;
        public double time;
        public T ReadValue<T>() where T : struct => action.ReadValue<T>();
        public bool ReadValueAsButton() => action.IsPressed();
        public bool started => phase == InputActionPhase.Started;
        public bool performed => phase == InputActionPhase.Performed;
        public bool canceled => phase == InputActionPhase.Canceled;
    }

    // ------------------------------------------------------------------ actions
    public sealed class InputAction
    {
        public string name = "";
        public InputActionType type = InputActionType.Button;
        public string expectedControlType = "Button";   // "Button", "Axis", "Vector2"
        public string processors = "", interactions = "";
        public readonly List<InputBinding> bindings = new();
        public InputActionMap? actionMap { get; internal set; }

        public event Action<CallbackContext>? started, performed, canceled;

        public bool enabled { get; private set; }
        public InputActionPhase phase { get; private set; } = InputActionPhase.Disabled;
        public bool triggered => WasPerformedThisFrame();

        float2 _value;
        bool _pressed, _pressedThisFrame, _releasedThisFrame, _performedThisFrame;
        float _pressStart;
        bool _holdPerformed;

        public InputAction() { }
        public InputAction(string name, InputActionType type = InputActionType.Button, string? binding = null)
        {
            this.name = name;
            this.type = type;
            if (binding != null) AddBinding(binding);
        }

        public InputBinding AddBinding(string path, string groups = "")
        {
            var b = new InputBinding { path = path, groups = groups };
            bindings.Add(b);
            return b;
        }

        // Adds a composite and returns a builder for its parts: AddCompositeBinding("2DVector").With("up", "<Keyboard>/w")...
        public CompositeBuilder AddCompositeBinding(string composite)
        {
            bindings.Add(new InputBinding { path = composite, isComposite = true });
            return new CompositeBuilder(this);
        }

        public readonly struct CompositeBuilder
        {
            readonly InputAction _action;
            internal CompositeBuilder(InputAction a) { _action = a; }
            public CompositeBuilder With(string part, string path, string groups = "")
            {
                _action.bindings.Add(new InputBinding { name = part, path = path, groups = groups, isPartOfComposite = true });
                return this;
            }
        }

        public void Enable()
        {
            if (enabled) return;
            enabled = true;
            phase = InputActionPhase.Waiting;
            InputSystem.Register(this);
        }

        public void Disable()
        {
            if (!enabled) return;
            enabled = false;
            if (_pressed) Fire(canceled, InputActionPhase.Canceled);
            _pressed = false;
            _value = default;
            phase = InputActionPhase.Disabled;
            InputSystem.Unregister(this);
        }

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public T ReadValue<T>() where T : struct
        {
            if (typeof(T) == typeof(float2)) { float2 v = _value; return Unsafe.As<float2, T>(ref v); }
            if (typeof(T) == typeof(float)) { float v = _value.x; return Unsafe.As<float, T>(ref v); }
            if (typeof(T) == typeof(bool)) { bool v = _pressed; return Unsafe.As<bool, T>(ref v); }
            if (typeof(T) == typeof(float3)) { float3 v = new(_value.x, _value.y, 0f); return Unsafe.As<float3, T>(ref v); }
            throw new InvalidOperationException($"Cannot read {typeof(T).Name} from action '{name}'");
        }

        public bool IsPressed() => _pressed;
        public bool WasPressedThisFrame() => _pressedThisFrame;
        public bool WasReleasedThisFrame() => _releasedThisFrame;
        public bool WasPerformedThisFrame() => _performedThisFrame;

        // ---- rebinding ----
        public void ApplyBindingOverride(int bindingIndex, string path)
        {
            if (bindingIndex >= 0 && bindingIndex < bindings.Count) bindings[bindingIndex].overridePath = path;
        }

        public void RemoveAllBindingOverrides()
        {
            foreach (InputBinding b in bindings) b.overridePath = null;
        }

        public RebindingOperation PerformInteractiveRebinding(int bindingIndex = 0) => new(this, bindingIndex);

        public string GetBindingDisplayString(int bindingIndex = 0)
        {
            if (bindingIndex < 0 || bindingIndex >= bindings.Count) return "";
            string p = bindings[bindingIndex].effectivePath;
            int i = p.IndexOf(">/", StringComparison.Ordinal);
            return i >= 0 ? p[(i + 2)..] : p;
        }

        // ---- evaluation (once per frame) ----
        internal void Update(float time, string? mask)
        {
            float2 raw = Evaluate(mask);
            raw = InputSystem.ApplyProcessors(processors, raw);
            bool isVector = expectedControlType == "Vector2";
            float magnitude = isVector ? math.length(raw) : Math.Abs(raw.x);
            bool down = magnitude >= InputSystem.pressPoint;
            _pressedThisFrame = down && !_pressed;
            _releasedThisFrame = !down && _pressed;
            _performedThisFrame = false;
            float2 previous = _value;
            _value = isVector ? raw : new float2(raw.x, 0);

            if (type == InputActionType.PassThrough)
            {
                if (math.any(_value != previous) || down) { _performedThisFrame = true; Fire(performed, InputActionPhase.Performed); }
                _pressed = down;
                return;
            }

            string inter = interactions;
            if (string.IsNullOrEmpty(inter)) foreach (InputBinding b in bindings) if (!string.IsNullOrEmpty(b.interactions)) { inter = b.interactions; break; }
            var (iname, iargs) = InputSystem.ParseFirst(inter);

            if (_pressedThisFrame)
            {
                _pressStart = time;
                _holdPerformed = false;
                Fire(started, InputActionPhase.Started);
                if (iname is "" or "press")
                {
                    _performedThisFrame = true;
                    Fire(performed, InputActionPhase.Performed);
                }
            }
            else if (down && type == InputActionType.Value && iname == "" && math.any(_value != previous))
            {
                _performedThisFrame = true;   // value actions report every change while actuated
                Fire(performed, InputActionPhase.Performed);
            }
            if (down && iname == "hold" && !_holdPerformed && time - _pressStart >= Arg(iargs, "duration", 0.4f))
            {
                _holdPerformed = true;
                _performedThisFrame = true;
                Fire(performed, InputActionPhase.Performed);
            }
            if (_releasedThisFrame)
            {
                if (iname == "tap" && time - _pressStart <= Arg(iargs, "duration", 0.2f))
                {
                    _performedThisFrame = true;
                    Fire(performed, InputActionPhase.Performed);
                }
                Fire(canceled, InputActionPhase.Canceled);
                phase = InputActionPhase.Waiting;
            }
            _pressed = down;
        }

        static float Arg(Dictionary<string, float> args, string key, float def) => args.TryGetValue(key, out float v) ? v : def;

        void Fire(Action<CallbackContext>? handler, InputActionPhase p)
        {
            phase = p == InputActionPhase.Canceled ? InputActionPhase.Waiting : p;
            if (handler == null) return;
            try { handler(new CallbackContext { action = this, phase = p, time = Time.time }); }
            catch (Exception e) { Debug.LogException(e); }
        }

        // Strongest binding wins (largest magnitude); composites combine their parts.
        float2 Evaluate(string? mask)
        {
            float2 best = default;
            float bestMag = 0;
            for (int i = 0; i < bindings.Count; i++)
            {
                InputBinding b = bindings[i];
                if (b.isPartOfComposite) continue;
                float2 v;
                if (b.isComposite)
                {
                    Dictionary<string, float2> parts = s_compositeParts;   // reused every frame
                    parts.Clear();
                    for (int j = i + 1; j < bindings.Count && bindings[j].isPartOfComposite; j++)
                    {
                        InputBinding part = bindings[j];
                        if (!InputSystem.InMask(part.groups, mask)) continue;
                        float2 pv = InputSystem.ApplyProcessors(part.processors, InputControls.Value(part));
                        if (!parts.TryGetValue(part.name, out float2 cur) || math.length(pv) > math.length(cur)) parts[part.name] = pv;
                    }
                    v = Composite(b.path, parts);
                }
                else
                {
                    if (!InputSystem.InMask(b.groups, mask)) continue;
                    v = InputSystem.ApplyProcessors(b.processors, InputControls.Value(b));
                }
                float m = math.length(v);
                if (m > bestMag) { best = v; bestMag = m; }
            }
            return best;
        }

        static readonly Dictionary<string, float2> s_compositeParts = new(StringComparer.OrdinalIgnoreCase);

        static float2 Composite(string kind, Dictionary<string, float2> p)
        {
            float Get(string n) => p.TryGetValue(n, out float2 v) ? v.x : 0f;
            int paren = kind.IndexOf('(');
            switch (paren >= 0 ? kind[..paren] : kind)
            {
                case "2DVector":
                case "Dpad":
                {
                    var v = new float2(Get("right") - Get("left"), Get("up") - Get("down"));
                    return math.length(v) > 1f ? math.normalizesafe(v) : v;
                }
                case "1DAxis":
                case "Axis":
                    return new float2(Get("positive") - Get("negative"), 0);
                case "ButtonWithOneModifier":
                case "OneModifier":
                    return Get("modifier") >= InputSystem.pressPoint ? new float2(Get("button"), 0) : default;
                default:
                    return default;
            }
        }
    }

    public sealed class RebindingOperation
    {
        readonly InputAction _action;
        readonly int _binding;
        Action<RebindingOperation>? _complete, _cancel;
        readonly HashSet<string> _exclude = new(StringComparer.OrdinalIgnoreCase) { "<Mouse>/position", "<Mouse>/delta" };
        string _cancelPath = "<Keyboard>/escape";
        public string? selectedControl { get; private set; }
        public bool completed { get; private set; }
        public bool canceled { get; private set; }
        public InputAction action => _action;

        internal RebindingOperation(InputAction action, int binding) { _action = action; _binding = binding; }
        public RebindingOperation WithControlsExcluding(string path) { _exclude.Add(path); return this; }
        public RebindingOperation WithCancelingThrough(string path) { _cancelPath = path; return this; }
        public RebindingOperation OnComplete(Action<RebindingOperation> cb) { _complete = cb; return this; }
        public RebindingOperation OnCancel(Action<RebindingOperation> cb) { _cancel = cb; return this; }
        public RebindingOperation Start() { InputSystem.StartRebind(this); return this; }
        public void Cancel() { canceled = true; InputSystem.StopRebind(this); _cancel?.Invoke(this); }
        public void Dispose() => InputSystem.StopRebind(this);

        // Waits for a control to be pressed; the first one becomes the binding override.
        internal bool Poll()
        {
            if (InputControls.Value(_cancelPath).x >= InputSystem.pressPoint) { Cancel(); return true; }
            foreach (string path in InputControls.AllControls())
            {
                if (_exclude.Contains(path) || path.Equals(_cancelPath, StringComparison.OrdinalIgnoreCase)) continue;
                if (!InputControls.IsButton(path) && !path.Contains("Stick")) continue;
                if (math.length(InputControls.Value(path)) < 0.6f) continue;
                selectedControl = path;
                _action.ApplyBindingOverride(_binding, path);
                completed = true;
                _complete?.Invoke(this);
                return true;
            }
            return false;
        }
    }

    public sealed class InputActionMap
    {
        public string name = "";
        public readonly List<InputAction> actions = new();
        public InputActionAsset? asset { get; internal set; }
        public bool enabled => actions.Count > 0 && actions.All(a => a.enabled);

        public InputActionMap() { }
        public InputActionMap(string name) { this.name = name; }

        public InputAction AddAction(string name, InputActionType type = InputActionType.Button, string? binding = null, string expectedControlType = "Button")
        {
            var a = new InputAction(name, type, binding) { expectedControlType = expectedControlType, actionMap = this };
            actions.Add(a);
            return a;
        }

        public InputAction? FindAction(string actionName) => actions.FirstOrDefault(a => a.name.Equals(actionName, StringComparison.OrdinalIgnoreCase));
        public InputAction this[string actionName] => FindAction(actionName) ?? throw new KeyNotFoundException($"No action '{actionName}' in map '{name}'");
        public void Enable() { foreach (InputAction a in actions) a.Enable(); }
        public void Disable() { foreach (InputAction a in actions) a.Disable(); }
    }

    public sealed class InputControlScheme
    {
        public string name = "";
        public string bindingGroup = "";
        public List<string> devices = new();
    }

    public sealed class InputActionAsset
    {
        public string name = "";
        public readonly List<InputActionMap> actionMaps = new();
        public readonly List<InputControlScheme> controlSchemes = new();
        // Only bindings in this group (control scheme) are used; null = all.
        public string? bindingMask
        {
            get => _mask;
            set { _mask = value; InputSystem.SetMask(this, value); }
        }
        string? _mask;

        public InputActionMap? FindActionMap(string mapName) => actionMaps.FirstOrDefault(m => m.name.Equals(mapName, StringComparison.OrdinalIgnoreCase));

        // "Map/Action" or just "Action" (first match).
        public InputAction? FindAction(string path)
        {
            int slash = path.IndexOf('/');
            if (slash > 0) return FindActionMap(path[..slash])?.FindAction(path[(slash + 1)..]);
            foreach (InputActionMap m in actionMaps)
                if (m.FindAction(path) is { } a) return a;
            return null;
        }

        public InputAction this[string path] => FindAction(path) ?? throw new KeyNotFoundException($"No action '{path}'");
        public void Enable() { foreach (InputActionMap m in actionMaps) m.Enable(); }
        public void Disable() { foreach (InputActionMap m in actionMaps) m.Disable(); }

        // Binding overrides as JSON (persist with PlayerPrefs).
        public string SaveBindingOverridesAsJson()
        {
            using var ms = new MemoryStream();
            using (var w = new Utf8JsonWriter(ms, new JsonWriterOptions { Encoder = System.Text.Encodings.Web.JavaScriptEncoder.UnsafeRelaxedJsonEscaping }))
            {
                w.WriteStartArray();
                foreach (InputActionMap m in actionMaps)
                    foreach (InputAction a in m.actions)
                        for (int i = 0; i < a.bindings.Count; i++)
                            if (!string.IsNullOrEmpty(a.bindings[i].overridePath))
                            {
                                w.WriteStartObject();
                                w.WriteString("action", m.name + "/" + a.name);
                                w.WriteNumber("index", i);
                                w.WriteString("path", a.bindings[i].overridePath);
                                w.WriteEndObject();
                            }
                w.WriteEndArray();
            }
            return Encoding.UTF8.GetString(ms.ToArray());
        }

        public void LoadBindingOverridesFromJson(string json)
        {
            using JsonDocument doc = JsonDocument.Parse(json);
            foreach (JsonElement e in doc.RootElement.EnumerateArray())
                FindAction(e.GetProperty("action").GetString() ?? "")?.ApplyBindingOverride(e.GetProperty("index").GetInt32(), e.GetProperty("path").GetString() ?? "");
        }

        // ---- files ----
        public static InputActionAsset FromJson(string json)
        {
            var asset = new InputActionAsset();
            using JsonDocument doc = JsonDocument.Parse(json, new JsonDocumentOptions { AllowTrailingCommas = true, CommentHandling = JsonCommentHandling.Skip });
            JsonElement root = doc.RootElement;
            string S(JsonElement e, string k, string def = "") => e.TryGetProperty(k, out JsonElement v) && v.ValueKind == JsonValueKind.String ? v.GetString() ?? def : def;
            asset.name = S(root, "name");
            if (root.TryGetProperty("maps", out JsonElement maps))
                foreach (JsonElement m in maps.EnumerateArray())
                {
                    var map = new InputActionMap(S(m, "name")) { asset = asset };
                    if (m.TryGetProperty("actions", out JsonElement acts))
                        foreach (JsonElement a in acts.EnumerateArray())
                        {
                            var action = new InputAction
                            {
                                name = S(a, "name"),
                                type = Enum.TryParse(S(a, "type", "Button"), out InputActionType t) ? t : InputActionType.Button,
                                expectedControlType = S(a, "expectedControlType", "Button"),
                                processors = S(a, "processors"),
                                interactions = S(a, "interactions"),
                                actionMap = map,
                            };
                            map.actions.Add(action);
                        }
                    if (m.TryGetProperty("bindings", out JsonElement binds))
                        foreach (JsonElement b in binds.EnumerateArray())
                        {
                            InputAction? action = map.FindAction(S(b, "action"));
                            if (action == null) continue;
                            action.bindings.Add(new InputBinding
                            {
                                name = S(b, "name"),
                                path = S(b, "path"),
                                processors = S(b, "processors"),
                                interactions = S(b, "interactions"),
                                groups = S(b, "groups"),
                                isComposite = b.TryGetProperty("isComposite", out JsonElement c) && c.ValueKind == JsonValueKind.True,
                                isPartOfComposite = b.TryGetProperty("isPartOfComposite", out JsonElement pc) && pc.ValueKind == JsonValueKind.True,
                            });
                        }
                    asset.actionMaps.Add(map);
                }
            if (root.TryGetProperty("controlSchemes", out JsonElement schemes))
                foreach (JsonElement s in schemes.EnumerateArray())
                {
                    var scheme = new InputControlScheme { name = S(s, "name"), bindingGroup = S(s, "bindingGroup") };
                    if (scheme.bindingGroup.Length == 0) scheme.bindingGroup = scheme.name;
                    if (s.TryGetProperty("devices", out JsonElement devs))
                        foreach (JsonElement d in devs.EnumerateArray())
                            scheme.devices.Add(d.ValueKind == JsonValueKind.String ? d.GetString() ?? "" : S(d, "devicePath"));
                    asset.controlSchemes.Add(scheme);
                }
            return asset;
        }

        // Loads "Assets/.../X.inputactions" (path relative to the project).
        public static InputActionAsset Load(string projectRelativePath)
        {
            string root = Path.GetDirectoryName(Application.dataPath.TrimEnd('/', '\\')) ?? "";
            string full = Path.Combine(root, projectRelativePath);
            string json = ZEngine.Interop.Native.VfsReadText(full) ?? File.ReadAllText(full);
            var asset = FromJson(json);
            if (asset.name.Length == 0) asset.name = Path.GetFileNameWithoutExtension(projectRelativePath);
            return asset;
        }
    }

    // ------------------------------------------------------------------ system
    public static class InputSystem
    {
        // Actuation threshold for buttons (and axes used as buttons).
        public static float pressPoint = 0.5f;
        public static float defaultDeadzoneMin = 0.125f, defaultDeadzoneMax = 0.925f;

        static readonly List<InputAction> s_enabled = new();
        static readonly Dictionary<InputActionAsset, string?> s_masks = new();
        static readonly List<RebindingOperation> s_rebinds = new();

        internal static void Register(InputAction a) { if (!s_enabled.Contains(a)) s_enabled.Add(a); }
        internal static void Unregister(InputAction a) => s_enabled.Remove(a);
        internal static void SetMask(InputActionAsset asset, string? mask) => s_masks[asset] = mask;
        internal static void StartRebind(RebindingOperation op) { if (!s_rebinds.Contains(op)) s_rebinds.Add(op); }
        internal static void StopRebind(RebindingOperation op) => s_rebinds.Remove(op);

        internal static bool InMask(string groups, string? mask)
        {
            if (string.IsNullOrEmpty(mask) || string.IsNullOrEmpty(groups)) return true;
            foreach (string g in SplitCached(groups))
                if (g.Equals(mask, StringComparison.OrdinalIgnoreCase)) return true;
            return false;
        }

        // Binding strings ("Keyboard;Gamepad", "invert;scale(factor=2)") are split and parsed once, not every frame.
        static readonly Dictionary<string, string[]> s_splits = new();
        static readonly Dictionary<string, (string name, Dictionary<string, float> args)> s_parsed = new();
        static readonly Dictionary<string, float> s_noArgs = new(StringComparer.OrdinalIgnoreCase);

        static string[] SplitCached(string list)
        {
            if (!s_splits.TryGetValue(list, out string[]? parts))
            {
                parts = list.Split(';', StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries);
                if (s_splits.Count < 1024) s_splits[list] = parts;
            }
            return parts;
        }

        // Called by the engine once per frame (before Update): evaluates every enabled action and fires its events.
        internal static void Update()
        {
            if (s_rebinds.Count == 0 && s_enabled.Count == 0) return;
            float now = Time.time;
            for (int i = s_rebinds.Count - 1; i >= 0; i--)
                if (s_rebinds[i].Poll()) s_rebinds.RemoveAt(Math.Min(i, s_rebinds.Count - 1));
            s_updating.Clear();
            s_updating.AddRange(s_enabled);   // actions may be enabled or disabled by the callbacks
            foreach (InputAction a in s_updating)
            {
                string? mask = null;
                if (a.actionMap?.asset is { } asset) s_masks.TryGetValue(asset, out mask);
                a.Update(now, mask);
            }
        }

        static readonly List<InputAction> s_updating = new();

        // Clears every action and simulated control (used when Play mode ends).
        internal static void Reset()
        {
            s_enabled.Clear();
            s_masks.Clear();
            s_rebinds.Clear();
            InputControls.Simulated.Clear();
        }

        // Test hook: pretend a control has a value until cleared.
        public static void SetSimulatedValue(string controlPath, float2 value) => InputControls.Simulated[controlPath] = value;
        public static void SetSimulatedValue(string controlPath, float value) => InputControls.Simulated[controlPath] = new float2(value, 0);
        public static void ClearSimulatedValues() => InputControls.Simulated.Clear();

        // The first entry of an interaction or processor list: name and numeric arguments (cached; do not modify).
        internal static (string name, Dictionary<string, float> args) ParseFirst(string list)
        {
            if (string.IsNullOrWhiteSpace(list)) return ("", s_noArgs);
            if (s_parsed.TryGetValue(list, out var cached)) return cached;
            var parsed = ParseFirstUncached(list);
            if (s_parsed.Count < 1024) s_parsed[list] = parsed;
            return parsed;
        }

        static (string name, Dictionary<string, float> args) ParseFirstUncached(string list)
        {
            var args = new Dictionary<string, float>(StringComparer.OrdinalIgnoreCase);
            string first = list.Split(';')[0].Trim();
            int open = first.IndexOf('(');
            string name = open >= 0 ? first[..open] : first;
            if (open >= 0)
                foreach (string kv in first[(open + 1)..].TrimEnd(')').Split(',', StringSplitOptions.RemoveEmptyEntries))
                {
                    string[] p = kv.Split('=');
                    if (p.Length == 2 && float.TryParse(p[1].Trim(), NumberStyles.Float, CultureInfo.InvariantCulture, out float f)) args[p[0].Trim()] = f;
                }
            return (name.Trim(), args);
        }

        internal static float2 ApplyProcessors(string list, float2 v)
        {
            if (string.IsNullOrWhiteSpace(list)) return v;
            foreach (string item in SplitCached(list))
            {
                var (name, args) = ParseFirst(item);
                float A(string k, float def) => args.TryGetValue(k, out float x) ? x : def;
                switch (name)
                {
                    case "invert": v = new float2(-v.x, -v.y); break;
                    case "invertVector2": v = new float2(A("invertX", 1) != 0 ? -v.x : v.x, A("invertY", 1) != 0 ? -v.y : v.y); break;
                    case "scale": v *= A("factor", 1); break;
                    case "scaleVector2": v = new float2(v.x * A("x", 1), v.y * A("y", 1)); break;
                    case "normalize": v = math.length(v) > 1e-6f ? math.normalizesafe(v) : v; break;
                    case "clamp": v = new float2(math.clamp(v.x, A("min", 0), A("max", 1)), v.y); break;
                    case "axisDeadzone":
                    {
                        float min = A("min", defaultDeadzoneMin), max = A("max", defaultDeadzoneMax), a = Math.Abs(v.x);
                        v = new float2(a < min ? 0 : Math.Sign(v.x) * math.saturate((a - min) / (max - min)), v.y);
                        break;
                    }
                    case "stickDeadzone":
                    case "deadzone":
                    {
                        float min = A("min", defaultDeadzoneMin), max = A("max", defaultDeadzoneMax), m = math.length(v);
                        v = m < min ? default : math.normalizesafe(v) * math.saturate((m - min) / (max - min));
                        break;
                    }
                }
            }
            return v;
        }
    }
}
