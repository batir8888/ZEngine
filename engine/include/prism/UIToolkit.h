// Prism Engine — UI Toolkit (FR-UIS-02): retained-mode UI for the game and the editor.
//
// A Panel owns a tree of VisualElements. Elements are styled by USS style sheets (CSS-like: selectors by type,
// .class, #name and :pseudo-state, variables, transitions), laid out with flexbox (Yoga) and built in code or from
// UXML documents. Events (pointer, keyboard, focus, change) trickle down and bubble up the tree. A Panel paints
// into a backend-neutral DrawList that the game renderer or the editor (ImGui) draws.
#pragma once

#include <functional>
#include <memory>
#include <unordered_map>

#include "prism/Core.h"
#include "prism/Math.h"

struct YGNode;
struct YGConfig;

namespace prism {
class Texture;
class FontAtlas;
}  // namespace prism

namespace prism::uitk {

class VisualElement;
class Panel;
class Painter;

// ------------------------------------------------------------------ geometry
struct Rect {
    float x = 0, y = 0, w = 0, h = 0;
    bool Contains(Vec2 p) const { return p.x >= x && p.y >= y && p.x < x + w && p.y < y + h; }
    Rect Intersect(const Rect& o) const;
    float Right() const { return x + w; }
    float Bottom() const { return y + h; }
};

// 2D affine transform: p' = (a*x + c*y + tx, b*x + d*y + ty).
struct Affine {
    float a = 1, b = 0, c = 0, d = 1, tx = 0, ty = 0;
    Vec2 Apply(Vec2 p) const { return {a * p.x + c * p.y + tx, b * p.x + d * p.y + ty}; }
    Affine operator*(const Affine& o) const;   // this after o
    Affine Inverse() const;
    static Affine Translate(float x, float y) { Affine t; t.tx = x; t.ty = y; return t; }
    static Affine Scale(float sx, float sy) { Affine t; t.a = sx; t.d = sy; return t; }
    static Affine Rotate(float degrees);
};

// ------------------------------------------------------------------ styles (USS)
enum class Unit : uint8_t { Undefined, Auto, None, Px, Percent };
struct Length {
    float v = 0;
    Unit unit = Unit::Undefined;
    static Length Px(float v) { return {v, Unit::Px}; }
    static Length Pct(float v) { return {v, Unit::Percent}; }
    static Length Auto() { return {0, Unit::Auto}; }
    float Resolve(float ref) const { return unit == Unit::Percent ? v * ref * 0.01f : unit == Unit::Px ? v : 0.0f; }
    bool operator==(const Length& o) const { return v == o.v && unit == o.unit; }
};

struct Token {
    enum Type : uint8_t { Ident, Number, Dimension, Percent, Hash, String, Function, Comma, Slash };
    Type type = Ident;
    std::string text;            // identifier, hash digits, string contents, unit, function name
    float num = 0;
    std::vector<Token> args;     // function arguments
};

enum class Prop : uint16_t {
    Display, Visibility, Overflow, Position, Left, Top, Right, Bottom, Width, Height, MinWidth, MinHeight, MaxWidth, MaxHeight,
    FlexDirection, FlexWrap, FlexGrow, FlexShrink, FlexBasis, AlignItems, AlignSelf, AlignContent, JustifyContent,
    MarginLeft, MarginTop, MarginRight, MarginBottom, PaddingLeft, PaddingTop, PaddingRight, PaddingBottom,
    BorderLeftWidth, BorderTopWidth, BorderRightWidth, BorderBottomWidth,
    BorderLeftColor, BorderTopColor, BorderRightColor, BorderBottomColor,
    BorderTopLeftRadius, BorderTopRightRadius, BorderBottomRightRadius, BorderBottomLeftRadius,
    BackgroundColor, BackgroundImage, BackgroundImageTint, BackgroundScaleMode,
    Color, FontSize, Font, FontStyle, TextAlign, WhiteSpace, TextOverflow, LetterSpacing,
    Opacity, Cursor, Rotate, Scale, Translate, TransformOrigin,
    TransitionProperty, TransitionDuration, TransitionTimingFunction, TransitionDelay,
    SliceLeft, SliceTop, SliceRight, SliceBottom,
    Count
};
const char* PropName(Prop p);
bool PropFromName(const std::string& name, Prop& out);
bool PropInherited(Prop p);

struct Declaration {
    std::string name;            // property name (or "--variable")
    Prop prop = Prop::Count;     // Count for custom variables
    std::vector<Token> value;
    bool hasVar = false;
};

struct SimpleSelector {
    std::string type, id;
    std::vector<std::string> classes;
    uint32_t pseudo = 0;         // PseudoState bits required
    uint32_t notPseudo = 0;      // :not(:hover) style negations of pseudo states
    bool any = false;            // *
};
struct ComplexSelector {
    std::vector<SimpleSelector> parts;   // left to right
    std::vector<char> combinators;       // between parts: ' ' descendant, '>' child
    int specificity = 0;
};
struct StyleRule {
    std::vector<ComplexSelector> selectors;
    std::vector<Declaration> declarations;
    int line = 0;
};

class StyleSheet {
public:
    static std::shared_ptr<StyleSheet> Parse(const std::string& text, const std::string& path = "");
    std::vector<StyleRule> rules;
    std::vector<std::string> errors;      // "line N: message"
    std::string path;                     // project path (for resolving url())
    std::vector<std::string> imports;     // @import url(...) paths, already resolved
    std::vector<std::shared_ptr<StyleSheet>> importedSheets;
};
// Parses "prop: value; prop: value" (inline style attribute).
std::vector<Declaration> ParseDeclarations(const std::string& text, std::vector<std::string>* errors = nullptr);

enum PseudoState : uint32_t {
    kHover = 1, kActive = 2, kFocus = 4, kChecked = 8, kDisabled = 16, kRoot = 32, kSelected = 64, kInactive = 128
};

enum class Align : uint8_t { Auto, FlexStart, Center, FlexEnd, Stretch, SpaceBetween, SpaceAround, SpaceEvenly, Baseline };
enum class TextAnchor : uint8_t { UpperLeft, UpperCenter, UpperRight, MiddleLeft, MiddleCenter, MiddleRight, LowerLeft, LowerCenter, LowerRight };
enum class Cursor : uint8_t { Arrow, Text, ResizeHorizontal, ResizeVertical, Link, Move, NotAllowed, ResizeUpLeft, ResizeUpRight };
enum class Ease : uint8_t { Ease, Linear, EaseIn, EaseOut, EaseInOut };

struct ComputedStyle {
    bool displayNone = false, hidden = false, overflowHidden = false, absolute = false;
    Length left, top, right, bottom;
    Length width = Length::Auto(), height = Length::Auto();
    Length minWidth, minHeight, maxWidth{0, Unit::None}, maxHeight{0, Unit::None};
    uint8_t flexDirection = 2;       // 0 row, 1 row-reverse, 2 column, 3 column-reverse (Unity default: column)
    uint8_t flexWrap = 0;            // 0 nowrap, 1 wrap, 2 wrap-reverse
    float flexGrow = 0, flexShrink = 1;
    Length flexBasis = Length::Auto();
    Align alignItems = Align::Stretch, alignSelf = Align::Auto, alignContent = Align::FlexStart, justifyContent = Align::FlexStart;
    Length margin[4], padding[4];    // left, top, right, bottom
    float borderWidth[4] = {0, 0, 0, 0};
    Color borderColor[4] = {{0, 0, 0, 1}, {0, 0, 0, 1}, {0, 0, 0, 1}, {0, 0, 0, 1}};
    Length radius[4];                // top-left, top-right, bottom-right, bottom-left
    Color background{0, 0, 0, 0};
    std::string backgroundImage;     // resolved project path / "builtin:..." (empty: none)
    Color imageTint{1, 1, 1, 1};
    uint8_t scaleMode = 0;           // 0 stretch-to-fill, 1 scale-and-crop, 2 scale-to-fit
    Color color{0, 0, 0, 1};
    float fontSize = 12;
    std::string font;                // font asset reference ("" = default)
    uint8_t fontStyle = 0;           // 0 normal, 1 bold, 2 italic, 3 bold-and-italic
    TextAnchor textAlign = TextAnchor::UpperLeft;
    bool noWrap = false, ellipsis = false;
    float letterSpacing = 0;
    float opacity = 1;
    Cursor cursor = Cursor::Arrow;
    float rotate = 0;                // degrees
    Vec2 scale{1, 1};
    Length translate[2];
    Length origin[2] = {Length::Pct(50), Length::Pct(50)};
    std::vector<std::string> transitionProperty;
    std::vector<float> transitionDuration, transitionDelay;   // seconds
    std::vector<Ease> transitionEase;
    float slice[4] = {0, 0, 0, 0};
    // Custom properties (--name), inherited; shared between elements until one changes them.
    std::shared_ptr<const std::unordered_map<std::string, std::vector<Token>>> variables;
};

// ------------------------------------------------------------------ drawing
struct DrawVertex {
    float x, y, u, v;
    float r, g, b, a;                // sRGB colour, straight alpha
};
struct DrawCommand {
    const Texture* texture = nullptr;   // null: solid colour
    Rect clip;                       // panel pixels
    uint32_t firstIndex = 0, indexCount = 0;
};
struct DrawList {
    std::vector<DrawVertex> vertices;
    std::vector<uint32_t> indices;
    std::vector<DrawCommand> commands;
    void Clear() { vertices.clear(); indices.clear(); commands.clear(); }
};

// Laid-out text (logical pixels, origin at the top-left of the text box).
struct TextLayout {
    struct Glyph { float x0, y0, x1, y1, u0, v0, u1, v1; uint32_t index; };
    std::vector<Glyph> glyphs;
    std::vector<float> caretX;       // x of the caret before each byte-offset boundary, per line (see lines)
    struct Line { size_t begin, end; float x, y, width; };
    std::vector<Line> lines;
    float width = 0, height = 0, lineHeight = 0, ascent = 0;
    std::shared_ptr<FontAtlas> atlas;
    float scale = 1;                 // atlas pixels per logical pixel
};
TextLayout LayoutText(const std::string& text, const std::string& font, float fontSize, float scale, float maxWidth, bool wrap,
                      TextAnchor align, float boxWidth, float letterSpacing = 0);
Vec2 MeasureText(const std::string& text, const std::string& font, float fontSize, float scale, float maxWidth, bool wrap);

// Paints into a DrawList with a transform, clip rectangle and opacity stack. Also the vector API used by
// generateVisualContent (paths, fill, stroke), like Unity's Painter2D.
class Painter {
public:
    explicit Painter(DrawList& dl) : dl_(dl) {}
    Affine transform;
    float opacity = 1;
    Rect clip{-1e6f, -1e6f, 2e6f, 2e6f};
    float pixelRatio = 1;   // device pixels per painted unit (Panel::renderScale): text origins snap to this grid

