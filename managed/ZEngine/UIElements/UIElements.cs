using System;
using System.Collections;
using System.Collections.Generic;
using System.Globalization;
using System.Linq;
using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;
using ZEngine.Interop;

// UI Toolkit for scripts (FR-UIS-02): VisualElement trees, USS styles, UXML documents, events and controls.
// Elements are native objects; these classes are thin handles. Event callbacks run synchronously from the native
// dispatcher, so StopPropagation / PreventDefault work.
namespace ZEngine.UIElements
{
    // ------------------------------------------------------------------ native glue
    internal static class UITK
    {
        internal static string H(uint h) => h.ToString(CultureInfo.InvariantCulture);
        static readonly Dictionary<uint, VisualElement> s_wrappers = new();

        internal static uint Create(string type) => (uint)Native.ServiceValue("uitk.create", type, "");
        // BinaryOp 20 reads live native state. Long arguments and older hosts use the JSON service.
        internal static unsafe int Fast(uint h, uint action, string? a, string? b = null)
        {
            if (Native.Api.BinaryOp == null || a == null || a.Contains('\0') || b?.Contains('\0') == true) return 0;
            byte* x = stackalloc byte[256];
            byte* y = stackalloc byte[256];
            if (!Native.TryUtf8(a, new Span<byte>(x, 256)) || !Native.TryUtf8(b, new Span<byte>(y, 256))) return 0;
            uint* request = stackalloc uint[2] { h, action };
            return Native.Api.BinaryOp(20, x, y, (byte*)request, 8, null, 0);
        }

        internal static unsafe string LabelText(uint h, string previous)
        {
            if (Native.Api.BinaryOp != null)
            {
                uint* request = stackalloc uint[2] { h, 0 };
                byte* bytes = stackalloc byte[512];
                int n = Native.Api.BinaryOp(20, null, null, (byte*)request, 8, bytes, 512);
                if (n == 1) return "";
                if (n > 1 && n <= 512)
                {
                    Span<char> chars = stackalloc char[n - 1];
                    int count = Encoding.UTF8.GetChars(new ReadOnlySpan<byte>(bytes, n - 1), chars);
                    return chars[..count].SequenceEqual(previous) ? previous : new string(chars[..count]);
                }
            }
            return GetString(h, "text");
        }

        internal static JsonElement Get(uint h, string key)
        {
            string s = Native.ServiceStringLarge("uitk.get", H(h), key);
            if (string.IsNullOrEmpty(s)) return default;
            using var doc = JsonDocument.Parse(s);
            return doc.RootElement.Clone();
        }
        internal static bool Set(uint h, string key, JsonNode? value)
        {
            var o = new JsonObject { ["k"] = key, ["v"] = value };
            return Native.ServiceValue("uitk.set", H(h), o.ToJsonString()) != 0;
        }
        internal static string GetString(uint h, string key) { var e = Get(h, key); return e.ValueKind == JsonValueKind.String ? e.GetString() ?? "" : ""; }
        internal static bool GetBool(uint h, string key) => Get(h, key).ValueKind == JsonValueKind.True;
        internal static float GetFloat(uint h, string key) { var e = Get(h, key); return e.ValueKind == JsonValueKind.Number ? e.GetSingle() : 0f; }
        internal static int GetInt(uint h, string key) { var e = Get(h, key); return e.ValueKind == JsonValueKind.Number ? (int)e.GetDouble() : 0; }
        internal static Rect GetRect(uint h, string key)
        {
            var e = Get(h, key);
            return e.ValueKind == JsonValueKind.Array ? new Rect(e[0].GetSingle(), e[1].GetSingle(), e[2].GetSingle(), e[3].GetSingle()) : default;
        }

        internal static void Register(VisualElement e) => s_wrappers[e.handle] = e;
        internal static void Reset() { s_wrappers.Clear(); Scheduler.Clear(); }

        // Existing wrapper, or a new one of the class matching the native type.
        internal static VisualElement? Wrap(uint h, string? type = null)
        {
            if (h == 0) return null;
            if (s_wrappers.TryGetValue(h, out var w)) return w;
            type ??= Native.ServiceStringLarge("uitk.type", H(h), "");
            if (string.IsNullOrEmpty(type)) return null;
            return Factory(type, h);
        }
        internal static List<VisualElement> WrapList(JsonElement arr)
        {
            var list = new List<VisualElement>();
            if (arr.ValueKind != JsonValueKind.Array) return list;
            foreach (var item in arr.EnumerateArray())
                if (Wrap(item[0].GetUInt32(), item[1].GetString()) is { } v) list.Add(v);
            return list;
        }
        internal static JsonElement Call(string service, uint h, string v)
        {
            string s = Native.ServiceStringLarge(service, H(h), v);
            if (string.IsNullOrEmpty(s)) return default;
            using var doc = JsonDocument.Parse(s);
            return doc.RootElement.Clone();
        }

        static VisualElement Factory(string type, uint h) => type switch
        {
            "Label" => new Label(h),
            "Button" => new Button(h),
            "TextElement" => new TextElement(h),
            "Image" => new Image(h),
            "Box" => new Box(h),
            "GroupBox" => new GroupBox(h),
            "HelpBox" => new HelpBox(h),
            "TemplateContainer" => new TemplateContainer(h),
            "Toggle" => new Toggle(h),
            "TextField" => new TextField(h),
            "IntegerField" => new IntegerField(h),
            "FloatField" => new FloatField(h),
            "Slider" => new Slider(h),
            "SliderInt" => new SliderInt(h),
            "ProgressBar" => new ProgressBar(h),
            "Foldout" => new Foldout(h),
            "ScrollView" => new ScrollView(h),
            "ListView" => new ListView(h),
            "DropdownField" => new DropdownField(h),
            "RadioButtonGroup" => new RadioButtonGroup(h),
            "Vector2Field" => new Vector2Field(h),
            "Vector3Field" => new Vector3Field(h),
            "ColorField" => new ColorField(h),
            "TabView" => new TabView(h),
            "Tab" => new Tab(h),
            _ => new VisualElement(h),
        };

        // ---- JSON <-> values
        internal static JsonNode? ToNode(object? v) => v switch
        {
            null => null,
            string s => JsonValue.Create(s),
            bool b => JsonValue.Create(b),
            int i => JsonValue.Create(i),
            long l => JsonValue.Create(l),
            float f => JsonValue.Create(f),
            double d => JsonValue.Create(d),
            float2 v2 => new JsonArray(v2.x, v2.y),
            float3 v3 => new JsonArray(v3.x, v3.y, v3.z),
            Color c => new JsonArray(c.r, c.g, c.b, c.a),
            IEnumerable<string> list => new JsonArray(list.Select(x => (JsonNode?)JsonValue.Create(x)).ToArray()),
            IEnumerable<int> ints => new JsonArray(ints.Select(x => (JsonNode?)JsonValue.Create(x)).ToArray()),
            Enum e => JsonValue.Create(Convert.ToInt32(e, CultureInfo.InvariantCulture)),
            _ => JsonValue.Create(v.ToString()),
        };

