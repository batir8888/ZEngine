using System;
using System.Globalization;
using ZEngine.Interop;

namespace ZEngine.UI
{
    // Position, size and anchoring of a UI element (relative to its parent rectangle).
    public sealed class RectTransform : Component
    {
        public float2 anchoredPosition { get => Native.GetVec2(id, "anchoredPosition"); set => Native.SetVec2(id, "anchoredPosition", value); }
        public float2 sizeDelta { get => Native.GetVec2(id, "sizeDelta"); set => Native.SetVec2(id, "sizeDelta", value); }
        public float2 anchorMin { get => Native.GetVec2(id, "anchorMin"); set => Native.SetVec2(id, "anchorMin", value); }
        public float2 anchorMax { get => Native.GetVec2(id, "anchorMax"); set => Native.SetVec2(id, "anchorMax", value); }
        public float2 pivot { get => Native.GetVec2(id, "pivot"); set => Native.SetVec2(id, "pivot", value); }
        public float2 localScale { get => Native.GetVec2(id, "scale"); set => Native.SetVec2(id, "scale", value); }
        // Counter-clockwise rotation in degrees.
        public float rotation { get => Native.GetFloat(id, "rotation"); set => Native.SetFloat(id, "rotation", value); }

        // Computed rectangle in local space relative to the pivot (after anchors, Canvas scaling and layout groups).
        public Rect rect
        {
            get
            {
                string raw = Native.ServiceString("ui.rect", goId.ToString(CultureInfo.InvariantCulture));
                if (string.IsNullOrEmpty(raw)) return Rect.zero;
                string[] parts = raw.Split(' ', StringSplitOptions.RemoveEmptyEntries);
                if (parts.Length < 4) return Rect.zero;
                return new Rect(
                    float.Parse(parts[0], CultureInfo.InvariantCulture),
                    float.Parse(parts[1], CultureInfo.InvariantCulture),
                    float.Parse(parts[2], CultureInfo.InvariantCulture),
                    float.Parse(parts[3], CultureInfo.InvariantCulture));
            }
        }
    }

    // Coordinate conversions between screen pixels (bottom-left origin) and RectTransform local space.
    public static class RectTransformUtility
    {
        public static bool ScreenPointToLocalPointInRectangle(RectTransform? rect, float2 screenPoint, Camera? cam, out float2 localPoint)
        {
            localPoint = float2.zero;
            if (rect == null || !rect.Exists) return false;
            uint camGo = cam != null && cam.Exists ? cam.gameObject.id : 0u;
            string payload = string.Create(CultureInfo.InvariantCulture, $"{screenPoint.x:R} {screenPoint.y:R} {camGo}");
            string raw = Native.ServiceString("ui.screenToLocal", rect.gameObject.id.ToString(CultureInfo.InvariantCulture), payload);
            if (string.IsNullOrEmpty(raw)) return false;
            string[] parts = raw.Split(' ', StringSplitOptions.RemoveEmptyEntries);
            if (parts.Length < 2) return false;
            localPoint = new float2(
                float.Parse(parts[0], CultureInfo.InvariantCulture),
                float.Parse(parts[1], CultureInfo.InvariantCulture));
            return true;
        }

        public static bool RectangleContainsScreenPoint(RectTransform? rect, float2 screenPoint, Camera? cam = null)
            => rect != null && rect.Exists && ScreenPointToLocalPointInRectangle(rect, screenPoint, cam, out float2 local) && rect.rect.Contains(local);
    }

    public enum CanvasRenderMode { ScreenSpaceOverlay = 0, ScreenSpaceCamera = 1, WorldSpace = 2 }
    public enum CanvasScaleMode { ConstantPixelSize = 0, ScaleWithScreenSize = 1 }
    public enum CanvasScreenMatchMode { MatchWidthOrHeight = 0, Expand = 1, Shrink = 2 }