    void FillRect(const Rect& r, Color c, const float radii[4] = nullptr);
    void Border(const Rect& r, const float widths[4], const Color colors[4], const float radii[4]);
    void Image(const Rect& r, const Texture* tex, Rect uv, Color tint);
    void Text(const TextLayout& t, Vec2 origin, Color c);
    void Triangles(const std::vector<Vec2>& pts, const std::vector<uint32_t>& idx, Color c);

    // Paths.
    void BeginPath() { path_.clear(); subpaths_.clear(); }
    void MoveTo(Vec2 p);
    void LineTo(Vec2 p);
    void ArcTo(Vec2 center, float radius, float startDeg, float endDeg);
    void BezierTo(Vec2 c1, Vec2 c2, Vec2 p);
    void ClosePath();
    void Fill(Color c);              // convex or simple polygons (ear clipping)
    void Stroke(Color c, float width);

    DrawList& List() { return dl_; }

private:
    void Emit(const Texture* tex, size_t firstVertex);
    void FillPolygonAA(const std::vector<Vec2>& pts, Color c);
    DrawList& dl_;
    std::vector<Vec2> path_;
    std::vector<std::pair<std::vector<Vec2>, bool>> subpaths_;   // points, closed
};

// ------------------------------------------------------------------ events
enum class EventType : uint8_t {
    PointerDown, PointerUp, PointerMove, PointerEnter, PointerLeave, Click, Wheel,
    KeyDown, KeyUp, TextInput, FocusIn, FocusOut, Change, AttachToPanel, DetachFromPanel, GeometryChanged,
    ContextClick, Submit,
    DragUpdated, DragPerform,        // host drag & drop over an element (payload in newValue: {"type", "path" | "id"})
    Count
};
enum Modifiers : uint32_t { kShift = 1, kCtrl = 2, kAlt = 4 };
enum class Key : int {
    None = 0, Tab, Left, Right, Up, Down, Home, End, PageUp, PageDown, Backspace, Delete, Enter, Escape, Space,
    A, C, V, X, Z, Y, F2,
    // Other letters and keys (editor canvases and shortcuts).
    B, D, E, F, G, H, I, J, K, L, M, N, O, P, Q, R, S, T, U, W, LeftBracket, RightBracket
};

struct Event {
    EventType type = EventType::PointerMove;
    VisualElement* target = nullptr;
    VisualElement* currentTarget = nullptr;
    int phase = 0;                   // 1 trickle-down, 2 at target, 3 bubble-up
    bool stopped = false, defaultPrevented = false;
    Vec2 position;                   // panel coordinates
    Vec2 localPosition;              // currentTarget's local coordinates
    Vec2 delta;                      // wheel / pointer movement
    int button = 0, clickCount = 0;
    uint32_t modifiers = 0;
    Key key = Key::None;
    uint32_t character = 0;
    Json previousValue, newValue;    // ChangeEvent
    VisualElement* relatedTarget = nullptr;
    void StopPropagation() { stopped = true; }
    void PreventDefault() { defaultPrevented = true; }
};
using EventCallback = std::function<void(Event&)>;

// Two-way data binding: fields with a binding path read and write values of a source.
class BindingSource {
public:
    virtual ~BindingSource() = default;
    virtual Json Get(const std::string& path) = 0;
    virtual bool Set(const std::string& path, const Json& value) = 0;
};

// ------------------------------------------------------------------ elements
enum class PickingMode : uint8_t { Position, Ignore };

class VisualElement {
public:
    VisualElement();
    virtual ~VisualElement();
    VisualElement(const VisualElement&) = delete;
    VisualElement& operator=(const VisualElement&) = delete;

