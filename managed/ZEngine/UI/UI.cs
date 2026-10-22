using System;
using ZEngine.Interop;

namespace ZEngine.UI
{
    // Position, size and anchoring of a UI element (relative to its parent rectangle).
    public sealed class RectTransform : Component
    {
        public Vector2 anchoredPosition { get => Native.GetVec2(id, "anchoredPosition"); set => Native.SetVec2(id, "anchoredPosition", value); }
        public Vector2 sizeDelta { get => Native.GetVec2(id, "sizeDelta"); set => Native.SetVec2(id, "sizeDelta", value); }
        public Vector2 anchorMin { get => Native.GetVec2(id, "anchorMin"); set => Native.SetVec2(id, "anchorMin", value); }
        public Vector2 anchorMax { get => Native.GetVec2(id, "anchorMax"); set => Native.SetVec2(id, "anchorMax", value); }
        public Vector2 pivot { get => Native.GetVec2(id, "pivot"); set => Native.SetVec2(id, "pivot", value); }
        public Vector2 localScale { get => Native.GetVec2(id, "scale"); set => Native.SetVec2(id, "scale", value); }
        // Counter-clockwise rotation in degrees.
        public float rotation { get => Native.GetFloat(id, "rotation"); set => Native.SetFloat(id, "rotation", value); }
    }

    public enum CanvasScaleMode { ConstantPixelSize = 0, ScaleWithScreenSize = 1 }

    // Root of a UI hierarchy; always rendered on top of the 3D scene (screen space overlay).
    public sealed class Canvas : Behaviour
    {
        public int sortingOrder { get => Native.GetInt(id, "sortOrder"); set => Native.SetInt(id, "sortOrder", value); }
        public CanvasScaleMode scaleMode { get => (CanvasScaleMode)Native.GetInt(id, "scaleMode"); set => Native.SetInt(id, "scaleMode", (int)value); }
        public float scaleFactor { get => Native.GetFloat(id, "scaleFactor", 1f); set => Native.SetFloat(id, "scaleFactor", value); }
        public Vector2 referenceResolution { get => Native.GetVec2(id, "referenceResolution"); set => Native.SetVec2(id, "referenceResolution", value); }
        public float matchWidthOrHeight { get => Native.GetFloat(id, "match", 0.5f); set => Native.SetFloat(id, "match", value); }
    }

    public sealed class Image : Behaviour
    {
        // Sliced and Tiled use the sprite's border (texture import settings, TextureImporter.spriteBorder).
        public enum Type { Simple = 0, Sliced = 1, Tiled = 2, Filled = 3 }

        public Color color { get => Native.GetColor(id, "color"); set => Native.SetColor(id, "color", value); }
        // Texture asset reference (GUID or "builtin:<Name>"); empty draws a solid colour.
        public string sprite { get => Native.GetString(id, "sprite"); set => Native.SetString(id, "sprite", value); }
        public bool raycastTarget { get => Native.GetBool(id, "raycastTarget", true); set => Native.SetBool(id, "raycastTarget", value); }
        public Type type { get => (Type)Native.GetInt(id, "type"); set => Native.SetInt(id, "type", (int)value); }
        // Sliced and Tiled: draw the middle part (off = only the frame).
        public bool fillCenter { get => Native.GetBool(id, "fillCenter", true); set => Native.SetBool(id, "fillCenter", value); }
        // Sliced and Tiled: sprite pixels per canvas unit (2 = borders and tiles half as large).
        public float pixelsPerUnitMultiplier { get => Native.GetFloat(id, "pixelsPerUnitMultiplier", 1f); set => Native.SetFloat(id, "pixelsPerUnitMultiplier", value); }
        // Horizontal fill 0..1 (Simple and Filled).
        public float fillAmount { get => Native.GetFloat(id, "fillAmount", 1f); set => Native.SetFloat(id, "fillAmount", value); }
    }

    public enum TextAnchor
    {
        UpperLeft, UpperCenter, UpperRight,
        MiddleLeft, MiddleCenter, MiddleRight,
        LowerLeft, LowerCenter, LowerRight,
    }

    public sealed class Text : Behaviour
    {
        public string text { get => Native.GetString(id, "text"); set => Native.SetString(id, "text", value); }
        public float fontSize { get => Native.GetFloat(id, "fontSize", 24f); set => Native.SetFloat(id, "fontSize", value); }
        public Color color { get => Native.GetColor(id, "color"); set => Native.SetColor(id, "color", value); }
        public TextAnchor alignment { get => (TextAnchor)Native.GetInt(id, "alignment"); set => Native.SetInt(id, "alignment", (int)value); }
        public bool wrap { get => Native.GetBool(id, "wrap", true); set => Native.SetBool(id, "wrap", value); }
        public bool raycastTarget { get => Native.GetBool(id, "raycastTarget"); set => Native.SetBool(id, "raycastTarget", value); }
    }

    public sealed class Button : Behaviour
    {
        public bool interactable { get => Native.GetBool(id, "interactable", true); set => Native.SetBool(id, "interactable", value); }
        public event Action? onClick;
        internal void RaiseClick() => onClick?.Invoke();
    }

    public sealed class Toggle : Behaviour
    {
        public bool isOn { get => Native.GetBool(id, "isOn"); set => Native.SetBool(id, "isOn", value); }
        public bool interactable { get => Native.GetBool(id, "interactable", true); set => Native.SetBool(id, "interactable", value); }
        public event Action<bool>? onValueChanged;
        internal void RaiseChanged(bool v) => onValueChanged?.Invoke(v);
    }

    public sealed class Slider : Behaviour
    {
        public float value { get => Native.GetFloat(id, "value"); set => Native.SetFloat(id, "value", value); }
        public float minValue { get => Native.GetFloat(id, "minValue"); set => Native.SetFloat(id, "minValue", value); }
        public float maxValue { get => Native.GetFloat(id, "maxValue", 1f); set => Native.SetFloat(id, "maxValue", value); }
        public bool wholeNumbers { get => Native.GetBool(id, "wholeNumbers"); set => Native.SetBool(id, "wholeNumbers", value); }
        public bool interactable { get => Native.GetBool(id, "interactable", true); set => Native.SetBool(id, "interactable", value); }
        public event Action<float>? onValueChanged;
        internal void RaiseChanged(float v) => onValueChanged?.Invoke(v);
    }

    public static unsafe class EventSystem
    {
        // True while the pointer is over a UI element that blocks input (use it to ignore clicks meant for the UI).
        public static bool isPointerOverGameObject => Native.Api.UiPointerOver() != 0;
    }

    internal static class UIEvents
    {
        internal static void Dispatch(uint comp, int kind, float value)
        {
            Component? c = Component.PeekCached(comp);
            if (c is null) return;   // nobody has a wrapper for it, so nobody subscribed
            switch (c)
            {
                case Button b when kind == 0: b.RaiseClick(); break;
                case Toggle t when kind == 1: t.RaiseChanged(value != 0f); break;
                case Slider s when kind == 1: s.RaiseChanged(value); break;
            }
        }
    }
}