    // Root of a UI hierarchy: ScreenSpaceOverlay, ScreenSpaceCamera or WorldSpace.
    public sealed class Canvas : Behaviour
    {
        public CanvasRenderMode renderMode { get => (CanvasRenderMode)Native.GetInt(id, "renderMode"); set => Native.SetInt(id, "renderMode", (int)value); }
        public Camera? worldCamera
        {
            get
            {
                uint go = (uint)Native.GetInt(id, "worldCamera");
                return go == 0 ? null : GameObject.FromId(go)?.GetComponent<Camera>();
            }
            set => Native.SetInt(id, "worldCamera", value != null && value.Exists ? (int)value.gameObject.id : 0);
        }
        public float planeDistance { get => Native.GetFloat(id, "planeDistance", 100f); set => Native.SetFloat(id, "planeDistance", value); }
        public string sortingLayerName { get => Native.GetString(id, "sortingLayer"); set => Native.SetString(id, "sortingLayer", value ?? "Default"); }
        public int sortingOrder { get => Native.GetInt(id, "sortOrder"); set => Native.SetInt(id, "sortOrder", value); }
        public CanvasScaleMode scaleMode { get => (CanvasScaleMode)Native.GetInt(id, "scaleMode"); set => Native.SetInt(id, "scaleMode", (int)value); }
        public float scaleFactor { get => Native.GetFloat(id, "scaleFactor", 1f); set => Native.SetFloat(id, "scaleFactor", value); }
        public float2 referenceResolution { get => Native.GetVec2(id, "referenceResolution"); set => Native.SetVec2(id, "referenceResolution", value); }
        public CanvasScreenMatchMode screenMatchMode { get => (CanvasScreenMatchMode)Native.GetInt(id, "screenMatchMode"); set => Native.SetInt(id, "screenMatchMode", (int)value); }
        public float matchWidthOrHeight { get => Native.GetFloat(id, "match", 0.5f); set => Native.SetFloat(id, "match", value); }
    }

    // Controls opacity, interactability and raycast blocking of a UI subtree.
    public sealed class CanvasGroup : Behaviour
    {
        public float alpha { get => Native.GetFloat(id, "alpha", 1f); set => Native.SetFloat(id, "alpha", value); }
        public bool interactable { get => Native.GetBool(id, "interactable", true); set => Native.SetBool(id, "interactable", value); }
        public bool blocksRaycasts { get => Native.GetBool(id, "blocksRaycasts", true); set => Native.SetBool(id, "blocksRaycasts", value); }
        public bool ignoreParentGroups { get => Native.GetBool(id, "ignoreParentGroups"); set => Native.SetBool(id, "ignoreParentGroups", value); }
    }

    public abstract class LayoutGroup : Behaviour
    {
        public float paddingLeft { get => Native.GetFloat(id, "paddingLeft"); set => Native.SetFloat(id, "paddingLeft", value); }
        public float paddingRight { get => Native.GetFloat(id, "paddingRight"); set => Native.SetFloat(id, "paddingRight", value); }
        public float paddingTop { get => Native.GetFloat(id, "paddingTop"); set => Native.SetFloat(id, "paddingTop", value); }
        public float paddingBottom { get => Native.GetFloat(id, "paddingBottom"); set => Native.SetFloat(id, "paddingBottom", value); }
        public float spacing { get => Native.GetFloat(id, "spacing"); set => Native.SetFloat(id, "spacing", value); }
        public TextAnchor childAlignment { get => (TextAnchor)Native.GetInt(id, "childAlignment"); set => Native.SetInt(id, "childAlignment", (int)value); }
        public bool childControlWidth { get => Native.GetBool(id, "childControlWidth", true); set => Native.SetBool(id, "childControlWidth", value); }
        public bool childControlHeight { get => Native.GetBool(id, "childControlHeight", true); set => Native.SetBool(id, "childControlHeight", value); }
        public bool childForceExpandWidth { get => Native.GetBool(id, "childForceExpandWidth", true); set => Native.SetBool(id, "childForceExpandWidth", value); }
        public bool childForceExpandHeight { get => Native.GetBool(id, "childForceExpandHeight", true); set => Native.SetBool(id, "childForceExpandHeight", value); }
        public bool reverseArrangement { get => Native.GetBool(id, "reverseArrangement"); set => Native.SetBool(id, "reverseArrangement", value); }
    }

    public sealed class VerticalLayoutGroup : LayoutGroup { }
    public sealed class HorizontalLayoutGroup : LayoutGroup { }

    public enum FitMode { Unconstrained = 0, MinSize = 1, PreferredSize = 2 }

    public sealed class ContentSizeFitter : Behaviour
    {
        public FitMode horizontalFit { get => (FitMode)Native.GetInt(id, "horizontalFit"); set => Native.SetInt(id, "horizontalFit", (int)value); }
        public FitMode verticalFit { get => (FitMode)Native.GetInt(id, "verticalFit"); set => Native.SetInt(id, "verticalFit", (int)value); }
    }