    virtual const char* TypeName() const { return "VisualElement"; }
    uint32_t Handle() const { return handle_; }
    static VisualElement* FromHandle(uint32_t h);

    // Hierarchy. Add / Insert go into the content container (e.g. a ScrollView's content), hierarchy* methods
    // into the element itself.
    VisualElement* Parent() const { return parent_; }
    Panel* GetPanel() const { return panel_; }
    virtual VisualElement* ContentContainer() { return this; }
    VisualElement* Add(std::unique_ptr<VisualElement> child);
    VisualElement* Insert(int index, std::unique_ptr<VisualElement> child);
    template <class T, class... A> T* AddNew(A&&... args) {
        return static_cast<T*>(Add(std::make_unique<T>(std::forward<A>(args)...)));
    }
    VisualElement* HierarchyAdd(std::unique_ptr<VisualElement> child, int index = -1);
    std::unique_ptr<VisualElement> RemoveFromHierarchy();
    void Clear();                    // removes all children of the content container
    int ChildCount() const { return (int)children_.size(); }
    VisualElement* ChildAt(int i) const { return children_[(size_t)i].get(); }
    int IndexInParent() const;
    void BringToFront();
    void SendToBack();
    bool IsAncestorOf(const VisualElement* e) const;

    // Identity and styling.
    std::string name, tooltip, bindingPath, viewDataKey;
    void AddClass(const std::string& c);
    void RemoveClass(const std::string& c);
    void EnableClass(const std::string& c, bool on) { on ? AddClass(c) : RemoveClass(c); }
    void ToggleClass(const std::string& c) { EnableClass(c, !HasClass(c)); }
    bool HasClass(const std::string& c) const;
    const std::vector<std::string>& Classes() const { return classes_; }
    void ClearClasses();
    void SetStyle(const std::string& property, const std::string& value);   // inline style, "" removes
    void SetInlineStyle(const std::string& css);
    std::string InlineStyleText() const;
    const std::vector<Declaration>& InlineDeclarations() const { return inline_; }
    void AddStyleSheet(std::shared_ptr<StyleSheet> s);
    void RemoveStyleSheet(const std::shared_ptr<StyleSheet>& s);
    const std::vector<std::shared_ptr<StyleSheet>>& StyleSheets() const { return sheets_; }
    const ComputedStyle& Style() const { return style_; }
    uint32_t PseudoStates() const { return pseudo_; }
    void SetPseudo(uint32_t state, bool on);

