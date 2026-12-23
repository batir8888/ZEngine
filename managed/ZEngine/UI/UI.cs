using System;
using System.Collections.Generic;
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
                unsafe
                {
                    float* r = stackalloc float[4];
                    return Native.Api.UiOp(2, goId, 0, null, r) != 0 ? new Rect(r[0], r[1], r[2], r[3]) : Rect.zero;
                }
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
            unsafe
            {
                float* p = stackalloc float[4] { screenPoint.x, screenPoint.y, 0f, 0f };
                if (Native.Api.UiOp(3, rect.gameObject.id, camGo, p, p + 2) == 0) return false;
                localPoint = new float2(p[2], p[3]);
                return true;
            }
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
            set { unsafe { float* p = stackalloc float[2] { value.x, value.y }; Native.Api.UiOp(4, gameObject.id, 0, p, null); } }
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

        string? _cachedSpriteRef;
        Sprite? _cachedSprite;

        public Color color { get => Native.GetColor(id, "color"); set => Native.SetColor(id, "color", value); }
        // Texture/sprite asset reference (GUID, "GUID#subsprite" or "builtin:<Name>"); empty draws a solid colour.
        public string sprite { get => Native.GetString(id, "sprite"); set => Native.SetString(id, "sprite", value); }
        public Sprite? spriteAsset
        {
            get
            {
                string r = sprite;
                if (string.IsNullOrEmpty(r)) { _cachedSpriteRef = null; _cachedSprite = null; return null; }
                if (string.Equals(_cachedSpriteRef, r, StringComparison.Ordinal)) return _cachedSprite;
                _cachedSpriteRef = r;
                _cachedSprite = Sprite.FromRef(r);
                return _cachedSprite;
            }
            set
            {
                string r = value?.reference ?? "";
                sprite = r;
                _cachedSpriteRef = r.Length > 0 ? r : null;
                _cachedSprite = value;
            }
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
        string? _cachedFontRef;
        Font? _cachedFont;

        public string text { get => Native.GetString(id, "text"); set => Native.SetString(id, "text", value); }
        // Font asset reference (GUID or "file:..."); empty uses the default font.
        public string font { get => Native.GetString(id, "font"); set => Native.SetString(id, "font", value ?? ""); }
        public Font? fontAsset
        {
            get
            {
                string r = font;
                if (string.IsNullOrEmpty(r)) { _cachedFontRef = null; _cachedFont = null; return null; }
                if (string.Equals(_cachedFontRef, r, StringComparison.Ordinal)) return _cachedFont;
                _cachedFontRef = r;
                _cachedFont = Font.FromRef(r);
                return _cachedFont;
            }
            set
            {
                string r = value?.reference ?? "";
                font = r;
                _cachedFontRef = r.Length > 0 ? r : null;
                _cachedFont = value;
            }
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

    /// Composite dropdown selector widget built from Canvas UI primitives (`Button` + `Text` + `VerticalLayoutGroup`
    /// + high-sort popup overlay). Use `Dropdown.Create(...)` to instantiate inside any Canvas hierarchy.
    public sealed class Dropdown
    {
        public GameObject gameObject { get; }
        public RectTransform rectTransform { get; }
        public Button button { get; }
        public Text captionText { get; }
        public event Action<int>? onValueChanged;

        readonly List<string> _options = new();
        readonly GameObject _popupGo;
        readonly Transform _listRoot;
        readonly Color _itemBg;
        readonly Color _itemHover;
        readonly Color _textColor;
        readonly float _itemHeight;
        readonly float _fontSize;
        int _value;
        bool _expanded;

        public IReadOnlyList<string> options => _options;
        public bool isExpanded => _expanded;

        public int value
        {
            get => _value;
            set => SetValueInternal(value, notify: true);
        }

        public void SetValueWithoutNotify(int index) => SetValueInternal(index, notify: false);

        public void SetOptions(IEnumerable<string> items, int selectedIndex = 0)
        {
            _options.Clear();
            foreach (string item in items) _options.Add(item ?? "");
            _value = _options.Count > 0 ? Math.Clamp(selectedIndex, 0, _options.Count - 1) : 0;
            RebuildItems();
            RefreshShownValue();
        }

        public void RefreshShownValue()
        {
            string label = (_value >= 0 && _value < _options.Count) ? _options[_value] : "";
            captionText.text = $"{label}  v";
        }

        public void Show()
        {
            if (_options.Count == 0) return;
            _expanded = true;
            _popupGo.SetActive(true);
        }

        public void Hide()
        {
            _expanded = false;
            _popupGo.SetActive(false);
        }

        public void Toggle()
        {
            if (_expanded) Hide(); else Show();
        }

        void SetValueInternal(int index, bool notify)
        {
            int clamped = _options.Count > 0 ? Math.Clamp(index, 0, _options.Count - 1) : 0;
            bool changed = clamped != _value;
            _value = clamped;
            RefreshShownValue();
            if (notify && changed) onValueChanged?.Invoke(_value);
        }

        void RebuildItems()
        {
            for (int i = _listRoot.childCount - 1; i >= 0; i--)
            {
                Object.Destroy(_listRoot.GetChild(i).gameObject);
            }
            for (int i = 0; i < _options.Count; i++)
            {
                int idx = i;
                var itemGo = new GameObject($"Option_{idx}");
                itemGo.transform.SetParent(_listRoot, false);
                var rt = itemGo.AddComponent<RectTransform>();
                rt.anchorMin = new float2(0f, 1f);
                rt.anchorMax = new float2(1f, 1f);
                rt.pivot = new float2(0.5f, 1f);
                rt.sizeDelta = new float2(0f, _itemHeight);
                var le = itemGo.AddComponent<LayoutElement>();
                le.preferredHeight = _itemHeight;
                le.minHeight = _itemHeight;
                var img = itemGo.AddComponent<Image>();
                img.color = _itemBg;
                var btn = itemGo.AddComponent<Button>();
                btn.normalColor = _itemBg;
                btn.highlightedColor = _itemHover;
                btn.pressedColor = _itemBg;
                btn.onClick += () =>
                {
                    SetValueInternal(idx, notify: true);
                    Hide();
                };
                var lblGo = new GameObject("Label");
                lblGo.transform.SetParent(itemGo.transform, false);
                var lrt = lblGo.AddComponent<RectTransform>();
                lrt.anchorMin = float2.zero;
                lrt.anchorMax = new float2(1f, 1f);
                lrt.anchoredPosition = float2.zero;
                lrt.sizeDelta = new float2(-16f, 0f);
                var txt = lblGo.AddComponent<Text>();
                txt.text = _options[idx];
                txt.fontSize = _fontSize;
                txt.color = _textColor;
                txt.alignment = TextAnchor.MiddleLeft;
                txt.raycastTarget = false;
            }
            var prt = _popupGo.GetComponent<RectTransform>();
            if (prt != null)
            {
                prt.sizeDelta = new float2(0f, Math.Max(_itemHeight, _options.Count * _itemHeight + 8f));
            }
        }

        Dropdown(
            GameObject root, RectTransform rt, Button btn, Text caption, GameObject popup, Transform listRoot,
            Color itemBg, Color itemHover, Color textColor, float itemHeight, float fontSize)
        {
            gameObject = root;
            rectTransform = rt;
            button = btn;
            captionText = caption;
            _popupGo = popup;
            _listRoot = listRoot;
            _itemBg = itemBg;
            _itemHover = itemHover;
            _textColor = textColor;
            _itemHeight = itemHeight;
            _fontSize = fontSize;
            btn.onClick += Toggle;
        }

        public static Dropdown Create(
            Transform parent,
            string name,
            float2 anchorMin,
            float2 anchorMax,
            float2 pivot,
            float2 anchoredPosition,
            float2 sizeDelta,
            IEnumerable<string> options,
            int initialValue = 0,
            float fontSize = 13f,
            float itemHeight = 28f,
            Color? normalColor = null,
            Color? highlightedColor = null,
            Color? popupBgColor = null,
            Color? textColor = null)
        {
            Color bg = normalColor ?? new Color(0.14f, 0.18f, 0.25f, 1f);
            Color hover = highlightedColor ?? new Color(0.22f, 0.28f, 0.38f, 1f);
            Color popBg = popupBgColor ?? new Color(0.08f, 0.11f, 0.16f, 0.98f);
            Color txtCol = textColor ?? new Color(0.96f, 0.95f, 0.91f, 1f);

            var go = new GameObject(name);
            go.transform.SetParent(parent, false);
            var rt = go.AddComponent<RectTransform>();
            rt.anchorMin = anchorMin;
            rt.anchorMax = anchorMax;
            rt.pivot = pivot;
            rt.anchoredPosition = anchoredPosition;
            rt.sizeDelta = sizeDelta;
            var img = go.AddComponent<Image>();
            img.color = bg;
            var btn = go.AddComponent<Button>();
            btn.normalColor = bg;
            btn.highlightedColor = hover;
            btn.pressedColor = bg;

            var capGo = new GameObject("Caption");
            capGo.transform.SetParent(go.transform, false);
            var crt = capGo.AddComponent<RectTransform>();
            crt.anchorMin = float2.zero;
            crt.anchorMax = new float2(1f, 1f);
            crt.anchoredPosition = float2.zero;
            crt.sizeDelta = new float2(-14f, 0f);
            var cap = capGo.AddComponent<Text>();
            cap.fontSize = fontSize;
            cap.color = txtCol;
            cap.alignment = TextAnchor.MiddleCenter;
            cap.raycastTarget = false;

            var popupGo = new GameObject("DropdownList");
            popupGo.transform.SetParent(go.transform, false);
            var prt = popupGo.AddComponent<RectTransform>();
            prt.anchorMin = new float2(0f, 0f);
            prt.anchorMax = new float2(1f, 0f);
            prt.pivot = new float2(0.5f, 1f);
            prt.anchoredPosition = new float2(0f, -2f);
            prt.sizeDelta = new float2(0f, itemHeight);
            var pImg = popupGo.AddComponent<Image>();
            pImg.color = popBg;
            var vlg = popupGo.AddComponent<VerticalLayoutGroup>();
            vlg.spacing = 2f;
            vlg.paddingTop = 4f;
            vlg.paddingBottom = 4f;
            vlg.paddingLeft = 4f;
            vlg.paddingRight = 4f;
            vlg.childControlWidth = true;
            vlg.childControlHeight = true;
            vlg.childForceExpandWidth = true;
            vlg.childForceExpandHeight = false;
            popupGo.SetActive(false);

            var dd = new Dropdown(go, rt, btn, cap, popupGo, popupGo.transform, bg, hover, txtCol, itemHeight, fontSize);
            dd.SetOptions(options, initialValue);
            return dd;
        }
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
                uint go = (uint)Native.Api.UiOp(0, 0, 0, null, null);
                return go == 0 ? null : GameObject.FromId(go);
            }
        }

        public static void SetSelectedGameObject(GameObject? selected)
            => Native.Api.UiOp(1, selected != null && selected.Exists ? selected.id : 0u, 0, null, null);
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