        internal static T FromJson<T>(JsonElement e)
        {
            object? r = null;
            Type t = typeof(T);
            if (t == typeof(string)) r = e.ValueKind == JsonValueKind.String ? e.GetString() : e.ValueKind == JsonValueKind.Undefined ? "" : e.ToString();
            else if (t == typeof(bool)) r = e.ValueKind == JsonValueKind.True;
            else if (t == typeof(int)) r = e.ValueKind == JsonValueKind.Number ? (int)Math.Round(e.GetDouble()) : 0;
            else if (t == typeof(long)) r = e.ValueKind == JsonValueKind.Number ? (long)Math.Round(e.GetDouble()) : 0L;
            else if (t == typeof(float)) r = e.ValueKind == JsonValueKind.Number ? e.GetSingle() : 0f;
            else if (t == typeof(double)) r = e.ValueKind == JsonValueKind.Number ? e.GetDouble() : 0.0;
            else if (t == typeof(float2)) r = e.ValueKind == JsonValueKind.Array && e.GetArrayLength() >= 2 ? new float2(e[0].GetSingle(), e[1].GetSingle()) : default(float2);
            else if (t == typeof(float3)) r = e.ValueKind == JsonValueKind.Array && e.GetArrayLength() >= 3 ? new float3(e[0].GetSingle(), e[1].GetSingle(), e[2].GetSingle()) : default(float3);
            else if (t == typeof(Color)) r = e.ValueKind == JsonValueKind.Array && e.GetArrayLength() >= 3
                                                  ? new Color(e[0].GetSingle(), e[1].GetSingle(), e[2].GetSingle(), e.GetArrayLength() > 3 ? e[3].GetSingle() : 1f) : default(Color);
            return r is T ok ? ok : default!;
        }

        // Event names matching `EVENTS` in `zengine-engine/src/bridge/uitk.rs` (index = UitkEventData.EventType).
        internal static readonly string[] EventNames =
        {
            "PointerDown", "PointerUp", "PointerMove", "PointerEnter", "PointerLeave",
            "Click", "Wheel", "KeyDown", "KeyUp", "TextInput",
            "FocusIn", "FocusOut", "Change", "AttachToPanel", "DetachFromPanel",
            "GeometryChanged", "ContextClick", "Submit", "DragUpdated", "DragPerform",
        };

        internal static int EventTypeId(string name)
        {
            for (int i = 0; i < EventNames.Length; i++)
                if (EventNames[i] == name) return i;
            return -1;
        }

        // ---- events from native code (binary ManagedApi.UitkEvent; no JSON for non-Change events)
        internal static unsafe int DispatchEventFast(in UitkEventData data, byte* prevJson, byte* newJson)
        {
            if (!s_wrappers.TryGetValue(data.Handle, out var el)) return 0;
            bool trickleHook = data.Trickle != 0;
            int eventType = data.EventType;
            var callbacks = el.RawCallbacks;
            int count = callbacks.Count;
            if (count == 0) return 0;

            bool stop = false, prevent = false;
            VisualElement? target = null;
            bool targetResolved = false;

            // Fast path for the common single-callback element (zero snapshot allocation).
            if (count == 1)
            {
                var reg = callbacks[0];
                if (reg.nativeTypeId == eventType && reg.trickle == trickleHook)
                {
                    EventBase evt = reg.create();
                    evt.ReadFast(in data, prevJson, newJson);
                    evt.target = Wrap(data.Target);
                    evt.currentTarget = el;
                    evt.propagationPhase = (PropagationPhase)data.Phase;
                    reg.invoke(evt);
                    stop = evt.isPropagationStopped;
                    prevent = evt.isDefaultPrevented;
                }
                return (stop ? 1 : 0) | (prevent ? 2 : 0);
            }

            // Snapshot matching registrations so handlers can safely add/remove callbacks.
            var snapshot = el.MatchRegistrations(eventType, trickleHook);
            if (snapshot == null) return 0;
            for (int i = 0; i < snapshot.Length; i++)
            {
                var reg = snapshot[i];
                EventBase evt = reg.create();
                evt.ReadFast(in data, prevJson, newJson);
                if (!targetResolved) { target = Wrap(data.Target); targetResolved = true; }
                evt.target = target;
                evt.currentTarget = el;
                evt.propagationPhase = (PropagationPhase)data.Phase;
                reg.invoke(evt);
                stop |= evt.isPropagationStopped;
                prevent |= evt.isDefaultPrevented;
                if (evt.isImmediatePropagationStopped) break;
            }
            return (stop ? 1 : 0) | (prevent ? 2 : 0);
        }

        internal static unsafe uint ListOpFast(int op, uint handle, uint itemHandle, int index, int* sel, int selLen)
        {
            if (Wrap(handle) is not ListView lv) return 0;
            switch (op)
            {
                case 0: // makeItem
                    if (lv.makeItem == null) return 0;
                    return lv.makeItem().handle;
                case 1: // bindItem
                    if (lv.bindItem != null && Wrap(itemHandle) is { } item)
                        lv.bindItem(item, index);
                    return 0;
                case 2: // selectionChanged
                case 3: // itemsChosen
                {
                    var list = new List<int>(selLen > 0 ? selLen : 0);
                    if (sel != null)
                        for (int i = 0; i < selLen; i++) list.Add(sel[i]);
                    if (op == 3) lv.RaiseChosen(list);
                    else lv.RaiseSelection(list);
                    return 0;
                }
                default:
                    return 0;
            }
        }

        // ---- legacy JSON events from native code (Lifecycle.Call "uitkEvent")
        internal static string DispatchEvent(JsonElement root)
        {
            uint h = root.GetProperty("h").GetUInt32();
            if (!s_wrappers.TryGetValue(h, out var el)) return "{}";
            string type = root.GetProperty("type").GetString() ?? "";
            int phase = root.GetProperty("phase").GetInt32();
            bool trickleHook = root.TryGetProperty("trickle", out var tk) && tk.ValueKind == JsonValueKind.True;
            bool stop = false, prevent = false;
            foreach (var reg in el.Registrations(type))
            {
                // Each native hook (trickle-down or bubble-up) runs the handlers registered for its phase.
                if (reg.trickle != trickleHook) continue;
                EventBase evt = reg.factory(root);
                evt.target = Wrap(root.GetProperty("target").GetUInt32());
                evt.currentTarget = el;
                evt.propagationPhase = (PropagationPhase)phase;
                reg.invoke(evt);
                stop |= evt.isPropagationStopped;
                prevent |= evt.isDefaultPrevented;
                if (evt.isImmediatePropagationStopped) break;
            }
            return stop || prevent ? "{\"stop\":" + (stop ? "true" : "false") + ",\"prevent\":" + (prevent ? "true" : "false") + "}" : "{}";
        }

        internal static string MakeItem(JsonElement root)
        {
            if (Wrap(root.GetProperty("h").GetUInt32()) is not ListView lv || lv.makeItem == null) return "{}";
            VisualElement item = lv.makeItem();
            return "{\"e\":" + item.handle + "}";
        }

        internal static string BindItem(JsonElement root)
        {
            if (Wrap(root.GetProperty("h").GetUInt32()) is ListView lv && Wrap(root.GetProperty("e").GetUInt32()) is { } item)
                lv.bindItem?.Invoke(item, root.GetProperty("i").GetInt32());
            return "{}";
        }

        internal static string Selection(JsonElement root)
        {
            if (Wrap(root.GetProperty("h").GetUInt32()) is not ListView lv) return "{}";
            var sel = root.GetProperty("sel").EnumerateArray().Select(x => x.GetInt32()).ToList();
            if (root.GetProperty("chosen").GetBoolean()) lv.RaiseChosen(sel);
            else lv.RaiseSelection(sel);
            return "{}";
        }

        // Per-frame: scheduled items.
        static int s_frame = -1;
        internal static void Pump()
        {
            if (Scheduler.IsEmpty) return;
            int frame = Time.frameCount;
            if (frame == s_frame) return;
            s_frame = frame;
            Scheduler.Tick();
        }
    }