    bool enabledSelf = true;
    void SetEnabled(bool on);
    bool EnabledInHierarchy() const;
    PickingMode pickingMode = PickingMode::Position;
    bool focusable = false;
    int tabIndex = 0;
    bool delegatesFocus = false;     // focusing it focuses the first focusable child
    void* userData = nullptr;
    Json userJson;                   // free data (e.g. scripts)
    Vec2 extraTranslate{0, 0};       // offset applied after layout (scrolling); call MarkDirtyLayout after changing

    // Layout results.
    Rect Layout() const { return layout_; }         // relative to the parent's border box
    Rect WorldBound() const;                        // panel space (bounding box of the transformed rect)
    Rect ContentRect() const;                       // local, inside padding and border
    Affine WorldTransform() const { return world_; }
    Vec2 WorldToLocal(Vec2 p) const { return world_.Inverse().Apply(p); }
    Vec2 LocalToWorld(Vec2 p) const { return world_.Apply(p); }
    void MarkDirtyRepaint();
    void MarkDirtyLayout();
    void MarkDirtyStyle();

    // Events.
    int RegisterCallback(EventType type, EventCallback cb, bool trickleDown = false);
    void UnregisterCallback(int id);
    void SendEvent(Event& e);        // dispatches with this as target
    bool Focus();
    void Blur();
    bool HasFocus() const;

