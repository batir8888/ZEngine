using System;
using System.Text;
using ZEngine.Interop;

// Immediate-mode GUI for editor extensions (EditorWindow.OnGUI, custom inspectors). Every call draws one widget
// through the editor's ImGui backend (NativeApi.EditorGui); outside the editor the calls do nothing and return the
// value that was passed in.
namespace ZEngine
{
    public struct Rect : IEquatable<Rect>
    {
        public float x, y, width, height;
        public Rect(float x, float y, float width, float height) { this.x = x; this.y = y; this.width = width; this.height = height; }
        public Rect(float2 position, float2 size) : this(position.x, position.y, size.x, size.y) { }
        public Rect(Rect source) : this(source.x, source.y, source.width, source.height) { }
        public static Rect zero => default;
        public static Rect MinMaxRect(float xmin, float ymin, float xmax, float ymax) => new(xmin, ymin, xmax - xmin, ymax - ymin);
        public void Set(float x, float y, float width, float height) { this.x = x; this.y = y; this.width = width; this.height = height; }

        public float2 position { get => new(x, y); set { x = value.x; y = value.y; } }
        public float2 size { get => new(width, height); set { width = value.x; height = value.y; } }
        public float2 center { get => new(x + width * 0.5f, y + height * 0.5f); set { x = value.x - width * 0.5f; y = value.y - height * 0.5f; } }
        public float2 min { get => new(xMin, yMin); set { xMin = value.x; yMin = value.y; } }
        public float2 max { get => new(xMax, yMax); set { xMax = value.x; yMax = value.y; } }
        public float xMin { get => x; set { float xm = xMax; x = value; width = xm - x; } }
        public float yMin { get => y; set { float ym = yMax; y = value; height = ym - y; } }
        public float xMax { get => x + width; set => width = value - x; }
        public float yMax { get => y + height; set => height = value - y; }

        public bool Contains(float2 point) => point.x >= xMin && point.x < xMax && point.y >= yMin && point.y < yMax;
        public bool Contains(float3 point) => point.x >= xMin && point.x < xMax && point.y >= yMin && point.y < yMax;
        public bool Overlaps(Rect other) => other.xMax > xMin && other.xMin < xMax && other.yMax > yMin && other.yMin < yMax;
        // Point inside the rectangle for normalized coordinates (0,0 = min corner, 1,1 = max corner).
        public static float2 NormalizedToPoint(Rect rectangle, float2 normalizedRectCoordinates)
            => new(math.lerp(rectangle.x, rectangle.xMax, math.saturate(normalizedRectCoordinates.x)), math.lerp(rectangle.y, rectangle.yMax, math.saturate(normalizedRectCoordinates.y)));
        public static float2 PointToNormalized(Rect rectangle, float2 point)
            => new(InverseLerp(rectangle.x, rectangle.xMax, point.x), InverseLerp(rectangle.y, rectangle.yMax, point.y));
        static float InverseLerp(float a, float b, float v) => a != b ? math.saturate(math.unlerp(a, b, v)) : 0f;

        public static bool operator ==(Rect a, Rect b) => a.x == b.x && a.y == b.y && a.width == b.width && a.height == b.height;
        public static bool operator !=(Rect a, Rect b) => !(a == b);
        public bool Equals(Rect o) => this == o;
        public override bool Equals(object? obj) => obj is Rect r && this == r;
        public override int GetHashCode() => HashCode.Combine(x, y, width, height);
        public override string ToString() => $"(x:{x:F2}, y:{y:F2}, width:{width:F2}, height:{height:F2})";
    }

    public class GUIContent
    {
        public string text = "";
        public string tooltip = "";
        public GUIContent() { }
        public GUIContent(string text) { this.text = text ?? ""; }
        public GUIContent(string text, string tooltip) { this.text = text ?? ""; this.tooltip = tooltip ?? ""; }
        public static GUIContent none => new();
        public static implicit operator GUIContent(string s) => new(s);
    }

    public sealed class GUILayoutOption
    {
        internal float width = -1, height = -1;
        internal bool expandWidth;
    }

    public static class GUI
    {
        // Set when a widget changed its value this event (see EditorGUI.BeginChangeCheck).
        public static bool changed;
        // false = following widgets are drawn disabled.
        public static bool enabled = true;
    }