    // ------------------------------------------------------------------ events
    public enum PropagationPhase { None = 0, TrickleDown = 1, AtTarget = 2, BubbleUp = 3 }
    public enum TrickleDown { NoTrickleDown, TrickleDown }
    [Flags] public enum EventModifiers { None = 0, Shift = 1, Control = 2, Alt = 4 }
    public delegate void EventCallback<in TEvent>(TEvent evt);

    public abstract class EventBase
    {
        public VisualElement? target { get; internal set; }
        public VisualElement? currentTarget { get; internal set; }
        public PropagationPhase propagationPhase { get; internal set; }
        public bool isPropagationStopped { get; private set; }
        public bool isImmediatePropagationStopped { get; private set; }
        public bool isDefaultPrevented { get; private set; }
        public void StopPropagation() => isPropagationStopped = true;
        public void StopImmediatePropagation() { isPropagationStopped = true; isImmediatePropagationStopped = true; }
        public void PreventDefault() => isDefaultPrevented = true;
        internal virtual void Read(JsonElement e) { }
        internal virtual unsafe void ReadFast(in UitkEventData data, byte* prevJson, byte* newJson) { }
    }

    public abstract class PointerEventBase : EventBase
    {
        public float3 position { get; private set; }
        public float3 localPosition { get; private set; }
        public float3 deltaPosition { get; private set; }
        public int button { get; private set; }
        public int clickCount { get; private set; }
        public EventModifiers modifiers { get; private set; }
        public bool shiftKey => (modifiers & EventModifiers.Shift) != 0;
        public bool ctrlKey => (modifiers & EventModifiers.Control) != 0;
        public bool altKey => (modifiers & EventModifiers.Alt) != 0;
        internal override void Read(JsonElement e)
        {
            var p = e.GetProperty("pos");
            var l = e.GetProperty("local");
            var d = e.GetProperty("delta");
            position = new float3(p[0].GetSingle(), p[1].GetSingle(), 0);
            localPosition = new float3(l[0].GetSingle(), l[1].GetSingle(), 0);
            deltaPosition = new float3(d[0].GetSingle(), d[1].GetSingle(), 0);
            button = e.GetProperty("button").GetInt32();
            clickCount = e.GetProperty("clicks").GetInt32();
            modifiers = (EventModifiers)e.GetProperty("mods").GetInt32();
        }
        internal override unsafe void ReadFast(in UitkEventData data, byte* prevJson, byte* newJson)
        {
            position = new float3(data.PosX, data.PosY, 0);
            localPosition = new float3(data.LocalX, data.LocalY, 0);
            deltaPosition = new float3(data.DeltaX, data.DeltaY, 0);
            button = data.Button;
            clickCount = data.Clicks;
            modifiers = (EventModifiers)data.Mods;
        }
    }
    public sealed class PointerDownEvent : PointerEventBase { }
    public sealed class PointerUpEvent : PointerEventBase { }
    public sealed class PointerMoveEvent : PointerEventBase { }
    public sealed class PointerEnterEvent : PointerEventBase { }
    public sealed class PointerLeaveEvent : PointerEventBase { }
    public sealed class ClickEvent : PointerEventBase { }
    public sealed class ContextClickEvent : PointerEventBase { }
    public sealed class WheelEvent : PointerEventBase { public float3 delta => deltaPosition; }

    public abstract class KeyboardEventBase : EventBase
    {
        public KeyCode keyCode { get; private set; }
        public char character { get; private set; }
        public EventModifiers modifiers { get; private set; }
        public bool shiftKey => (modifiers & EventModifiers.Shift) != 0;
        public bool ctrlKey => (modifiers & EventModifiers.Control) != 0;
        public bool altKey => (modifiers & EventModifiers.Alt) != 0;
        internal override void Read(JsonElement e)
        {
            keyCode = (KeyCode)e.GetProperty("key").GetInt32();
            character = (char)e.GetProperty("char").GetInt32();
            modifiers = (EventModifiers)e.GetProperty("mods").GetInt32();
        }
        internal override unsafe void ReadFast(in UitkEventData data, byte* prevJson, byte* newJson)
        {
            keyCode = (KeyCode)data.Key;
            character = (char)data.Character;
            modifiers = (EventModifiers)data.Mods;
        }
    }
    public sealed class KeyDownEvent : KeyboardEventBase { }
    public sealed class KeyUpEvent : KeyboardEventBase { }
    public sealed class FocusInEvent : EventBase { }
    public sealed class FocusOutEvent : EventBase { }
    public sealed class AttachToPanelEvent : EventBase { }
    public sealed class DetachFromPanelEvent : EventBase { }
    public sealed class GeometryChangedEvent : EventBase
    {
        public Rect newRect { get; private set; }
        internal override void Read(JsonElement e)
        {
            if (e.TryGetProperty("rect", out var r)) newRect = new Rect(r[0].GetSingle(), r[1].GetSingle(), r[2].GetSingle(), r[3].GetSingle());
        }
        internal override unsafe void ReadFast(in UitkEventData data, byte* prevJson, byte* newJson)
        {
            newRect = new Rect(data.RectX, data.RectY, data.RectW, data.RectH);
        }
    }
    public sealed class ChangeEvent<T> : EventBase
    {
        public T previousValue { get; private set; } = default!;
        public T newValue { get; private set; } = default!;
        internal override void Read(JsonElement e)
        {
            previousValue = UITK.FromJson<T>(e.GetProperty("prev"));
            newValue = UITK.FromJson<T>(e.GetProperty("new"));
        }
        internal override unsafe void ReadFast(in UitkEventData data, byte* prevJson, byte* newJson)
        {
            if (prevJson != null)
            {
                using var doc = JsonDocument.Parse(Native.FromUtf8(prevJson));
                previousValue = UITK.FromJson<T>(doc.RootElement);
            }
            if (newJson != null)
            {
                using var doc = JsonDocument.Parse(Native.FromUtf8(newJson));
                newValue = UITK.FromJson<T>(doc.RootElement);
            }
        }
    }

    // ------------------------------------------------------------------ styles
    public enum LengthUnit { Pixel, Percent }
    public enum StyleKeyword { Undefined, Null, Auto, None, Initial }
    public struct Length
    {
        public float value;
        public LengthUnit unit;
        public Length(float v, LengthUnit u = LengthUnit.Pixel) { value = v; unit = u; }
        public static Length Percent(float v) => new(v, LengthUnit.Percent);
        public static implicit operator Length(float v) => new(v);
        internal string Uss => unit == LengthUnit.Percent ? F(value) + "%" : F(value) + "px";
        static string F(float v) => v.ToString("R", CultureInfo.InvariantCulture);
    }
    public struct StyleLength
    {
        internal string uss;
        public static implicit operator StyleLength(float v) => new() { uss = new Length(v).Uss };
        public static implicit operator StyleLength(Length l) => new() { uss = l.Uss };
        public static implicit operator StyleLength(StyleKeyword k) => new() { uss = k == StyleKeyword.Auto ? "auto" : k == StyleKeyword.None ? "none" : "" };
    }
    public struct StyleFloat
    {
        internal string uss;
        public static implicit operator StyleFloat(float v) => new() { uss = v.ToString("R", CultureInfo.InvariantCulture) };
        public static implicit operator StyleFloat(StyleKeyword k) => new() { uss = "" };
    }
    public struct StyleColor
    {
        internal string uss;
        public static implicit operator StyleColor(Color c) => new()
        {
            uss = string.Format(CultureInfo.InvariantCulture, "rgba({0}, {1}, {2}, {3})", (int)math.round(c.r * 255), (int)math.round(c.g * 255), (int)math.round(c.b * 255), c.a)
        };
        public static implicit operator StyleColor(StyleKeyword k) => new() { uss = "" };
    }
    public struct StyleEnum<T> where T : struct, Enum
    {
        internal string uss;
        public StyleEnum(T v) { uss = Style.EnumUss(v); }
        public static implicit operator StyleEnum<T>(T v) => new(v);
        public static implicit operator StyleEnum<T>(StyleKeyword k) => new() { uss = "" };
    }
    public struct StyleBackground
    {
        internal string uss;
        public static implicit operator StyleBackground(string projectPath) => new() { uss = string.IsNullOrEmpty(projectPath) ? "none" : "url('" + projectPath + "')" };
        public static implicit operator StyleBackground(StyleKeyword k) => new() { uss = "none" };
    }