    // Painting: background, border, content, generateVisualContent, children.
    std::function<void(Painter&, const Rect&)> generateVisualContent;
    // generateVisualContent draws state that changes without MarkDirtyRepaint (a live graph, a progress bar):
    // the panel is then repainted every frame instead of only when something marked it dirty.
    bool liveContent = false;

    // Scheduler: runs `fn` after delayMs, then every intervalMs (0 = once). Returns an id for Unschedule.
    int Schedule(std::function<void()> fn, int delayMs, int intervalMs = 0);
    void Unschedule(int id);

    // Queries: by name, class and type name (empty = any).
    VisualElement* Q(const std::string& name, const std::string& cls = "", const std::string& type = "");
    template <class T> T* Q(const std::string& name = "", const std::string& cls = "") {
        std::vector<VisualElement*> all;
        Query(name, cls, "", all);
        for (VisualElement* e : all)
            if (auto* t = dynamic_cast<T*>(e)) return t;
        return nullptr;
    }
    void Query(const std::string& name, const std::string& cls, const std::string& type, std::vector<VisualElement*>& out);
    template <class F> void Visit(F&& f) {
        f(this);
        for (auto& c : children_) c->Visit(f);
    }

    // UXML attributes and data binding (fields override).
    virtual bool SetAttribute(const std::string& attr, const std::string& value);
    virtual bool IsBindable() const { return false; }
    virtual Json GetValueJson() const { return Json(); }
    virtual void SetValueJson(const Json& v, bool notify) { (void)v; (void)notify; }