    public sealed class LayoutElement : Behaviour
    {
        public bool ignoreLayout { get => Native.GetBool(id, "ignoreLayout"); set => Native.SetBool(id, "ignoreLayout", value); }
        public float minWidth { get => Native.GetFloat(id, "minWidth", -1f); set => Native.SetFloat(id, "minWidth", value); }
        public float minHeight { get => Native.GetFloat(id, "minHeight", -1f); set => Native.SetFloat(id, "minHeight", value); }
        public float preferredWidth { get => Native.GetFloat(id, "preferredWidth", -1f); set => Native.SetFloat(id, "preferredWidth", value); }
        public float preferredHeight { get => Native.GetFloat(id, "preferredHeight", -1f); set => Native.SetFloat(id, "preferredHeight", value); }
        public float flexibleWidth { get => Native.GetFloat(id, "flexibleWidth", -1f); set => Native.SetFloat(id, "flexibleWidth", value); }
        public float flexibleHeight { get => Native.GetFloat(id, "flexibleHeight", -1f); set => Native.SetFloat(id, "flexibleHeight", value); }
    }

    public sealed class RectMask2D : Behaviour
    {
        public float4 padding
        {
            get => new(Native.GetFloat(id, "paddingLeft"), Native.GetFloat(id, "paddingBottom"),
                       Native.GetFloat(id, "paddingRight"), Native.GetFloat(id, "paddingTop"));
            set
            {
                Native.SetFloat(id, "paddingLeft", value.x);
                Native.SetFloat(id, "paddingBottom", value.y);
                Native.SetFloat(id, "paddingRight", value.z);
                Native.SetFloat(id, "paddingTop", value.w);
            }
        }
    }

    public sealed class Mask : Behaviour
    {
        public bool showMaskGraphic { get => Native.GetBool(id, "showMaskGraphic", true); set => Native.SetBool(id, "showMaskGraphic", value); }
    }

    public enum ScrollMovementType { Unrestricted = 0, Elastic = 1, Clamped = 2 }

    public sealed class ScrollRect : Behaviour
    {
        public RectTransform? content
        {
            get { uint g = (uint)Native.GetInt(id, "content"); return g == 0 ? null : GameObject.FromId(g)?.GetComponent<RectTransform>(); }
            set => Native.SetInt(id, "content", value != null && value.Exists ? (int)value.gameObject.id : 0);
        }
        public RectTransform? viewport
        {
            get { uint g = (uint)Native.GetInt(id, "viewport"); return g == 0 ? null : GameObject.FromId(g)?.GetComponent<RectTransform>(); }
            set => Native.SetInt(id, "viewport", value != null && value.Exists ? (int)value.gameObject.id : 0);
        }
        public bool horizontal { get => Native.GetBool(id, "horizontal", true); set => Native.SetBool(id, "horizontal", value); }
        public bool vertical { get => Native.GetBool(id, "vertical", true); set => Native.SetBool(id, "vertical", value); }
        public ScrollMovementType movementType { get => (ScrollMovementType)Native.GetInt(id, "movementType", 2); set => Native.SetInt(id, "movementType", (int)value); }
        public float elasticity { get => Native.GetFloat(id, "elasticity", 0.1f); set => Native.SetFloat(id, "elasticity", value); }
        public float scrollSensitivity { get => Native.GetFloat(id, "scrollSensitivity", 25f); set => Native.SetFloat(id, "scrollSensitivity", value); }
        public float2 normalizedPosition
        {
            get => Native.GetVec2(id, "normalizedPosition");
            set => Native.Service("ui.scrollNormalized", gameObject.id.ToString(CultureInfo.InvariantCulture),
                                  string.Create(CultureInfo.InvariantCulture, $"{value.x} {value.y}"));
        }
        public float horizontalNormalizedPosition { get => normalizedPosition.x; set => normalizedPosition = new float2(value, normalizedPosition.y); }
        public float verticalNormalizedPosition { get => normalizedPosition.y; set => normalizedPosition = new float2(normalizedPosition.x, value); }
    }

    public sealed class Outline : Behaviour
    {
        public Color effectColor { get => Native.GetColor(id, "effectColor"); set => Native.SetColor(id, "effectColor", value); }
        public float2 effectDistance { get => Native.GetVec2(id, "effectDistance"); set => Native.SetVec2(id, "effectDistance", value); }
    }

    public sealed class Shadow : Behaviour
    {
        public Color effectColor { get => Native.GetColor(id, "effectColor"); set => Native.SetColor(id, "effectColor", value); }
        public float2 effectDistance { get => Native.GetVec2(id, "effectDistance"); set => Native.SetVec2(id, "effectDistance", value); }
    }