    // Wire protocol of NativeApi.EditorGui (mirrored by the editor's ScriptGui.cpp).
    internal enum GuiOp
    {
        Label = 0, Button = 1, Toggle = 2, FloatField = 3, IntField = 4, Slider = 5, IntSlider = 6, TextField = 7,
        TextArea = 8, Vector = 9, Color = 10, Foldout = 11, HelpBox = 12, Popup = 13, Space = 14, Separator = 15,
        BeginHorizontal = 16, EndHorizontal = 17, BeginScroll = 18, EndScroll = 19, BeginDisabled = 20, EndDisabled = 21,
        Indent = 22, LabelField = 23, WindowInfo = 25, ProgressBar = 26, ObjectField = 27, NextWidth = 28,
        BeginVertical = 29, EndVertical = 30, Toolbar = 31, BoldLabel = 32, LastText = 99,
    }

    internal static unsafe class Gui
    {
        internal static int Call(GuiOp op, string label, string text, ReadOnlySpan<float> input, Span<float> output)
        {
            if (Native.Api.EditorGui == null) return -1;
            if (!GUI.enabled && op != GuiOp.BeginDisabled && op != GuiOp.EndDisabled) Raw(GuiOp.BeginDisabled, "", "", stackalloc float[] { 1 }, default);
            int r = Raw(op, label, text, input, output);
            if (!GUI.enabled && op != GuiOp.BeginDisabled && op != GuiOp.EndDisabled) Raw(GuiOp.EndDisabled, "", "", default, default);
            return r;
        }

        internal static int RawOp(int op, string label, string text, ReadOnlySpan<float> input, Span<float> output)
            => Native.Api.EditorGui == null ? -1 : Raw((GuiOp)op, label, text, input, output);

        static int Raw(GuiOp op, string label, string text, ReadOnlySpan<float> input, Span<float> output)
        {
            byte* sbuf = stackalloc byte[1];
            fixed (byte* l = Native.Utf8(label ?? ""))
            fixed (byte* t = Native.Utf8(text ?? ""))
            fixed (float* i = input)
            fixed (float* o = output)
                return Native.Api.EditorGui((int)op, l, t, i, input.Length, o, sbuf, 0);
        }

        // Text produced by the last TextField/TextArea call.
        internal static string LastText()
        {
            byte* small = stackalloc byte[512];
            int n = Native.Api.EditorGui((int)GuiOp.LastText, null, null, null, 0, null, small, 512);
            if (n < 0) return "";
            if (n < 512) return Encoding.UTF8.GetString(small, n);
            byte[] big = new byte[n + 1];
            fixed (byte* p = big) Native.Api.EditorGui((int)GuiOp.LastText, null, null, null, 0, null, p, big.Length);
            return Encoding.UTF8.GetString(big, 0, n);
        }

        internal static void Options(GUILayoutOption[]? options)
        {
            if (options == null) return;
            Span<float> width = stackalloc float[1];
            foreach (GUILayoutOption o in options)
                if (o.width >= 0 || o.expandWidth)
                {
                    width[0] = o.expandWidth ? -1 : o.width;
                    Call(GuiOp.NextWidth, "", "", width, default);
                }
        }

        internal static bool Changed(int r)
        {
            if (r > 0) GUI.changed = true;
            return r > 0;
        }

        internal static bool Toggle(string label, bool value, GUILayoutOption[]? o)
        {
            Options(o);
            Span<float> outv = stackalloc float[1];
            outv[0] = value ? 1 : 0;
            Changed(Call(GuiOp.Toggle, label, "", stackalloc float[] { value ? 1 : 0 }, outv));
            return outv[0] != 0;
        }

        internal static float Float(GuiOp op, string label, ReadOnlySpan<float> input, GUILayoutOption[]? o)
        {
            Options(o);
            Span<float> outv = stackalloc float[1];
            outv[0] = input[0];
            Changed(Call(op, label, "", input, outv));
            return outv[0];
        }

        internal static string Text(GuiOp op, string label, string value, int lines, GUILayoutOption[]? o)
        {
            Options(o);
            int r = Call(op, label, value ?? "", stackalloc float[] { lines }, default);
            if (r <= 0) return value ?? "";
            GUI.changed = true;
            return LastText();
        }

        internal static void Vector(string label, Span<float> v, GUILayoutOption[]? o)
        {
            Options(o);
            Span<float> outv = stackalloc float[v.Length];
            v.CopyTo(outv);
            if (Changed(Call(v.Length == 4 && label.StartsWith("\u0001") ? GuiOp.Color : GuiOp.Vector, label.TrimStart('\u0001'), "", v, outv)))
                outv.CopyTo(v);
        }
    }