    public enum DisplayStyle { Flex, None }
    public enum Visibility { Visible, Hidden }
    public enum Position { Relative, Absolute }
    public enum FlexDirection { Column, ColumnReverse, Row, RowReverse }
    public enum Wrap { NoWrap, Wrap, WrapReverse }
    public enum Align { Auto, FlexStart, Center, FlexEnd, Stretch }
    public enum Justify { FlexStart, Center, FlexEnd, SpaceBetween, SpaceAround, SpaceEvenly }
    public enum Overflow { Visible, Hidden }
    public enum WhiteSpace { Normal, NoWrap }
    public enum FontStyle { Normal, Bold, Italic, BoldAndItalic }
    public enum TextOverflow { Clip, Ellipsis }
    public enum PickingMode { Position, Ignore }

    // Inline style of an element (element.style). Values are written as USS; getters are not provided.
    public sealed class Style
    {
        readonly VisualElement m_el;
        internal Style(VisualElement el) { m_el = el; }
        void S(string uss, string value)
        {
            if (value == null || UITK.Fast(m_el.handle, 6, uss, value) == 0)
                UITK.Set(m_el.handle, "style." + uss, value);
        }
        public void Set(string ussProperty, string value) => S(ussProperty, value);   // any USS property, e.g. "transition"

        internal static string EnumUss<T>(T v) where T : struct, Enum
        {
            string n = v.ToString();
            var sb = new System.Text.StringBuilder();
            for (int i = 0; i < n.Length; i++)
            {
                if (i > 0 && char.IsUpper(n[i])) sb.Append('-');
                sb.Append(char.ToLowerInvariant(n[i]));
            }
            string s = sb.ToString();
            return s switch { "no-wrap" when typeof(T) == typeof(Wrap) => "nowrap", "no-wrap" => "nowrap", _ => s };
        }

        public StyleLength width { set => S("width", value.uss); }
        public StyleLength height { set => S("height", value.uss); }
        public StyleLength minWidth { set => S("min-width", value.uss); }
        public StyleLength minHeight { set => S("min-height", value.uss); }
        public StyleLength maxWidth { set => S("max-width", value.uss); }
        public StyleLength maxHeight { set => S("max-height", value.uss); }
        public StyleLength left { set => S("left", value.uss); }
        public StyleLength top { set => S("top", value.uss); }
        public StyleLength right { set => S("right", value.uss); }
        public StyleLength bottom { set => S("bottom", value.uss); }
        public StyleLength marginLeft { set => S("margin-left", value.uss); }
        public StyleLength marginTop { set => S("margin-top", value.uss); }
        public StyleLength marginRight { set => S("margin-right", value.uss); }
        public StyleLength marginBottom { set => S("margin-bottom", value.uss); }
        public StyleLength paddingLeft { set => S("padding-left", value.uss); }
        public StyleLength paddingTop { set => S("padding-top", value.uss); }
        public StyleLength paddingRight { set => S("padding-right", value.uss); }
        public StyleLength paddingBottom { set => S("padding-bottom", value.uss); }
        public StyleFloat borderLeftWidth { set => S("border-left-width", value.uss); }
        public StyleFloat borderTopWidth { set => S("border-top-width", value.uss); }
        public StyleFloat borderRightWidth { set => S("border-right-width", value.uss); }
        public StyleFloat borderBottomWidth { set => S("border-bottom-width", value.uss); }
        public StyleColor borderLeftColor { set => S("border-left-color", value.uss); }
        public StyleColor borderTopColor { set => S("border-top-color", value.uss); }
        public StyleColor borderRightColor { set => S("border-right-color", value.uss); }
        public StyleColor borderBottomColor { set => S("border-bottom-color", value.uss); }
        public StyleLength borderTopLeftRadius { set => S("border-top-left-radius", value.uss); }
        public StyleLength borderTopRightRadius { set => S("border-top-right-radius", value.uss); }
        public StyleLength borderBottomLeftRadius { set => S("border-bottom-left-radius", value.uss); }
        public StyleLength borderBottomRightRadius { set => S("border-bottom-right-radius", value.uss); }
        public StyleColor backgroundColor { set => S("background-color", value.uss); }
        public StyleBackground backgroundImage { set => S("background-image", value.uss); }
        public StyleColor unityBackgroundImageTintColor { set => S("-unity-background-image-tint-color", value.uss); }
        public StyleColor color { set => S("color", value.uss); }
        public StyleLength fontSize { set => S("font-size", value.uss); }
        public StyleEnum<FontStyle> unityFontStyleAndWeight { set => S("-unity-font-style", value.uss); }
        public StyleEnum<UI.TextAnchor> unityTextAlign { set => S("-unity-text-align", value.uss); }
        public StyleEnum<WhiteSpace> whiteSpace { set => S("white-space", value.uss); }
        public StyleEnum<TextOverflow> textOverflow { set => S("text-overflow", value.uss); }
        public StyleFloat opacity { set => S("opacity", value.uss); }
        public StyleEnum<DisplayStyle> display { set => S("display", value.uss); }
        public StyleEnum<Visibility> visibility { set => S("visibility", value.uss); }
        public StyleEnum<Position> position { set => S("position", value.uss); }
        public StyleEnum<FlexDirection> flexDirection { set => S("flex-direction", value.uss); }
        public StyleEnum<Wrap> flexWrap { set => S("flex-wrap", value.uss); }
        public StyleFloat flexGrow { set => S("flex-grow", value.uss); }
        public StyleFloat flexShrink { set => S("flex-shrink", value.uss); }
        public StyleLength flexBasis { set => S("flex-basis", value.uss); }
        public StyleEnum<Align> alignItems { set => S("align-items", value.uss); }
        public StyleEnum<Align> alignSelf { set => S("align-self", value.uss); }
        public StyleEnum<Align> alignContent { set => S("align-content", value.uss); }
        public StyleEnum<Justify> justifyContent { set => S("justify-content", value.uss); }
        public StyleEnum<Overflow> overflow { set => S("overflow", value.uss); }
        public float rotate { set => S("rotate", value.ToString("R", CultureInfo.InvariantCulture) + "deg"); }
        public float2 scale { set => S("scale", value.x.ToString("R", CultureInfo.InvariantCulture) + " " + value.y.ToString("R", CultureInfo.InvariantCulture)); }
        public float2 translate { set => S("translate", value.x.ToString("R", CultureInfo.InvariantCulture) + "px " + value.y.ToString("R", CultureInfo.InvariantCulture) + "px"); }
    }