    public sealed class Image : Behaviour
    {
        // Sliced and Tiled use the sprite's border (texture import settings, TextureImporter.spriteBorder).
        public enum Type { Simple = 0, Sliced = 1, Tiled = 2, Filled = 3 }

        public Color color { get => Native.GetColor(id, "color"); set => Native.SetColor(id, "color", value); }
        // Texture/sprite asset reference (GUID, "GUID#subsprite" or "builtin:<Name>"); empty draws a solid colour.
        public string sprite { get => Native.GetString(id, "sprite"); set => Native.SetString(id, "sprite", value); }
        public Sprite? spriteAsset
        {
            get => Sprite.FromRef(sprite);
            set => sprite = value?.reference ?? "";
        }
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
        // Font asset reference (GUID or "file:..."); empty uses the default font.
        public string font { get => Native.GetString(id, "font"); set => Native.SetString(id, "font", value ?? ""); }
        public Font? fontAsset
        {
            get => Font.FromRef(font);
            set => font = value?.reference ?? "";
        }
        public float fontSize { get => Native.GetFloat(id, "fontSize", 24f); set => Native.SetFloat(id, "fontSize", value); }
        public Color color { get => Native.GetColor(id, "color"); set => Native.SetColor(id, "color", value); }
        public TextAnchor alignment { get => (TextAnchor)Native.GetInt(id, "alignment"); set => Native.SetInt(id, "alignment", (int)value); }
        public bool wrap { get => Native.GetBool(id, "wrap", true); set => Native.SetBool(id, "wrap", value); }
        public bool raycastTarget { get => Native.GetBool(id, "raycastTarget"); set => Native.SetBool(id, "raycastTarget", value); }
        public bool supportRichText { get => Native.GetBool(id, "richText", true); set => Native.SetBool(id, "richText", value); }
        public bool outlineEnabled { get => Native.GetBool(id, "outlineEnabled"); set => Native.SetBool(id, "outlineEnabled", value); }
        public Color outlineColor { get => Native.GetColor(id, "outlineColor"); set => Native.SetColor(id, "outlineColor", value); }
        public float2 outlineDistance { get => Native.GetVec2(id, "outlineDistance"); set => Native.SetVec2(id, "outlineDistance", value); }
        public bool shadowEnabled { get => Native.GetBool(id, "shadowEnabled"); set => Native.SetBool(id, "shadowEnabled", value); }
        public Color shadowColor { get => Native.GetColor(id, "shadowColor"); set => Native.SetColor(id, "shadowColor", value); }
        public float2 shadowDistance { get => Native.GetVec2(id, "shadowDistance"); set => Native.SetVec2(id, "shadowDistance", value); }
    }

    public enum NavigationMode { Automatic = 0, Horizontal = 1, Vertical = 2, Explicit = 3, None = 4 }

    public sealed class Button : Behaviour
    {
        public bool interactable { get => Native.GetBool(id, "interactable", true); set => Native.SetBool(id, "interactable", value); }
        public Color normalColor { get => Native.GetColor(id, "normalColor"); set => Native.SetColor(id, "normalColor", value); }
        public Color highlightedColor { get => Native.GetColor(id, "hoverColor"); set => Native.SetColor(id, "hoverColor", value); }
        public Color pressedColor { get => Native.GetColor(id, "pressedColor"); set => Native.SetColor(id, "pressedColor", value); }
        public Color selectedColor { get => Native.GetColor(id, "selectedColor"); set => Native.SetColor(id, "selectedColor", value); }
        public Color disabledColor { get => Native.GetColor(id, "disabledColor"); set => Native.SetColor(id, "disabledColor", value); }
        public NavigationMode navigationMode { get => (NavigationMode)Native.GetInt(id, "navigationMode"); set => Native.SetInt(id, "navigationMode", (int)value); }
        public GameObject? selectOnUp
        {
            get { uint g = (uint)Native.GetInt(id, "selectOnUp"); return g == 0 ? null : GameObject.FromId(g); }
            set => Native.SetInt(id, "selectOnUp", value != null && value.Exists ? (int)value.id : 0);
        }
        public GameObject? selectOnDown
        {
            get { uint g = (uint)Native.GetInt(id, "selectOnDown"); return g == 0 ? null : GameObject.FromId(g); }
            set => Native.SetInt(id, "selectOnDown", value != null && value.Exists ? (int)value.id : 0);
        }
        public GameObject? selectOnLeft
        {
            get { uint g = (uint)Native.GetInt(id, "selectOnLeft"); return g == 0 ? null : GameObject.FromId(g); }
            set => Native.SetInt(id, "selectOnLeft", value != null && value.Exists ? (int)value.id : 0);
        }
        public GameObject? selectOnRight
        {
            get { uint g = (uint)Native.GetInt(id, "selectOnRight"); return g == 0 ? null : GameObject.FromId(g); }
            set => Native.SetInt(id, "selectOnRight", value != null && value.Exists ? (int)value.id : 0);
        }
        public event Action? onClick;
        internal void RaiseClick() => onClick?.Invoke();