    public static class GUILayout
    {
        public static void Label(string text, params GUILayoutOption[] options) { Gui.Options(options); Gui.Call(GuiOp.Label, text, "", default, default); }
        public static void Label(GUIContent content, params GUILayoutOption[] options) => Label(content.text, options);
        public static void Box(string text, params GUILayoutOption[] options) => Label(text, options);
        public static bool Button(string text, params GUILayoutOption[] options)
        {
            Gui.Options(options);
            return Gui.Call(GuiOp.Button, text, "", default, default) > 0;
        }
        public static bool Button(GUIContent content, params GUILayoutOption[] options) => Button(content.text, options);
        public static bool Toggle(bool value, string text, params GUILayoutOption[] options) => Gui.Toggle("\u0002" + text, value, options);
        public static string TextField(string text, params GUILayoutOption[] options) => Gui.Text(GuiOp.TextField, "", text, 0, options);
        public static string TextArea(string text, params GUILayoutOption[] options) => Gui.Text(GuiOp.TextArea, "", text, 4, options);
        public static float HorizontalSlider(float value, float leftValue, float rightValue, params GUILayoutOption[] options)
            => Gui.Float(GuiOp.Slider, "", stackalloc float[] { value, leftValue, rightValue }, options);
        public static int Toolbar(int selected, string[] texts, params GUILayoutOption[] options)
        {
            Gui.Options(options);
            Span<float> outv = stackalloc float[1] { selected };
            Gui.Changed(Gui.Call(GuiOp.Toolbar, "", string.Join("\n", texts), stackalloc float[] { selected }, outv));
            return (int)outv[0];
        }
        public static void Space(float pixels) => Gui.Call(GuiOp.Space, "", "", stackalloc float[] { pixels }, default);
        public static void FlexibleSpace() { }
        public static void BeginHorizontal(params GUILayoutOption[] options) => Gui.Call(GuiOp.BeginHorizontal, "", "", default, default);
        public static void EndHorizontal() => Gui.Call(GuiOp.EndHorizontal, "", "", default, default);
        public static void BeginVertical(params GUILayoutOption[] options) => Gui.Call(GuiOp.BeginVertical, "", "", default, default);
        public static void EndVertical() => Gui.Call(GuiOp.EndVertical, "", "", default, default);
        public static float2 BeginScrollView(float2 scrollPosition, params GUILayoutOption[] options)
        {
            float h = 0;
            if (options != null) foreach (var o in options) if (o.height >= 0) h = o.height;
            Span<float> outv = stackalloc float[2] { scrollPosition.x, scrollPosition.y };
            Gui.Call(GuiOp.BeginScroll, "", "", stackalloc float[] { scrollPosition.x, scrollPosition.y, h }, outv);
            return new float2(outv[0], outv[1]);
        }
        public static void EndScrollView() => Gui.Call(GuiOp.EndScroll, "", "", default, default);

        public static GUILayoutOption Width(float width) => new() { width = width };
        public static GUILayoutOption MinWidth(float width) => new() { width = width };
        public static GUILayoutOption MaxWidth(float width) => new() { width = width };
        public static GUILayoutOption Height(float height) => new() { height = height };
        public static GUILayoutOption MinHeight(float height) => new() { height = height };
        public static GUILayoutOption MaxHeight(float height) => new() { height = height };
        public static GUILayoutOption ExpandWidth(bool expand) => new() { expandWidth = expand };
        public static GUILayoutOption ExpandHeight(bool expand) => new();
    }
}

namespace ZEngineEditor
{
    using ZEngine;

    public enum MessageType { None = 0, Info = 1, Warning = 2, Error = 3 }

    public static partial class EditorGUI
    {
        static readonly System.Collections.Generic.Stack<bool> s_changeStack = new();
        static readonly System.Collections.Generic.Stack<bool> s_disabledStack = new();
        static int s_indent;

        public static void BeginChangeCheck()
        {
            s_changeStack.Push(GUI.changed);
            GUI.changed = false;
        }

        public static bool EndChangeCheck()
        {
            bool changed = GUI.changed;
            GUI.changed = (s_changeStack.Count > 0 && s_changeStack.Pop()) || changed;
            return changed;
        }

        public static void BeginDisabledGroup(bool disabled)
        {
            s_disabledStack.Push(GUI.enabled);
            GUI.enabled = GUI.enabled && !disabled;
        }

        public static void EndDisabledGroup() { if (s_disabledStack.Count > 0) GUI.enabled = s_disabledStack.Pop(); }