    // For leaves with intrinsic size (text, images).
    virtual bool HasMeasure() const { return false; }
    virtual Vec2 Measure(float width, int widthMode, float height, int heightMode);   // modes: 0 undefined, 1 exactly, 2 at-most

protected:
    virtual void HandleEvent(Event& e) { (void)e; }  // default action, called for each element on the bubble path
    virtual void PaintContent(Painter& p) { (void)p; }
    virtual void OnAttach() {}
    virtual void OnStyleResolved() {}
    void SendChange(const Json& previous, const Json& now);

private:
    friend class Panel;
    friend class StyleEngine;
    void SetPanel(Panel* p);
    void ApplyYogaStyle();
    void ReadLayout(const Affine& parentWorld, float parentOpacity, bool parentMoved);
    void Paint(Painter& p);

    uint32_t handle_ = 0;
    VisualElement* parent_ = nullptr;
    Panel* panel_ = nullptr;
    std::vector<std::unique_ptr<VisualElement>> children_;
    std::vector<std::string> classes_;
    std::vector<Declaration> inline_;
    std::vector<std::shared_ptr<StyleSheet>> sheets_;
    ComputedStyle style_;
    bool styleDirty_ = true, hasStyle_ = false;
    uint32_t pseudo_ = 0;
    YGNode* yoga_ = nullptr;
    Rect layout_;
    Affine world_;
    struct Callback { int id; EventType type; bool trickle; EventCallback fn; };
    std::vector<Callback> callbacks_;
    // Transitions in flight: property -> (from, to, start, duration, delay, ease) on 4 floats.
    struct Transition { Prop prop; float from[4], to[4]; double start; float duration, delay; Ease ease; };
    std::vector<Transition> transitions_;
};

// Text-bearing elements: Label, Button and the base of most controls with text.
class TextElement : public VisualElement {
public:
    const char* TypeName() const override { return "TextElement"; }
    TextElement();
    explicit TextElement(const std::string& t) : TextElement() { SetText(t); }
    const std::string& Text() const { return text_; }
    void SetText(const std::string& t);
    bool HasMeasure() const override { return ChildCount() == 0; }
    Vec2 Measure(float width, int widthMode, float height, int heightMode) override;
    bool SetAttribute(const std::string& attr, const std::string& value) override;

protected:
    void PaintContent(Painter& p) override;
    std::string text_;

private:
    // Layout of the painted text (ellipsis applied), kept until the text, style, box or font atlas changes.
    struct PaintLayout {
        std::string text, font;
        float fontSize = -1, scale = 0, width = -1, letterSpacing = 0;
        int align = -1;
        bool wrap = false, ellipsis = false;
        size_t glyphs = 0;            // glyphs in the atlas when laid out (a grown atlas may have moved them)
        TextLayout layout;
    };
    PaintLayout paint_;
};

// ------------------------------------------------------------------ panel
class Panel {
public:
    explicit Panel(bool editorPanel = false);
    ~Panel();
    VisualElement* Root() { return root_.get(); }
    VisualElement* Overlay() { return overlay_.get(); }   // popups and menus, above the root
    bool IsEditorPanel() const { return editor_; }