    public sealed class ResolvedStyle
    {
        readonly VisualElement m_el;
        internal ResolvedStyle(VisualElement el) { m_el = el; }
        public float width => UITK.GetFloat(m_el.handle, "resolved.width");
        public float height => UITK.GetFloat(m_el.handle, "resolved.height");
        public float left => UITK.GetFloat(m_el.handle, "resolved.left");
        public float top => UITK.GetFloat(m_el.handle, "resolved.top");
        public float opacity => UITK.GetFloat(m_el.handle, "resolved.opacity");
        public float fontSize => UITK.GetFloat(m_el.handle, "resolved.fontSize");
        public float flexGrow => UITK.GetFloat(m_el.handle, "resolved.flexGrow");
        public float rotate => UITK.GetFloat(m_el.handle, "resolved.rotate");
        public Color color => UITK.FromJson<Color>(UITK.Get(m_el.handle, "resolved.color"));
        public Color backgroundColor => UITK.FromJson<Color>(UITK.Get(m_el.handle, "resolved.backgroundColor"));
        public DisplayStyle display => UITK.GetString(m_el.handle, "resolved.display") == "None" ? DisplayStyle.None : DisplayStyle.Flex;
        public Visibility visibility => UITK.GetString(m_el.handle, "resolved.visibility") == "Hidden" ? Visibility.Hidden : Visibility.Visible;
    }

    // ------------------------------------------------------------------ scheduler
    public interface IVisualElementScheduledItem
    {
        VisualElement element { get; }
        bool isActive { get; }
        IVisualElementScheduledItem StartingIn(long delayMs);
        IVisualElementScheduledItem Every(long intervalMs);
        IVisualElementScheduledItem Until(Func<bool> stopCondition);
        void Pause();
        void Resume();
        void ExecuteLater(long delayMs);
    }

    internal static class Scheduler
    {
        sealed class Item : IVisualElementScheduledItem
        {
            public VisualElement element { get; init; } = null!;
            public Action action = null!;
            public double due;
            public long interval;
            public Func<bool>? until;
            public bool isActive { get; set; } = true;
            public IVisualElementScheduledItem StartingIn(long d) { due = Now + d / 1000.0; return this; }
            public IVisualElementScheduledItem Every(long i) { interval = i; return this; }
            public IVisualElementScheduledItem Until(Func<bool> s) { until = s; return this; }
            public void Pause() => isActive = false;
            public void Resume() { isActive = true; if (!s_items.Contains(this)) s_items.Add(this); }
            public void ExecuteLater(long d) { due = Now + d / 1000.0; Resume(); }
        }
        static readonly List<Item> s_items = new();
        static readonly List<Item> s_tickCopy = new();
        static readonly System.Diagnostics.Stopwatch s_clock = System.Diagnostics.Stopwatch.StartNew();
        static double Now => s_clock.Elapsed.TotalSeconds;

        internal static bool IsEmpty => s_items.Count == 0;

        internal static IVisualElementScheduledItem Add(VisualElement e, Action a)
        {
            var it = new Item { element = e, action = a, due = Now };
            s_items.Add(it);
            return it;
        }
        internal static void Clear() { s_items.Clear(); s_tickCopy.Clear(); }
        internal static void Tick()
        {
            if (s_items.Count == 0) return;
            double now = Now;
            s_tickCopy.Clear();
            s_tickCopy.AddRange(s_items);
            for (int i = 0; i < s_tickCopy.Count; i++)
            {
                Item it = s_tickCopy[i];
                if (!it.isActive || it.due > now) continue;
                if (it.until != null && it.until()) { s_items.Remove(it); continue; }
                try { it.action(); }
                catch (Exception ex) { Debug.LogException(ex); }
                if (it.interval > 0) it.due = now + it.interval / 1000.0;
                else s_items.Remove(it);
            }
            s_tickCopy.Clear();
        }
    }

    public sealed class VisualElementScheduler
    {
        readonly VisualElement m_el;
        internal VisualElementScheduler(VisualElement e) { m_el = e; }
        public IVisualElementScheduledItem Execute(Action action) => Scheduler.Add(m_el, action);
    }

    // ------------------------------------------------------------------ elements
    public class VisualElement
    {
        internal readonly uint handle;
        internal virtual string NativeType => "VisualElement";

        public VisualElement()
        {
            handle = UITK.Create(NativeType);
            UITK.Register(this);
        }
        internal VisualElement(uint h)
        {
            handle = h;
            UITK.Register(this);
        }

        public string name { get => UITK.GetString(handle, "name"); set => UITK.Set(handle, "name", value); }
        public string tooltip { get => UITK.GetString(handle, "tooltip"); set => UITK.Set(handle, "tooltip", value); }
        public string viewDataKey { get => UITK.GetString(handle, "viewDataKey"); set => UITK.Set(handle, "viewDataKey", value); }
        public object? userData { get; set; }
        public bool enabledSelf => UITK.GetBool(handle, "enabledSelf");
        public bool enabledInHierarchy => UITK.GetBool(handle, "enabledInHierarchy");
        public void SetEnabled(bool on) => UITK.Set(handle, "enabled", on);
        public bool visible
        {
            get => UITK.GetString(handle, "resolved.visibility") != "Hidden";
            set => UITK.Set(handle, "style.visibility", value ? "" : "hidden");
        }
        public bool focusable { get => UITK.GetBool(handle, "focusable"); set => UITK.Set(handle, "focusable", value); }
        public int tabIndex { get => UITK.GetInt(handle, "tabIndex"); set => UITK.Set(handle, "tabIndex", value); }
        public PickingMode pickingMode { get => (PickingMode)UITK.GetInt(handle, "pickingMode"); set => UITK.Set(handle, "pickingMode", (int)value); }
        public string bindingPath { get => UITK.GetString(handle, "bindingPath"); set => UITK.Set(handle, "bindingPath", value); }

        Style? m_style;
        public Style style => m_style ??= new(this);
        public ResolvedStyle resolvedStyle => new(this);
        public Rect layout => UITK.GetRect(handle, "layout");
        public Rect worldBound => UITK.GetRect(handle, "worldBound");
        public Rect contentRect => UITK.GetRect(handle, "contentRect");
        public VisualElementScheduler schedule => new(this);
        public StyleSheetList styleSheets => new(this);

        // Hierarchy (through the content container, like Unity).
        public VisualElement? parent
        {
            get
            {
                var p = UITK.Call("uitk.parent", handle, "");
                return p.ValueKind == JsonValueKind.Array ? UITK.Wrap(p[0].GetUInt32(), p[1].GetString()) : null;
            }
        }
        public IEnumerable<VisualElement> Children() => UITK.WrapList(UITK.Call("uitk.children", handle, "content"));
        public int childCount => UITK.Call("uitk.children", handle, "content").GetArrayLength();
        public VisualElement this[int index] => Children().ElementAt(index);
        public void Add(VisualElement child) => Native.ServiceValue("uitk.add", UITK.H(handle), UITK.H(child.handle));
        public void Insert(int index, VisualElement child) => Native.ServiceValue("uitk.insert", UITK.H(handle), UITK.H(child.handle) + " " + index);
        public void Remove(VisualElement child) { if (child.parent == this) child.RemoveFromHierarchy(); }
        public void RemoveAt(int index) => this[index].RemoveFromHierarchy();
        public void RemoveFromHierarchy() => Native.ServiceValue("uitk.remove", UITK.H(handle), "");
        public void Clear() => Native.ServiceValue("uitk.clear", UITK.H(handle), "");
        public int IndexOf(VisualElement e) => Children().ToList().IndexOf(e);
        public bool Contains(VisualElement e) { for (var p = e.parent; p != null; p = p.parent) if (p == this) return true; return false; }