        // Scopes are classes (like the reference API): a parameterless `new XScope()` must run the constructor.
        public sealed class DisabledScope : IDisposable
        {
            public DisabledScope(bool disabled) { BeginDisabledGroup(disabled); }
            public void Dispose() => EndDisabledGroup();
        }

        public sealed class ChangeCheckScope : IDisposable
        {
            bool disposed;
            public bool changed { get; private set; }
            public ChangeCheckScope() { BeginChangeCheck(); }
            public void Dispose() { if (!disposed) { disposed = true; changed = EndChangeCheck(); } }
        }

        public static int indentLevel
        {
            get => s_indent;
            set
            {
                int delta = value - s_indent;
                if (delta != 0) Gui.Call(GuiOp.Indent, "", "", stackalloc float[] { delta }, default);
                s_indent = value;
            }
        }

        // Reset between GUI passes so an unbalanced script cannot leak state into the next window.
        internal static void ResetState()
        {
            if (s_indent != 0) Gui.Call(GuiOp.Indent, "", "", stackalloc float[] { -s_indent }, default);
            s_indent = 0;
            s_changeStack.Clear();
            s_disabledStack.Clear();
            GUI.enabled = true;
            GUI.changed = false;
        }

        public static void ProgressBar(Rect position, float value, string text)
            => Gui.Call(GuiOp.ProgressBar, "", text, stackalloc float[] { value }, default);
    }

    public static class EditorStyles { }

    public static partial class EditorGUILayout
    {
        public static void LabelField(string label, params GUILayoutOption[] options) { Gui.Options(options); Gui.Call(GuiOp.Label, label, "", default, default); }
        public static void LabelField(string label, string label2, params GUILayoutOption[] options)
        {
            Gui.Options(options);
            Gui.Call(GuiOp.LabelField, label, label2, default, default);
        }
        public static void LabelField(GUIContent label, params GUILayoutOption[] options) => LabelField(label.text, options);
        // Bold section title (the reference API passes EditorStyles.boldLabel).
        public static void BoldLabel(string label) => Gui.Call(GuiOp.BoldLabel, label, "", default, default);
        public static void LabelField(string label, object? style) => BoldLabel(label);

        public static string TextField(string label, string text, params GUILayoutOption[] options) => Gui.Text(GuiOp.TextField, label, text, 0, options);
        public static string TextField(string text, params GUILayoutOption[] options) => Gui.Text(GuiOp.TextField, "", text, 0, options);
        public static string TextArea(string text, params GUILayoutOption[] options) => Gui.Text(GuiOp.TextArea, "", text, 4, options);
        public static string DelayedTextField(string label, string text, params GUILayoutOption[] options) => TextField(label, text, options);

        public static int IntField(string label, int value, params GUILayoutOption[] options) => (int)Gui.Float(GuiOp.IntField, label, stackalloc float[] { value }, options);
        public static float FloatField(string label, float value, params GUILayoutOption[] options) => Gui.Float(GuiOp.FloatField, label, stackalloc float[] { value }, options);
        public static bool Toggle(string label, bool value, params GUILayoutOption[] options) => Gui.Toggle(label, value, options);
        public static bool ToggleLeft(string label, bool value, params GUILayoutOption[] options) => Gui.Toggle("\u0002" + label, value, options);
        public static float Slider(string label, float value, float leftValue, float rightValue, params GUILayoutOption[] options)
            => Gui.Float(GuiOp.Slider, label, stackalloc float[] { value, leftValue, rightValue }, options);
        public static float Slider(float value, float leftValue, float rightValue, params GUILayoutOption[] options) => Slider("", value, leftValue, rightValue, options);
        public static int IntSlider(string label, int value, int leftValue, int rightValue, params GUILayoutOption[] options)
            => (int)Gui.Float(GuiOp.IntSlider, label, stackalloc float[] { value, leftValue, rightValue }, options);

        public static float2 Vector2Field(string label, float2 value, params GUILayoutOption[] options)
        {
            Span<float> v = stackalloc float[2] { value.x, value.y };
            Gui.Vector(label, v, options);
            return new float2(v[0], v[1]);
        }
        public static float3 Vector3Field(string label, float3 value, params GUILayoutOption[] options)
        {
            Span<float> v = stackalloc float[3] { value.x, value.y, value.z };
            Gui.Vector(label, v, options);
            return new float3(v[0], v[1], v[2]);
        }
        public static float4 Vector4Field(string label, float4 value, params GUILayoutOption[] options)
        {
            Span<float> v = stackalloc float[4] { value.x, value.y, value.z, value.w };
            Gui.Vector(label, v, options);
            return new float4(v[0], v[1], v[2], v[3]);
        }
        public static Color ColorField(string label, Color value, params GUILayoutOption[] options)
        {
            Span<float> v = stackalloc float[4] { value.r, value.g, value.b, value.a };
            Gui.Vector("\u0001" + label, v, options);
            return new Color(v[0], v[1], v[2], v[3]);
        }