    void SetSize(float width, float height);              // logical pixels
    Vec2 Size() const { return size_; }
    // Where popups (menus, dropdown lists) may go, in panel coordinates; empty: the panel. Hosts whose popups can
    // leave the panel (editor toolbars, docked windows) set a larger area, e.g. the whole window.
    Rect popupArea{0, 0, 0, 0};
    Rect PopupArea() const { return popupArea.w > 0 && popupArea.h > 0 ? popupArea : Rect{0, 0, size_.x, size_.y}; }
    float scale = 1;                                      // physical pixels per logical pixel
    // Device pixels per drawn unit when the host stretches the painted panel (the editor's UI scale): text atlases are
    // rasterized at scale * renderScale and glyphs snap to that pixel grid. 1: the panel is drawn 1:1.
    float renderScale = 1;
    float TextScale() const { return scale * renderScale; }
    void SetRenderScale(float s) { if (s > 0 && s != renderScale) { renderScale = s; MarkAllDirty(); } }
    void AddThemeSheet(std::shared_ptr<StyleSheet> s);
    void ClearThemeSheets() { theme_.clear(); MarkAllDirty(); }
    const std::vector<std::shared_ptr<StyleSheet>>& ThemeSheets() const { return theme_; }

    // Runs scheduled items and transitions, restyles and lays out what changed. dt in seconds.
    void Update(float dt);
    void Paint(DrawList& out);
    // Separate passes for hosts that draw their own content between the tree and the popups (IMGUIContainers).
    void PaintRoot(DrawList& out);
    void PaintOverlay(DrawList& out);
    double Time() const { return time_; }

    // Input in panel (logical) coordinates. Return true when the panel used the event.
    bool PointerMove(Vec2 p, uint32_t modifiers = 0);
    bool PointerDown(Vec2 p, int button, int clickCount = 1, uint32_t modifiers = 0);
    bool PointerUp(Vec2 p, int button, uint32_t modifiers = 0);
    bool Wheel(Vec2 p, Vec2 delta, uint32_t modifiers = 0);
    bool KeyDown(Key key, uint32_t modifiers);
    bool KeyUp(Key key, uint32_t modifiers);
    bool TextInput(uint32_t codepoint);
    void PointerLeftPanel();

    VisualElement* Pick(Vec2 p);
    VisualElement* Hovered() const { return hovered_; }
    VisualElement* Focused() const { return focused_; }
    void SetFocus(VisualElement* e);
    void CapturePointer(VisualElement* e) { capture_ = e; }
    void ReleasePointer(VisualElement* e) { if (capture_ == e) capture_ = nullptr; }
    VisualElement* PointerCapture() const { return capture_; }
    bool WantsTextInput() const;
    Cursor CurrentCursor() const;
    // Tooltip of the element under the pointer after it rested for a moment ("" otherwise).
    std::string ActiveTooltip() const;
    Vec2 PointerPosition() const { return pointer_; }

    // Data binding of a subtree to a source (fields with bindingPath). Values are polled every Update.
    void Bind(VisualElement* root, std::shared_ptr<BindingSource> source);
    void Unbind(VisualElement* root);

    std::function<std::string()> getClipboard;
    std::function<void(const std::string&)> setClipboard;
    // Resolves url()/resource() paths of styles and images to textures.
    std::function<const Texture*(const std::string&)> loadTexture;

    bool NeedsRepaint() const { return repaint_; }
    // The last paint drew an element with liveContent (its picture can change without the panel being marked dirty).
    bool HasLiveContent() const { return liveContent_; }
    // Debugging (UI Toolkit Debugger): every live panel, a name, and a counter bumped on hierarchy changes.
    static const std::vector<Panel*>& All();
    std::string debugName;
    uint64_t StructureVersion() const { return structureVersion_; }
    void BumpStructure() { ++structureVersion_; }
    int LayoutPasses() const { return layoutPasses_; }
    int StylePasses() const { return stylePasses_; }