        // Classes.
        bool ClassOp(uint action, string c, string prefix)
        {
            int result = UITK.Fast(handle, action, c);
            return result == 0 ? Native.ServiceValue("uitk.class", UITK.H(handle), prefix + c) != 0 : result == 2;
        }
        public void AddToClassList(string c) => ClassOp(2, c, "+");
        public void RemoveFromClassList(string c) => ClassOp(3, c, "-");
        public void ToggleInClassList(string c) => ClassOp(4, c, "~");
        public void EnableInClassList(string c, bool enable) { if (enable) AddToClassList(c); else RemoveFromClassList(c); }
        public bool ClassListContains(string c) => ClassOp(5, c, "?");
        public IEnumerable<string> GetClasses() => UITK.Get(handle, "classes").EnumerateArray().Select(x => x.GetString() ?? "").ToList();
        public void ClearClassList() { foreach (string c in GetClasses()) RemoveFromClassList(c); }

        public void Focus() => Native.ServiceValue("uitk.focus", UITK.H(handle), "1");
        public void Blur() => Native.ServiceValue("uitk.focus", UITK.H(handle), "0");
        public void MarkDirtyRepaint() { }

        // Events.
        internal sealed class Registration
        {
            public string nativeType = "";
            public int nativeTypeId = -1;
            public Delegate callback = null!;
            public bool trickle;
            public Func<EventBase> create = null!;
            public Func<JsonElement, EventBase> factory = null!;
            public Action<EventBase> invoke = null!;
        }
        readonly List<Registration> m_callbacks = new();
        internal List<Registration> RawCallbacks => m_callbacks;
        internal IEnumerable<Registration> Registrations(string nativeType) => m_callbacks.Where(r => r.nativeType == nativeType).ToArray();
        internal Registration[]? MatchRegistrations(int nativeTypeId, bool trickle)
        {
            int n = 0;
            for (int i = 0; i < m_callbacks.Count; i++)
            {
                var r = m_callbacks[i];
                if (r.nativeTypeId == nativeTypeId && r.trickle == trickle) n++;
            }
            if (n == 0) return null;
            var arr = new Registration[n];
            int j = 0;
            for (int i = 0; i < m_callbacks.Count; i++)
            {
                var r = m_callbacks[i];
                if (r.nativeTypeId == nativeTypeId && r.trickle == trickle) arr[j++] = r;
            }
            return arr;
        }

        static string NativeEventName(Type t)
        {
            if (t.IsGenericType && t.GetGenericTypeDefinition() == typeof(ChangeEvent<>)) return "Change";
            string n = t.Name;
            return n.EndsWith("Event", StringComparison.Ordinal) ? n[..^5] : n;
        }

        public void RegisterCallback<TEvent>(EventCallback<TEvent> callback, TrickleDown useTrickleDown = TrickleDown.NoTrickleDown) where TEvent : EventBase, new()
        {
            string native = NativeEventName(typeof(TEvent));
            bool trickle = useTrickleDown == TrickleDown.TrickleDown;
            if (m_callbacks.Any(r => r.callback.Equals(callback) && r.trickle == trickle)) return;
            m_callbacks.Add(new Registration
            {
                nativeType = native,
                nativeTypeId = UITK.EventTypeId(native),
                callback = callback,
                trickle = trickle,
                create = () => new TEvent(),
                factory = e => { var evt = new TEvent(); evt.Read(e); return evt; },
                invoke = evt => callback((TEvent)evt),
            });
            Native.ServiceValue("uitk.on", UITK.H(handle), native + (trickle ? "|trickle" : ""));
        }

        public void UnregisterCallback<TEvent>(EventCallback<TEvent> callback, TrickleDown useTrickleDown = TrickleDown.NoTrickleDown) where TEvent : EventBase, new()
            => m_callbacks.RemoveAll(r => r.callback.Equals(callback) && r.trickle == (useTrickleDown == TrickleDown.TrickleDown));

        public override string ToString() => $"{GetType().Name} {name}";
    }

    public sealed class StyleSheetList
    {
        readonly VisualElement m_el;
        internal StyleSheetList(VisualElement el) { m_el = el; }
        public void Add(StyleSheet s) => Native.ServiceValue("uitk.styleSheet", UITK.H(m_el.handle), "+" + s.path);
        public void Remove(StyleSheet s) => Native.ServiceValue("uitk.styleSheet", UITK.H(m_el.handle), "-" + s.path);
    }

    public static class UQueryExtensions
    {
        public static T? Q<T>(this VisualElement e, string? name = null, string? className = null) where T : VisualElement
            => e.Query<T>(name, className).First();
        public static VisualElement? Q(this VisualElement e, string? name = null, string? className = null) => e.Q<VisualElement>(name, className);
        public static UQueryBuilder<T> Query<T>(this VisualElement e, string? name = null, string? className = null) where T : VisualElement
            => new(e, name, className);
        public static UQueryBuilder<VisualElement> Query(this VisualElement e, string? name = null, string? className = null) => new(e, name, className);
    }

    public readonly struct UQueryBuilder<T> where T : VisualElement
    {
        readonly VisualElement m_root;
        readonly string? m_name, m_class;
        internal UQueryBuilder(VisualElement root, string? name, string? cls) { m_root = root; m_name = name; m_class = cls; }
        List<T> Run()
        {
            var q = new JsonObject { ["name"] = m_name ?? "", ["class"] = m_class ?? "" };
            return UITK.WrapList(UITK.Call("uitk.query", m_root.handle, q.ToJsonString())).OfType<T>().ToList();
        }
        public List<T> ToList() => Run();
        public T? First() => Run().FirstOrDefault();
        public T? Last() => Run().LastOrDefault();
        public T? AtIndex(int i) { var l = Run(); return i >= 0 && i < l.Count ? l[i] : null; }
        public void ForEach(Action<T> a) { foreach (var x in Run()) a(x); }
        public UQueryBuilder<T> Name(string n) => new(m_root, n, m_class);
        public UQueryBuilder<T> Class(string c) => new(m_root, m_name, c);
    }

    // ------------------------------------------------------------------ controls
    public class TextElement : VisualElement
    {
        internal override string NativeType => "TextElement";
        public TextElement() { }
        internal TextElement(uint h) : base(h) { }
        string m_lastText = "";
        public string text
        {
            get => m_lastText = UITK.LabelText(handle, m_lastText);
            set
            {
                if (UITK.Fast(handle, 1, value) == 0) UITK.Set(handle, "text", value);
                m_lastText = value ?? "";
            }
        }
    }

    public class Label : TextElement
    {
        internal override string NativeType => "Label";
        public Label() { }
        public Label(string text) { this.text = text; }
        internal Label(uint h) : base(h) { }
    }

    public class Button : TextElement
    {
        internal override string NativeType => "Button";
        Action? m_clicked;
        bool m_hooked;
        public Button() { }
        public Button(Action clickEvent) { clicked += clickEvent; }
        internal Button(uint h) : base(h) { }
        public event Action clicked
        {
            add
            {
                m_clicked += value;
                if (!m_hooked) { m_hooked = true; RegisterCallback<ClickEvent>(_ => m_clicked?.Invoke()); }
            }
            remove => m_clicked -= value;
        }
    }

    public class Image : VisualElement
    {
        internal override string NativeType => "Image";
        public Image() { }
        internal Image(uint h) : base(h) { }
        public string imagePath { set => UITK.Set(handle, "source", value); }   // project path of a texture
        public UI.TextAnchor alignment { set { } }
    }