        public static bool Foldout(bool foldout, string content, bool toggleOnLabelClick = true)
            => Gui.Call(GuiOp.Foldout, content, "", stackalloc float[] { foldout ? 1 : 0 }, default) > 0;

        public static void HelpBox(string message, MessageType type = MessageType.Info)
            => Gui.Call(GuiOp.HelpBox, "", message, stackalloc float[] { (int)type }, default);

        public static int Popup(string label, int selectedIndex, string[] displayedOptions, params GUILayoutOption[] options)
        {
            Gui.Options(options);
            Span<float> outv = stackalloc float[1] { selectedIndex };
            Gui.Changed(Gui.Call(GuiOp.Popup, label, string.Join("\n", displayedOptions), stackalloc float[] { selectedIndex }, outv));
            return (int)outv[0];
        }
        public static int Popup(int selectedIndex, string[] displayedOptions, params GUILayoutOption[] options) => Popup("", selectedIndex, displayedOptions, options);

        public static Enum EnumPopup(string label, Enum selected, params GUILayoutOption[] options)
        {
            Type t = selected.GetType();
            string[] names = Enum.GetNames(t);
            int index = Array.IndexOf(names, selected.ToString());
            int picked = Popup(label, Math.Max(0, index), names, options);
            return picked >= 0 && picked < names.Length ? (Enum)Enum.Parse(t, names[picked]) : selected;
        }
        public static Enum EnumPopup(Enum selected, params GUILayoutOption[] options) => EnumPopup("", selected, options);

        // Scene object picker: GameObject or any component type (native or script). Drag a hierarchy row onto the field.
        public static Object? ObjectField(string label, Object? obj, Type objType, bool allowSceneObjects, params GUILayoutOption[] options)
        {
            Gui.Options(options);
            uint goId = obj switch { GameObject g => g.id, Component c => c.goId, _ => 0 };
            string typeName = objType == typeof(GameObject) || objType == typeof(Object) ? "GameObject"
                : Component.NativeTypeName(objType) ?? objType.FullName ?? objType.Name;
            Span<float> outv = stackalloc float[1] { goId };
            if (!Gui.Changed(Gui.Call(GuiOp.ObjectField, label, typeName, stackalloc float[] { goId }, outv))) return obj;
            GameObject? picked = GameObject.FromId((uint)outv[0]);
            if (picked == null) return null;
            if (typeName == "GameObject") return picked;
            return picked.GetComponent(objType);
        }
        public static Object? ObjectField(Object? obj, Type objType, bool allowSceneObjects, params GUILayoutOption[] options)
            => ObjectField("", obj, objType, allowSceneObjects, options);

        public static void Space(float width = 6) => Gui.Call(GuiOp.Space, "", "", stackalloc float[] { width }, default);
        public static void Separator() => Gui.Call(GuiOp.Separator, "", "", default, default);
        public static void BeginHorizontal(params GUILayoutOption[] options) => GUILayout.BeginHorizontal(options);
        public static void EndHorizontal() => GUILayout.EndHorizontal();
        public static void BeginVertical(params GUILayoutOption[] options) => GUILayout.BeginVertical(options);
        public static void EndVertical() => GUILayout.EndVertical();
        public static float2 BeginScrollView(float2 scrollPosition, params GUILayoutOption[] options) => GUILayout.BeginScrollView(scrollPosition, options);
        public static void EndScrollView() => GUILayout.EndScrollView();

        public sealed class HorizontalScope : IDisposable
        {
            public HorizontalScope(params GUILayoutOption[] options) { BeginHorizontal(options); }
            public void Dispose() => EndHorizontal();
        }

        public sealed class VerticalScope : IDisposable
        {
            public VerticalScope(params GUILayoutOption[] options) { BeginVertical(options); }
            public void Dispose() => EndVertical();
        }

        public sealed class ScrollViewScope : IDisposable
        {
            public float2 scrollPosition;
            public ScrollViewScope(float2 scrollPosition, params GUILayoutOption[] options) { this.scrollPosition = BeginScrollView(scrollPosition, options); }
            public void Dispose() => EndScrollView();
        }
    }
}