    // Internal (elements notify the panel).
    void ElementDetached(VisualElement* e);
    void QueueGeometryChanged(VisualElement* e);
    void MarkAllDirty();
    void RequestLayout() { layoutDirty_ = true; repaint_ = true; }
    void RequestRepaint() { repaint_ = true; }
    void RequestStyle() { styleDirty_ = true; repaint_ = true; }
    YGConfig* YogaConfig() const { return yogaConfig_; }
    struct Scheduled { int id; VisualElement* owner; std::function<void()> fn; double due; float interval; };
    int AddScheduled(VisualElement* owner, std::function<void()> fn, int delayMs, int intervalMs);
    void RemoveScheduled(int id);

private:
    friend class VisualElement;
    void Restyle();
    void DoLayout();
    void UpdateHover(Vec2 p, uint32_t mods);
    void Dispatch(Event& e);
    VisualElement* PickIn(VisualElement* e, Vec2 p);
    void FocusNext(bool backwards);
    void PollBindings();

    std::unique_ptr<VisualElement> root_, overlay_;
    bool editor_ = false;
    Vec2 size_{800, 600};
    std::vector<std::shared_ptr<StyleSheet>> theme_;
    YGConfig* yogaConfig_ = nullptr;
    double time_ = 0;
    bool styleDirty_ = true, layoutDirty_ = true, repaint_ = true;
    bool liveContent_ = false;
    int layoutPasses_ = 0, stylePasses_ = 0;
    VisualElement* hovered_ = nullptr;
    VisualElement* focused_ = nullptr;
    VisualElement* capture_ = nullptr;
    VisualElement* pressed_ = nullptr;
    Vec2 pointer_;
    double hoverSince_ = 0;
    std::vector<Scheduled> scheduled_;
    int nextScheduled_ = 1;
    struct Binding { VisualElement* root; std::shared_ptr<BindingSource> source; std::unordered_map<VisualElement*, Json> last; };
    std::vector<Binding> bindings_;
    std::vector<VisualElement*> geometryChanged_;
    uint64_t structureVersion_ = 1;
};

// Style rules that apply to an element (cascade order), for debugging tools.
struct MatchedRule {
    std::string selector, sheet;     // selector text and the sheet's path ("" for inline)
    int line = 0, specificity = 0;
    std::vector<std::string> declarations;   // "property: value"
};
std::vector<MatchedRule> MatchedRules(VisualElement& e);
std::string TokensText(const std::vector<Token>& tokens);   // USS text of a parsed value

// ------------------------------------------------------------------ UXML
class VisualTreeAsset {
public:
    struct Node {
        std::string type;            // element type without namespace prefix
        std::vector<std::pair<std::string, std::string>> attributes;
        std::vector<Node> children;
        std::string text;            // inner text
        int line = 0;
    };
    static std::shared_ptr<VisualTreeAsset> Parse(const std::string& text, const std::string& path = "");
    static std::shared_ptr<VisualTreeAsset> Load(const std::string& projectPath);   // cached by file stamp
    // Builds the tree under `target` (style sheets attach to `target`). Returns the first created element.
    VisualElement* CloneTree(VisualElement* target) const;
    std::unique_ptr<VisualElement> Instantiate() const;   // a TemplateContainer holding the tree
    std::string Serialize() const;
    Node root;
    std::vector<std::string> errors;
    std::string path;
    std::vector<std::shared_ptr<StyleSheet>> styleSheets;            // <Style src>
    std::unordered_map<std::string, std::string> templates;          // <Template name src>
};

std::shared_ptr<StyleSheet> LoadStyleSheet(const std::string& projectPath);           // cached by file stamp
std::string ResolveAssetPath(const std::string& base, const std::string& url);        // url relative to a document

// Element factory (UXML type name -> constructor). Custom elements register here.
using ElementFactory = std::function<std::unique_ptr<VisualElement>()>;
void RegisterElement(const std::string& typeName, ElementFactory f);
std::unique_ptr<VisualElement> CreateElement(const std::string& typeName);
std::vector<std::string> RegisteredElementTypes();

// Built-in themes (USS text): "dark" for the editor, "runtime" for games.
std::shared_ptr<StyleSheet> DefaultTheme(const std::string& name);

}  // namespace prism::uitk