    public class Box : VisualElement
    {
        internal override string NativeType => "Box";
        public Box() { }
        internal Box(uint h) : base(h) { }
    }

    public class GroupBox : VisualElement
    {
        internal override string NativeType => "GroupBox";
        public GroupBox() { }
        public GroupBox(string text) { this.text = text; }
        internal GroupBox(uint h) : base(h) { }
        public string text { set => UITK.Set(handle, "text", value); }
    }

    public enum HelpBoxMessageType { None, Info, Warning, Error }
    public class HelpBox : VisualElement
    {
        internal override string NativeType => "HelpBox";
        public HelpBox() { }
        public HelpBox(string text, HelpBoxMessageType type) { this.text = text; messageType = type; }
        internal HelpBox(uint h) : base(h) { }
        public string text { set => UITK.Set(handle, "text", value); }
        public HelpBoxMessageType messageType { set => UITK.Set(handle, "message-type", value.ToString()); }
    }

    public class TemplateContainer : VisualElement
    {
        internal override string NativeType => "TemplateContainer";
        public TemplateContainer() { }
        internal TemplateContainer(uint h) : base(h) { }
    }

    public interface INotifyValueChanged<T>
    {
        T value { get; set; }
        void SetValueWithoutNotify(T newValue);
    }

    public static class INotifyValueChangedExtensions
    {
        public static bool RegisterValueChangedCallback<T>(this INotifyValueChanged<T> control, EventCallback<ChangeEvent<T>> callback)
        {
            if (control is not VisualElement e) return false;
            e.RegisterCallback(callback);
            return true;
        }
        public static bool UnregisterValueChangedCallback<T>(this INotifyValueChanged<T> control, EventCallback<ChangeEvent<T>> callback)
        {
            if (control is not VisualElement e) return false;
            e.UnregisterCallback(callback);
            return true;
        }
    }

    public abstract class BaseField<T> : VisualElement, INotifyValueChanged<T>
    {
        protected BaseField() { }
        protected BaseField(string label) { this.label = label; }
        internal BaseField(uint h) : base(h) { }
        public string label { get => UITK.GetString(handle, "label"); set => UITK.Set(handle, "label", value); }
        public virtual T value { get => UITK.FromJson<T>(UITK.Get(handle, "value")); set => UITK.Set(handle, "value", UITK.ToNode(value)); }
        public void SetValueWithoutNotify(T newValue) => UITK.Set(handle, "valueNoNotify", UITK.ToNode(newValue));
    }

    public class Toggle : BaseField<bool>
    {
        internal override string NativeType => "Toggle";
        public Toggle() { }
        public Toggle(string label) : base(label) { }
        internal Toggle(uint h) : base(h) { }
        public string text { set => UITK.Set(handle, "text", value); }
    }

    public class TextField : BaseField<string>
    {
        internal override string NativeType => "TextField";
        public TextField() { }
        public TextField(string label) : base(label) { }
        internal TextField(uint h) : base(h) { }
        public bool multiline { get => UITK.GetBool(handle, "multiline"); set => UITK.Set(handle, "multiline", value ? "true" : "false"); }
        public bool isPasswordField { get => UITK.GetBool(handle, "password"); set => UITK.Set(handle, "password", value ? "true" : "false"); }
        public int maxLength { set => UITK.Set(handle, "max-length", value.ToString(CultureInfo.InvariantCulture)); }
        public bool isReadOnly { set => UITK.Set(handle, "readonly", value ? "true" : "false"); }
        public bool isDelayed { set => UITK.Set(handle, "is-delayed", value ? "true" : "false"); }
        public string text { get => value; set => this.value = value; }
    }

    public class IntegerField : BaseField<int>
    {
        internal override string NativeType => "IntegerField";
        public IntegerField() { }
        public IntegerField(string label) : base(label) { }
        internal IntegerField(uint h) : base(h) { }
    }

    public class FloatField : BaseField<float>
    {
        internal override string NativeType => "FloatField";
        public FloatField() { }
        public FloatField(string label) : base(label) { }
        internal FloatField(uint h) : base(h) { }
    }

    public class Slider : BaseField<float>
    {
        internal override string NativeType => "Slider";
        public Slider() { }
        public Slider(string label, float start = 0, float end = 10) : base(label) { lowValue = start; highValue = end; }
        public Slider(float start, float end) { lowValue = start; highValue = end; }
        internal Slider(uint h) : base(h) { }
        public float lowValue { get => UITK.GetFloat(handle, "lowValue"); set => UITK.Set(handle, "low-value", value.ToString("R", CultureInfo.InvariantCulture)); }
        public float highValue { get => UITK.GetFloat(handle, "highValue"); set => UITK.Set(handle, "high-value", value.ToString("R", CultureInfo.InvariantCulture)); }
        public bool showInputField { set => UITK.Set(handle, "show-input-field", value ? "true" : "false"); }
    }

    public class SliderInt : BaseField<int>
    {
        internal override string NativeType => "SliderInt";
        public SliderInt() { }
        public SliderInt(string label, int start = 0, int end = 10) : base(label) { lowValue = start; highValue = end; }
        internal SliderInt(uint h) : base(h) { }
        public int lowValue { get => (int)UITK.GetFloat(handle, "lowValue"); set => UITK.Set(handle, "low-value", value.ToString(CultureInfo.InvariantCulture)); }
        public int highValue { get => (int)UITK.GetFloat(handle, "highValue"); set => UITK.Set(handle, "high-value", value.ToString(CultureInfo.InvariantCulture)); }
        public bool showInputField { set => UITK.Set(handle, "show-input-field", value ? "true" : "false"); }
    }

    public class ProgressBar : VisualElement
    {
        internal override string NativeType => "ProgressBar";
        public ProgressBar() { }
        internal ProgressBar(uint h) : base(h) { }
        public float value { get => UITK.GetFloat(handle, "value"); set => UITK.Set(handle, "value", value); }
        public float lowValue { get => UITK.GetFloat(handle, "lowValue"); set => UITK.Set(handle, "low-value", value.ToString("R", CultureInfo.InvariantCulture)); }
        public float highValue { get => UITK.GetFloat(handle, "highValue"); set => UITK.Set(handle, "high-value", value.ToString("R", CultureInfo.InvariantCulture)); }
        public string title { get => UITK.GetString(handle, "title"); set => UITK.Set(handle, "title", value); }
    }

    public class Foldout : BaseField<bool>
    {
        internal override string NativeType => "Foldout";
        public Foldout() { }
        internal Foldout(uint h) : base(h) { }
        public string text { set => UITK.Set(handle, "text", value); }
    }

    public enum ScrollViewMode { Vertical, Horizontal, VerticalAndHorizontal }
    public class ScrollView : VisualElement
    {
        internal override string NativeType => "ScrollView";
        public ScrollView() { }
        public ScrollView(ScrollViewMode mode) { this.mode = mode; }
        internal ScrollView(uint h) : base(h) { }
        public ScrollViewMode mode { set => UITK.Set(handle, "mode", value.ToString()); }
        public float2 scrollOffset { get => UITK.FromJson<float2>(UITK.Get(handle, "scrollOffset")); set => UITK.Set(handle, "scrollOffset", UITK.ToNode(value)); }
    }

    public enum SelectionType { None, Single, Multiple }
    public class ListView : VisualElement
    {
        internal override string NativeType => "ListView";
        Func<VisualElement>? m_make;
        Action<VisualElement, int>? m_bind;
        IList? m_source;
        bool m_hooked;
        public ListView() { }
        public ListView(IList itemsSource, float itemHeight, Func<VisualElement> makeItem, Action<VisualElement, int> bindItem)
        {
            fixedItemHeight = itemHeight;
            this.makeItem = makeItem;
            this.bindItem = bindItem;
            this.itemsSource = itemsSource;
        }
        internal ListView(uint h) : base(h) { }