        // Adds a serialized persistent onClick listener (calls `methodName` on scripts attached to `target`).
        public void AddPersistentListener(GameObject target, string methodName)
        {
            if (target == null || !target.Exists || string.IsNullOrEmpty(methodName)) return;
            Native.Service("ui.buttonAddClick", id.ToString(CultureInfo.InvariantCulture),
                           string.Create(CultureInfo.InvariantCulture, $"{target.id} {methodName}"));
        }

        public void AddPersistentListener(GameObject target, string methodName, int arg)
            => AddPersistentListenerJson(target, methodName, "int", arg);

        public void AddPersistentListener(GameObject target, string methodName, bool arg)
            => AddPersistentListenerJson(target, methodName, "bool", arg);

        public void AddPersistentListener(GameObject target, string methodName, float arg)
            => AddPersistentListenerJson(target, methodName, "float", arg);

        public void AddPersistentListener(GameObject target, string methodName, string arg)
            => AddPersistentListenerJson(target, methodName, "string", arg ?? "");

        void AddPersistentListenerJson(GameObject target, string methodName, string argType, object arg)
        {
            if (target == null || !target.Exists || string.IsNullOrEmpty(methodName)) return;
            using var ms = new System.IO.MemoryStream();
            using (var w = new System.Text.Json.Utf8JsonWriter(ms))
            {
                w.WriteStartObject();
                w.WriteNumber("target", target.id);
                w.WriteString("method", methodName);
                w.WriteString("argType", argType);
                switch (arg)
                {
                    case int i: w.WriteNumber("arg", i); break;
                    case bool b: w.WriteBoolean("arg", b); break;
                    case float f: w.WriteNumber("arg", f); break;
                    case string s: w.WriteString("arg", s); break;
                }
                w.WriteEndObject();
            }
            Native.Service("ui.buttonAddClick", id.ToString(CultureInfo.InvariantCulture),
                           System.Text.Encoding.UTF8.GetString(ms.ToArray()));
        }

        public void ClearPersistentListeners()
            => Native.Service("ui.buttonClearClicks", id.ToString(CultureInfo.InvariantCulture));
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

    // ---- pointer events & EventSystem -----------------------------------------------
    public sealed class PointerEventData
    {
        public float2 position { get; internal set; }
        public GameObject? pointerTarget { get; internal set; }
        public int button { get; internal set; }
    }

    public interface IPointerEnterHandler { void OnPointerEnter(PointerEventData eventData); }
    public interface IPointerExitHandler { void OnPointerExit(PointerEventData eventData); }
    public interface IPointerDownHandler { void OnPointerDown(PointerEventData eventData); }
    public interface IPointerUpHandler { void OnPointerUp(PointerEventData eventData); }
    public interface IPointerClickHandler { void OnPointerClick(PointerEventData eventData); }

    public static unsafe class EventSystem
    {
        // True while the pointer is over a UI element that blocks input (use it to ignore clicks meant for the UI).
        public static bool isPointerOverGameObject => Native.Api.UiPointerOver() != 0;

        public static GameObject? currentSelectedGameObject
        {
            get
            {
                uint go = (uint)Native.ServiceFloat("ui.getSelected");
                return go == 0 ? null : GameObject.FromId(go);
            }
        }

        public static void SetSelectedGameObject(GameObject? selected)
            => Native.Service("ui.setSelected", selected != null && selected.Exists ? selected.id.ToString(CultureInfo.InvariantCulture) : "0");
    }

    internal static unsafe class UIEvents
    {
        internal static void Dispatch(uint comp, int kind, float value)
        {
            if (kind >= 2 && kind <= 5)
            {
                ScriptHost.DispatchPointerEvent(comp, kind);
                return;
            }
            if (kind == 0)
            {
                uint go = Native.Api.CompGetGameObject(comp);
                if (go != 0) ScriptHost.DispatchPointerEvent(go, 0);
            }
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