        void Hook()
        {
            if (m_hooked) return;
            m_hooked = true;
            Native.ServiceValue("uitk.listView", UITK.H(handle), "");
        }
        public Func<VisualElement>? makeItem { get => m_make; set { m_make = value; Hook(); UITK.Set(handle, "rebuild", true); } }
        public Action<VisualElement, int>? bindItem { get => m_bind; set { m_bind = value; Hook(); UITK.Set(handle, "refreshItems", true); } }
        public IList? itemsSource
        {
            get => m_source;
            set { m_source = value; Hook(); UITK.Set(handle, "itemCount", value?.Count ?? 0); }
        }
        public float fixedItemHeight { set => UITK.Set(handle, "fixed-item-height", value.ToString("R", CultureInfo.InvariantCulture)); }
        public SelectionType selectionType { set => UITK.Set(handle, "selection-type", value.ToString()); }
        public bool showAlternatingRowBackgrounds { set => UITK.Set(handle, "show-alternating-row-backgrounds", value ? "All" : "None"); }
        public IEnumerable<int> selectedIndices => UITK.Get(handle, "selection").EnumerateArray().Select(x => x.GetInt32()).ToList();
        public int selectedIndex { get => selectedIndices.DefaultIfEmpty(-1).First(); set => SetSelection(value); }
        public object? selectedItem => selectedIndex >= 0 && m_source != null && selectedIndex < m_source.Count ? m_source[selectedIndex] : null;
        public IEnumerable<object> selectedItems => selectedIndices.Where(i => m_source != null && i < m_source.Count).Select(i => m_source![i]!).ToList();
        public event Action<IEnumerable<object>>? selectionChanged;
        public event Action<IEnumerable<object>>? itemsChosen;
        public event Action<IEnumerable<int>>? selectedIndicesChanged;
        public void SetSelection(int index) => UITK.Set(handle, "selection", new JsonArray(index));
        public void SetSelection(IEnumerable<int> indices) => UITK.Set(handle, "selection", UITK.ToNode(indices.ToList()));
        public void ClearSelection() => UITK.Set(handle, "selection", new JsonArray());
        public void RefreshItems() { if (m_source != null) UITK.Set(handle, "itemCount", m_source.Count); UITK.Set(handle, "refreshItems", true); }
        public void Rebuild() { if (m_source != null) UITK.Set(handle, "itemCount", m_source.Count); UITK.Set(handle, "rebuild", true); }
        public void ScrollToItem(int index) => UITK.Set(handle, "scrollToItem", index);
        internal void RaiseSelection(List<int> sel)
        {
            selectedIndicesChanged?.Invoke(sel);
            selectionChanged?.Invoke(sel.Where(i => m_source != null && i < m_source.Count).Select(i => m_source![i]!).ToList());
        }
        internal void RaiseChosen(List<int> sel) => itemsChosen?.Invoke(sel.Where(i => m_source != null && i < m_source.Count).Select(i => m_source![i]!).ToList());
    }

    public class DropdownField : BaseField<string>
    {
        internal override string NativeType => "DropdownField";
        public DropdownField() { }
        public DropdownField(string label) : base(label) { }
        public DropdownField(string label, List<string> choices, int defaultIndex) : base(label) { this.choices = choices; index = defaultIndex; }
        internal DropdownField(uint h) : base(h) { }
        public List<string> choices
        {
            get => UITK.Get(handle, "choices").EnumerateArray().Select(x => x.GetString() ?? "").ToList();
            set => UITK.Set(handle, "choices", UITK.ToNode(value));
        }
        public int index { get => UITK.GetInt(handle, "index"); set => UITK.Set(handle, "index", value); }
    }

    public class RadioButtonGroup : BaseField<int>
    {
        internal override string NativeType => "RadioButtonGroup";
        public RadioButtonGroup() { }
        public RadioButtonGroup(string label, List<string>? choices = null) : base(label) { if (choices != null) this.choices = choices; }
        internal RadioButtonGroup(uint h) : base(h) { }
        public IEnumerable<string> choices { set => UITK.Set(handle, "choices", UITK.ToNode(value.ToList())); }
    }

    public class Vector2Field : BaseField<float2>
    {
        internal override string NativeType => "Vector2Field";
        public Vector2Field() { }
        public Vector2Field(string label) : base(label) { }
        internal Vector2Field(uint h) : base(h) { }
    }

    public class Vector3Field : BaseField<float3>
    {
        internal override string NativeType => "Vector3Field";
        public Vector3Field() { }
        public Vector3Field(string label) : base(label) { }
        internal Vector3Field(uint h) : base(h) { }
    }

    public class ColorField : BaseField<Color>
    {
        internal override string NativeType => "ColorField";
        public ColorField() { }
        public ColorField(string label) : base(label) { }
        internal ColorField(uint h) : base(h) { }
    }

    public class TabView : VisualElement
    {
        internal override string NativeType => "TabView";
        public TabView() { }
        internal TabView(uint h) : base(h) { }
    }

    public class Tab : VisualElement
    {
        internal override string NativeType => "Tab";
        public Tab() { }
        public Tab(string label) { this.label = label; }
        internal Tab(uint h) : base(h) { }
        public string label { set => UITK.Set(handle, "label", value); }
    }

    // ------------------------------------------------------------------ assets
    public sealed class VisualTreeAsset
    {
        public string path { get; }
        VisualTreeAsset(string path) { this.path = path; }
        // A .uxml asset by project path or GUID.
        public static VisualTreeAsset? Load(string pathOrGuid)
        {
            string p = pathOrGuid.Contains('/') ? pathOrGuid : Native.ServiceString("asset.pathFromRef", pathOrGuid);
            return string.IsNullOrEmpty(p) ? null : new VisualTreeAsset(p);
        }
        public TemplateContainer CloneTree()
        {
            uint h = (uint)Native.ServiceValue("uitk.cloneAsset", path, "");
            return (TemplateContainer)UITK.Wrap(h, "TemplateContainer")!;
        }
        public TemplateContainer Instantiate() => CloneTree();
        public void CloneTree(VisualElement target) => Native.ServiceValue("uitk.clone", UITK.H(target.handle), path);
    }

    public sealed class StyleSheet
    {
        public string path { get; }
        StyleSheet(string path) { this.path = path; }
        public static StyleSheet? Load(string pathOrGuid)
        {
            string p = pathOrGuid.Contains('/') ? pathOrGuid : Native.ServiceString("asset.pathFromRef", pathOrGuid);
            return string.IsNullOrEmpty(p) ? null : new StyleSheet(p);
        }
    }

    // Shows a UXML document on screen (UIElements.UIDocument).
    public sealed class UIDocument : Behaviour
    {
        public VisualElement? rootVisualElement => UITK.Wrap((uint)Native.ServiceValue("uitk.docRoot", UITK.H(id), ""));
        public VisualTreeAsset? visualTreeAsset
        {
            get => Native.GetString(id, "sourceAsset") is { Length: > 0 } g ? VisualTreeAsset.Load(g) : null;
            set => Native.SetString(id, "sourceAsset", value == null ? "" : Native.ServiceString("asset.refFromPath", value.path));
        }
        public float sortingOrder { get => Native.GetInt(id, "sortingOrder"); set => Native.SetInt(id, "sortingOrder", (int)value); }
    }
}
