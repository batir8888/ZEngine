// Prism Engine — UI Toolkit: visual elements, layout (Yoga), painting, text and the panel (events, focus, binding).
#include <yoga/Yoga.h>

#include <algorithm>
#include <cmath>

#include "prism/Assets.h"
#include "prism/Font.h"
#include "prism/UIToolkit.h"
#include "prism/UIToolkitInternal.h"

namespace prism::uitk {

// ------------------------------------------------------------------ handles
namespace {
// Never destroyed: elements owned by other statics (the engine singleton) may outlive any static map.
std::unordered_map<uint32_t, VisualElement*>& Handles() {
    static auto* h = new std::unordered_map<uint32_t, VisualElement*>();
    return *h;
}
uint32_t g_nextHandle = 1;
int g_nextCallback = 1;

YGConfigRef SharedConfig() {
    static YGConfigRef cfg = [] {
        YGConfigRef c = YGConfigNew();
        YGConfigSetPointScaleFactor(c, 1.0f);
        return c;
    }();
    return cfg;
}

YGSize MeasureThunk(YGNodeConstRef node, float w, YGMeasureMode wm, float h, YGMeasureMode hm) {
    auto* e = static_cast<VisualElement*>(YGNodeGetContext(node));
    auto mode = [](YGMeasureMode m) { return m == YGMeasureModeExactly ? 1 : m == YGMeasureModeAtMost ? 2 : 0; };
    Vec2 s = e ? e->Measure(w, mode(wm), h, mode(hm)) : Vec2{0, 0};
    return {s.x, s.y};
}

// Pseudo states used by sheets in ancestor positions (".a:hover .b"): changing them restyles descendants.
uint32_t g_ancestorPseudoMask = kChecked | kDisabled | kSelected | kFocus;
}  // namespace

void NoteAncestorPseudo(uint32_t mask) { g_ancestorPseudoMask |= mask; }

VisualElement* VisualElement::FromHandle(uint32_t h) {
    auto it = Handles().find(h);
    return it == Handles().end() ? nullptr : it->second;
}

// ------------------------------------------------------------------ element
VisualElement::VisualElement() {
    handle_ = g_nextHandle++;
    Handles()[handle_] = this;
    yoga_ = YGNodeNewWithConfig(SharedConfig());
    YGNodeSetContext(yoga_, this);
}

VisualElement::~VisualElement() {
    if (panel_) panel_->ElementDetached(this);
    children_.clear();
    if (parent_) YGNodeRemoveChild(parent_->yoga_, yoga_);
    YGNodeFree(yoga_);
    Handles().erase(handle_);
}

VisualElement* VisualElement::Add(std::unique_ptr<VisualElement> child) {
    VisualElement* c = ContentContainer();
    return c == this ? HierarchyAdd(std::move(child)) : c->Add(std::move(child));
}

VisualElement* VisualElement::Insert(int index, std::unique_ptr<VisualElement> child) {
    VisualElement* c = ContentContainer();
    return c == this ? HierarchyAdd(std::move(child), index) : c->Insert(index, std::move(child));
}

VisualElement* VisualElement::HierarchyAdd(std::unique_ptr<VisualElement> child, int index) {
    if (!child) return nullptr;
    if (child->parent_) {   // re-parenting an element owned elsewhere is not supported: callers move ownership
        child->parent_ = nullptr;
    }
    VisualElement* raw = child.get();
    if (index < 0 || index > (int)children_.size()) index = (int)children_.size();
    // Leaves with a measure function cannot get Yoga children.
    if (YGNodeHasMeasureFunc(yoga_)) YGNodeSetMeasureFunc(yoga_, nullptr);
    YGNodeInsertChild(yoga_, raw->yoga_, (size_t)index);
    raw->parent_ = this;
    children_.insert(children_.begin() + index, std::move(child));
    raw->MarkDirtyStyle();
    if (panel_) raw->SetPanel(panel_);
    if (panel_) panel_->BumpStructure();
    MarkDirtyLayout();
    return raw;
}

std::unique_ptr<VisualElement> VisualElement::RemoveFromHierarchy() {
    if (!parent_) return nullptr;
    VisualElement* p = parent_;
    auto it = std::find_if(p->children_.begin(), p->children_.end(), [&](auto& c) { return c.get() == this; });
    if (it == p->children_.end()) return nullptr;
    std::unique_ptr<VisualElement> self = std::move(*it);
    p->children_.erase(it);
    YGNodeRemoveChild(p->yoga_, yoga_);
    parent_ = nullptr;
    if (p->panel_) p->panel_->BumpStructure();
    if (panel_) SetPanel(nullptr);
    p->MarkDirtyLayout();
    if (p->children_.empty() && p->HasMeasure()) YGNodeSetMeasureFunc(p->yoga_, MeasureThunk);
    return self;
}

void VisualElement::Clear() {
    VisualElement* c = ContentContainer();
    if (c != this) { c->Clear(); return; }
    while (!children_.empty()) children_.back()->RemoveFromHierarchy();
}

int VisualElement::IndexInParent() const {
    if (!parent_) return -1;
    for (size_t i = 0; i < parent_->children_.size(); ++i)
        if (parent_->children_[i].get() == this) return (int)i;
    return -1;
}

void VisualElement::BringToFront() {
    if (!parent_) return;
    VisualElement* p = parent_;
    auto self = RemoveFromHierarchy();
    p->HierarchyAdd(std::move(self));
}

void VisualElement::SendToBack() {
    if (!parent_) return;
    VisualElement* p = parent_;
    auto self = RemoveFromHierarchy();
    p->HierarchyAdd(std::move(self), 0);
}

bool VisualElement::IsAncestorOf(const VisualElement* e) const {
    for (const VisualElement* a = e ? e->parent_ : nullptr; a; a = a->parent_)
        if (a == this) return true;
    return false;
}

void VisualElement::SetPanel(Panel* p) {
    if (panel_ == p) return;
    if (panel_) {
        Event ev;
        ev.type = EventType::DetachFromPanel;
        ev.target = ev.currentTarget = this;
        for (auto& cb : callbacks_) if (cb.type == EventType::DetachFromPanel) cb.fn(ev);
        panel_->ElementDetached(this);
    }
    panel_ = p;
    for (auto& c : children_) c->SetPanel(p);
    if (p) {
        styleDirty_ = true;
        p->RequestStyle();
        OnAttach();
        Event ev;
        ev.type = EventType::AttachToPanel;
        ev.target = ev.currentTarget = this;
        for (auto& cb : callbacks_) if (cb.type == EventType::AttachToPanel) cb.fn(ev);
    }
}

void VisualElement::AddClass(const std::string& c) {
    if (c.empty() || HasClass(c)) return;
    classes_.push_back(c);
    MarkDirtyStyle();
}

void VisualElement::RemoveClass(const std::string& c) {
    auto it = std::find(classes_.begin(), classes_.end(), c);
    if (it == classes_.end()) return;
    classes_.erase(it);
    MarkDirtyStyle();
}

bool VisualElement::HasClass(const std::string& c) const { return std::find(classes_.begin(), classes_.end(), c) != classes_.end(); }

void VisualElement::ClearClasses() {
    if (classes_.empty()) return;
    classes_.clear();
    MarkDirtyStyle();
}

namespace {
bool SameTokens(const std::vector<Token>& a, const std::vector<Token>& b) {
    if (a.size() != b.size()) return false;
    for (size_t i = 0; i < a.size(); ++i)
        if (a[i].type != b[i].type || a[i].text != b[i].text || a[i].num != b[i].num || !SameTokens(a[i].args, b[i].args)) return false;
    return true;
}
}  // namespace

void VisualElement::SetStyle(const std::string& property, const std::string& value) {
    std::vector<Declaration> d;
    if (!value.empty()) d = ParseDeclarations(property + ":" + value);
    // Setting the value it already has changes nothing: no restyle (controls set styles on every refresh).
    {
        std::vector<const Declaration*> cur;
        for (const Declaration& x : inline_) if (x.name == property) cur.push_back(&x);
        bool same = cur.size() == d.size();
        for (size_t i = 0; same && i < d.size(); ++i)
            same = d[i].name == property && cur[i]->prop == d[i].prop && cur[i]->hasVar == d[i].hasVar && SameTokens(cur[i]->value, d[i].value);
        if (same) return;
    }
    inline_.erase(std::remove_if(inline_.begin(), inline_.end(), [&](const Declaration& x) { return x.name == property; }), inline_.end());
    for (auto& x : d) inline_.push_back(std::move(x));
    MarkDirtyStyle();
}

void VisualElement::SetInlineStyle(const std::string& css) {
    inline_ = ParseDeclarations(css);
    MarkDirtyStyle();
}

std::string VisualElement::InlineStyleText() const {
    std::string out;
    for (auto& d : inline_) out += d.name + ": " + TokensText(d.value) + "; ";
    if (!out.empty()) out.pop_back();
    return out;
}

// Re-serialized from tokens (good enough for UXML round trips and debugging views).
std::string TokensText(const std::vector<Token>& tokens) {
    std::function<std::string(const std::vector<Token>&)> ser = [&](const std::vector<Token>& v) {
        std::string s;
        for (auto& t : v) {
            if (!s.empty() && t.type != Token::Comma) s += ' ';
            switch (t.type) {
                case Token::Number: { char b[32]; std::snprintf(b, sizeof(b), "%g", t.num); s += b; break; }
                case Token::Dimension: { char b[32]; std::snprintf(b, sizeof(b), "%g", t.num); s += b + t.text; break; }
                case Token::Percent: { char b[32]; std::snprintf(b, sizeof(b), "%g%%", t.num); s += b; break; }
                case Token::Hash: s += "#" + t.text; break;
                case Token::String: s += "'" + t.text + "'"; break;
                case Token::Function: s += t.text + "(" + ser(t.args) + ")"; break;
                case Token::Comma: s += ","; break;
                case Token::Slash: s += "/"; break;
                default: s += t.text; break;
            }
        }
        return s;
    };
    return ser(tokens);
}

void VisualElement::AddStyleSheet(std::shared_ptr<StyleSheet> s) {
    if (!s || std::find(sheets_.begin(), sheets_.end(), s) != sheets_.end()) return;
    sheets_.push_back(std::move(s));
    MarkDirtyStyle();
}

void VisualElement::RemoveStyleSheet(const std::shared_ptr<StyleSheet>& s) {
    auto it = std::find(sheets_.begin(), sheets_.end(), s);
    if (it == sheets_.end()) return;
    sheets_.erase(it);
    MarkDirtyStyle();
}

void VisualElement::SetPseudo(uint32_t state, bool on) {
    uint32_t n = on ? (pseudo_ | state) : (pseudo_ & ~state);
    if (n == pseudo_) return;
    pseudo_ = n;
    if (state & g_ancestorPseudoMask) MarkDirtyStyle();
    else {
        styleDirty_ = true;
        if (panel_) panel_->RequestStyle();
    }
}

void VisualElement::SetEnabled(bool on) {
    if (enabledSelf == on) return;
    enabledSelf = on;
    Visit([](VisualElement* e) { e->SetPseudo(kDisabled, !e->EnabledInHierarchy()); });
}

bool VisualElement::EnabledInHierarchy() const {
    for (const VisualElement* e = this; e; e = e->parent_)
        if (!e->enabledSelf) return false;
    return true;
}

Rect VisualElement::WorldBound() const {
    Vec2 p[4] = {world_.Apply({0, 0}), world_.Apply({layout_.w, 0}), world_.Apply({layout_.w, layout_.h}), world_.Apply({0, layout_.h})};
    float x0 = p[0].x, y0 = p[0].y, x1 = x0, y1 = y0;
    for (auto& q : p) { x0 = std::min(x0, q.x); y0 = std::min(y0, q.y); x1 = std::max(x1, q.x); y1 = std::max(y1, q.y); }
    return {x0, y0, x1 - x0, y1 - y0};
}

Rect VisualElement::ContentRect() const {
    float l = YGNodeLayoutGetPadding(yoga_, YGEdgeLeft) + YGNodeLayoutGetBorder(yoga_, YGEdgeLeft);
    float t = YGNodeLayoutGetPadding(yoga_, YGEdgeTop) + YGNodeLayoutGetBorder(yoga_, YGEdgeTop);
    float r = YGNodeLayoutGetPadding(yoga_, YGEdgeRight) + YGNodeLayoutGetBorder(yoga_, YGEdgeRight);
    float b = YGNodeLayoutGetPadding(yoga_, YGEdgeBottom) + YGNodeLayoutGetBorder(yoga_, YGEdgeBottom);
    return {l, t, std::max(0.0f, layout_.w - l - r), std::max(0.0f, layout_.h - t - b)};
}

void VisualElement::MarkDirtyRepaint() { if (panel_) panel_->RequestRepaint(); }

void VisualElement::MarkDirtyLayout() {
    if (YGNodeHasMeasureFunc(yoga_)) YGNodeMarkDirty(yoga_);
    if (panel_) panel_->RequestLayout();
}

void VisualElement::MarkDirtyStyle() {
    Visit([](VisualElement* e) { e->styleDirty_ = true; });
    if (panel_) panel_->RequestStyle();
}

Vec2 VisualElement::Measure(float, int, float, int) { return {0, 0}; }

int VisualElement::RegisterCallback(EventType type, EventCallback cb, bool trickleDown) {
    int id = g_nextCallback++;
    callbacks_.push_back({id, type, trickleDown, std::move(cb)});
    return id;
}

void VisualElement::UnregisterCallback(int id) {
    callbacks_.erase(std::remove_if(callbacks_.begin(), callbacks_.end(), [&](auto& c) { return c.id == id; }), callbacks_.end());
}

void VisualElement::SendEvent(Event& e) {
    e.target = this;
    if (panel_) panel_->Dispatch(e);
    else {
        e.currentTarget = this;
        e.phase = 2;
        auto cbs = callbacks_;
        for (auto& cb : cbs) if (cb.type == e.type) cb.fn(e);
        if (!e.defaultPrevented) HandleEvent(e);
    }
}

void VisualElement::SendChange(const Json& previous, const Json& now) {
    Event e;
    e.type = EventType::Change;
    e.previousValue = previous;
    e.newValue = now;
    SendEvent(e);
}

bool VisualElement::Focus() {
    if (!panel_) return false;
    VisualElement* target = this;
    if (delegatesFocus) {
        VisualElement* found = nullptr;
        Visit([&](VisualElement* e) { if (!found && e != this && e->focusable && e->EnabledInHierarchy()) found = e; });
        if (found) target = found;
    }
    if (!target->focusable) return false;
    panel_->SetFocus(target);
    return true;
}

void VisualElement::Blur() { if (panel_ && panel_->Focused() == this) panel_->SetFocus(nullptr); }
bool VisualElement::HasFocus() const { return panel_ && panel_->Focused() == this; }

int VisualElement::Schedule(std::function<void()> fn, int delayMs, int intervalMs) {
    return panel_ ? panel_->AddScheduled(this, std::move(fn), delayMs, intervalMs) : 0;
}

void VisualElement::Unschedule(int id) { if (panel_) panel_->RemoveScheduled(id); }

VisualElement* VisualElement::Q(const std::string& n, const std::string& cls, const std::string& type) {
    std::vector<VisualElement*> out;
    Query(n, cls, type, out);
    return out.empty() ? nullptr : out[0];
}

void VisualElement::Query(const std::string& n, const std::string& cls, const std::string& type, std::vector<VisualElement*>& out) {
    Visit([&](VisualElement* e) {
        if ((n.empty() || e->name == n) && (cls.empty() || e->HasClass(cls)) && (type.empty() || type == e->TypeName())) out.push_back(e);
    });
}

bool VisualElement::SetAttribute(const std::string& attr, const std::string& value) {
    if (attr == "name") { name = value; MarkDirtyStyle(); return true; }
    if (attr == "class") {
        size_t i = 0;
        while (i < value.size()) {
            size_t e = value.find(' ', i);
            std::string c = value.substr(i, e == std::string::npos ? std::string::npos : e - i);
            if (!c.empty()) AddClass(c);
            if (e == std::string::npos) break;
            i = e + 1;
        }
        return true;
    }
    if (attr == "style") { SetInlineStyle(value); return true; }
    if (attr == "tooltip") { tooltip = value; return true; }
    if (attr == "binding-path") { bindingPath = value; return true; }
    if (attr == "view-data-key") { viewDataKey = value; return true; }
    if (attr == "picking-mode") { pickingMode = value == "Ignore" || value == "ignore" ? PickingMode::Ignore : PickingMode::Position; return true; }
    if (attr == "focusable") { focusable = value == "true"; return true; }
    if (attr == "tabindex") { tabIndex = std::atoi(value.c_str()); return true; }
    if (attr == "enabled") { SetEnabled(value != "false"); return true; }
    return false;
}

// ------------------------------------------------------------------ Yoga mapping
void VisualElement::ApplyYogaStyle() {
    const ComputedStyle& s = style_;
    YGNodeRef n = yoga_;
    YGNodeStyleSetDisplay(n, s.displayNone ? YGDisplayNone : YGDisplayFlex);
    YGNodeStyleSetPositionType(n, s.absolute ? YGPositionTypeAbsolute : YGPositionTypeRelative);
    YGNodeStyleSetOverflow(n, s.overflowHidden ? YGOverflowHidden : YGOverflowVisible);
    auto pos = [&](YGEdge e, const Length& l) {
        if (l.unit == Unit::Px) YGNodeStyleSetPosition(n, e, l.v);
        else if (l.unit == Unit::Percent) YGNodeStyleSetPositionPercent(n, e, l.v);
        else YGNodeStyleSetPosition(n, e, YGUndefined);
    };
    pos(YGEdgeLeft, s.left);
    pos(YGEdgeTop, s.top);
    pos(YGEdgeRight, s.right);
    pos(YGEdgeBottom, s.bottom);
    auto dim = [&](const Length& l, void (*px)(YGNodeRef, float), void (*pct)(YGNodeRef, float), void (*autoF)(YGNodeRef)) {
        if (l.unit == Unit::Px) px(n, l.v);
        else if (l.unit == Unit::Percent) pct(n, l.v);
        else autoF(n);
    };
    dim(s.width, YGNodeStyleSetWidth, YGNodeStyleSetWidthPercent, YGNodeStyleSetWidthAuto);
    dim(s.height, YGNodeStyleSetHeight, YGNodeStyleSetHeightPercent, YGNodeStyleSetHeightAuto);
    auto lim = [&](const Length& l, void (*px)(YGNodeRef, float), void (*pct)(YGNodeRef, float)) {
        if (l.unit == Unit::Px) px(n, l.v);
        else if (l.unit == Unit::Percent) pct(n, l.v);
        else px(n, YGUndefined);
    };
    lim(s.minWidth, YGNodeStyleSetMinWidth, YGNodeStyleSetMinWidthPercent);
    lim(s.minHeight, YGNodeStyleSetMinHeight, YGNodeStyleSetMinHeightPercent);
    lim(s.maxWidth, YGNodeStyleSetMaxWidth, YGNodeStyleSetMaxWidthPercent);
    lim(s.maxHeight, YGNodeStyleSetMaxHeight, YGNodeStyleSetMaxHeightPercent);
    static const YGFlexDirection kDir[] = {YGFlexDirectionRow, YGFlexDirectionRowReverse, YGFlexDirectionColumn, YGFlexDirectionColumnReverse};
    YGNodeStyleSetFlexDirection(n, kDir[std::min<int>(s.flexDirection, 3)]);
    YGNodeStyleSetFlexWrap(n, s.flexWrap == 1 ? YGWrapWrap : s.flexWrap == 2 ? YGWrapWrapReverse : YGWrapNoWrap);
    YGNodeStyleSetFlexGrow(n, s.flexGrow);
    YGNodeStyleSetFlexShrink(n, s.flexShrink);
    if (s.flexBasis.unit == Unit::Px) YGNodeStyleSetFlexBasis(n, s.flexBasis.v);
    else if (s.flexBasis.unit == Unit::Percent) YGNodeStyleSetFlexBasisPercent(n, s.flexBasis.v);
    else YGNodeStyleSetFlexBasisAuto(n);
    auto align = [](Align a) {
        switch (a) {
            case Align::Auto: return YGAlignAuto;
            case Align::FlexStart: return YGAlignFlexStart;
            case Align::Center: return YGAlignCenter;
            case Align::FlexEnd: return YGAlignFlexEnd;
            case Align::Stretch: return YGAlignStretch;
            case Align::SpaceBetween: return YGAlignSpaceBetween;
            case Align::SpaceAround: return YGAlignSpaceAround;
            case Align::SpaceEvenly: return YGAlignSpaceEvenly;
            case Align::Baseline: return YGAlignBaseline;
        }
        return YGAlignAuto;
    };
    YGNodeStyleSetAlignItems(n, align(s.alignItems));
    YGNodeStyleSetAlignSelf(n, align(s.alignSelf));
    YGNodeStyleSetAlignContent(n, align(s.alignContent));
    YGJustify j = YGJustifyFlexStart;
    switch (s.justifyContent) {
        case Align::Center: j = YGJustifyCenter; break;
        case Align::FlexEnd: j = YGJustifyFlexEnd; break;
        case Align::SpaceBetween: j = YGJustifySpaceBetween; break;
        case Align::SpaceAround: j = YGJustifySpaceAround; break;
        case Align::SpaceEvenly: j = YGJustifySpaceEvenly; break;
        default: break;
    }
    YGNodeStyleSetJustifyContent(n, j);
    const YGEdge edges[4] = {YGEdgeLeft, YGEdgeTop, YGEdgeRight, YGEdgeBottom};
    for (int i = 0; i < 4; ++i) {
        const Length& m = s.margin[i];
        if (m.unit == Unit::Auto) YGNodeStyleSetMarginAuto(n, edges[i]);
        else if (m.unit == Unit::Percent) YGNodeStyleSetMarginPercent(n, edges[i], m.v);
        else YGNodeStyleSetMargin(n, edges[i], m.unit == Unit::Px ? m.v : 0.0f);
        const Length& p = s.padding[i];
        if (p.unit == Unit::Percent) YGNodeStyleSetPaddingPercent(n, edges[i], p.v);
        else YGNodeStyleSetPadding(n, edges[i], p.unit == Unit::Px ? p.v : 0.0f);
        YGNodeStyleSetBorder(n, edges[i], s.borderWidth[i]);
    }
    bool measure = HasMeasure() && children_.empty();
    if (measure != YGNodeHasMeasureFunc(n)) YGNodeSetMeasureFunc(n, measure ? MeasureThunk : nullptr);
    if (measure) YGNodeMarkDirty(n);
}

void VisualElement::ReadLayout(const Affine& parentWorld, float, bool) {
    Rect r{YGNodeLayoutGetLeft(yoga_), YGNodeLayoutGetTop(yoga_), YGNodeLayoutGetWidth(yoga_), YGNodeLayoutGetHeight(yoga_)};
    bool changed = r.x != layout_.x || r.y != layout_.y || r.w != layout_.w || r.h != layout_.h;
    layout_ = r;
    const ComputedStyle& s = style_;
    Affine local = Affine::Translate(r.x, r.y);
    float tx = s.translate[0].Resolve(r.w), ty = s.translate[1].Resolve(r.h);
    if (s.rotate != 0 || s.scale.x != 1 || s.scale.y != 1) {
        float ox = s.origin[0].Resolve(r.w), oy = s.origin[1].Resolve(r.h);
        local = local * Affine::Translate(ox + tx, oy + ty) * Affine::Rotate(s.rotate) * Affine::Scale(s.scale.x, s.scale.y) * Affine::Translate(-ox, -oy);
    } else if (tx != 0 || ty != 0) {
        local = local * Affine::Translate(tx, ty);
    }
    if (extraTranslate.x != 0 || extraTranslate.y != 0) local = local * Affine::Translate(extraTranslate.x, extraTranslate.y);
    world_ = parentWorld * local;
    if (changed && panel_) panel_->QueueGeometryChanged(this);
    for (auto& c : children_) c->ReadLayout(world_, 1, false);
}

// ------------------------------------------------------------------ painting
namespace {
void RoundedContour(const Rect& r, const float rx[4], const float ry[4], int seg, std::vector<Vec2>& out) {
    // Corners: top-left (180..270), top-right (270..360), bottom-right (0..90), bottom-left (90..180), y down.
    const float cx[4] = {r.x + rx[0], r.Right() - rx[1], r.Right() - rx[2], r.x + rx[3]};
    const float cy[4] = {r.y + ry[0], r.y + ry[1], r.Bottom() - ry[2], r.Bottom() - ry[3]};
    const float start[4] = {180, 270, 0, 90};
    for (int c = 0; c < 4; ++c)
        for (int i = 0; i <= seg; ++i) {
            float a = (start[c] + 90.0f * i / seg) * kDeg2Rad;
            out.push_back({cx[c] + std::cos(a) * rx[c], cy[c] + std::sin(a) * ry[c]});
        }
}

int SegmentsFor(float physicalRadius) { return std::clamp((int)std::ceil(physicalRadius / 2.5f), 2, 16); }
}  // namespace

void Painter::Emit(const Texture* tex, size_t firstVertex) {
    (void)firstVertex;
    if (dl_.commands.empty() || dl_.commands.back().texture != tex || dl_.commands.back().clip.x != clip.x || dl_.commands.back().clip.y != clip.y ||
        dl_.commands.back().clip.w != clip.w || dl_.commands.back().clip.h != clip.h) {
        DrawCommand c;
        c.texture = tex;
        c.clip = clip;
        c.firstIndex = (uint32_t)dl_.indices.size();
        dl_.commands.push_back(c);
    }
}

static void PushVertex(DrawList& dl, Vec2 p, float u, float v, Color c) { dl.vertices.push_back({p.x, p.y, u, v, c.r, c.g, c.b, c.a}); }

void Painter::FillPolygonAA(const std::vector<Vec2>& in, Color c) {
    // Physical-space convex polygon with a 1 px anti-aliased fringe (like ImGui).
    size_t n = in.size();
    if (n < 3 || c.a <= 0) return;
    std::vector<Vec2> pts = in;
    float area = 0;
    for (size_t i = 0; i < n; ++i) area += pts[i].x * pts[(i + 1) % n].y - pts[(i + 1) % n].x * pts[i].y;
    if (area < 0) std::reverse(pts.begin(), pts.end());
    Emit(nullptr, dl_.vertices.size());
    uint32_t base = (uint32_t)dl_.vertices.size();
    Color clear = c;
    clear.a = 0;
    for (size_t i = 0; i < n; ++i) {
        Vec2 p0 = pts[(i + n - 1) % n], p1 = pts[i], p2 = pts[(i + 1) % n];
        Vec2 d0{p1.x - p0.x, p1.y - p0.y}, d1{p2.x - p1.x, p2.y - p1.y};
        float l0 = std::sqrt(d0.x * d0.x + d0.y * d0.y), l1 = std::sqrt(d1.x * d1.x + d1.y * d1.y);
        if (l0 > 1e-6f) { d0.x /= l0; d0.y /= l0; }
        if (l1 > 1e-6f) { d1.x /= l1; d1.y /= l1; }
        // Outward normal (counter-clockwise in y-down screen space means normals (dy, -dx)).
        Vec2 n0{d0.y, -d0.x}, n1{d1.y, -d1.x};
        Vec2 nm{(n0.x + n1.x) * 0.5f, (n0.y + n1.y) * 0.5f};
        float d2 = nm.x * nm.x + nm.y * nm.y;
        if (d2 > 1e-6f) { float k = std::min(1.0f / d2, 100.0f); nm.x *= k; nm.y *= k; }
        PushVertex(dl_, {p1.x - nm.x * 0.5f, p1.y - nm.y * 0.5f}, 0, 0, c);
        PushVertex(dl_, {p1.x + nm.x * 0.5f, p1.y + nm.y * 0.5f}, 0, 0, clear);
    }
    for (uint32_t i = 2; i < n; ++i) { dl_.indices.push_back(base); dl_.indices.push_back(base + (i - 1) * 2); dl_.indices.push_back(base + i * 2); }
    for (uint32_t i = 0; i < n; ++i) {
        uint32_t j = (i + 1) % (uint32_t)n;
        uint32_t ii = base + i * 2, io = ii + 1, ji = base + j * 2, jo = ji + 1;
        dl_.indices.insert(dl_.indices.end(), {ii, io, jo, ii, jo, ji});
    }
    dl_.commands.back().indexCount = (uint32_t)dl_.indices.size() - dl_.commands.back().firstIndex;
}

void Painter::FillRect(const Rect& r, Color c, const float radii[4]) {
    c.a *= opacity;
    if (c.a <= 0 || r.w <= 0 || r.h <= 0) return;
    bool round = radii && (radii[0] > 0 || radii[1] > 0 || radii[2] > 0 || radii[3] > 0);
    if (!round) {
        Emit(nullptr, dl_.vertices.size());
        uint32_t base = (uint32_t)dl_.vertices.size();
        for (Vec2 p : {Vec2{r.x, r.y}, Vec2{r.Right(), r.y}, Vec2{r.Right(), r.Bottom()}, Vec2{r.x, r.Bottom()}}) PushVertex(dl_, transform.Apply(p), 0, 0, c);
        dl_.indices.insert(dl_.indices.end(), {base, base + 1, base + 2, base, base + 2, base + 3});
        dl_.commands.back().indexCount = (uint32_t)dl_.indices.size() - dl_.commands.back().firstIndex;
        return;
    }
    float lim = std::min(r.w, r.h) * 0.5f;
    float rr[4];
    for (int i = 0; i < 4; ++i) rr[i] = std::clamp(radii[i], 0.0f, lim);
    float physScale = std::sqrt(std::fabs(transform.a * transform.d - transform.b * transform.c));
    std::vector<Vec2> pts;
    RoundedContour(r, rr, rr, SegmentsFor(std::max({rr[0], rr[1], rr[2], rr[3]}) * physScale), pts);
    for (auto& p : pts) p = transform.Apply(p);
    FillPolygonAA(pts, c);
}

void Painter::Border(const Rect& r, const float w[4], const Color colIn[4], const float radii[4]) {
    if (w[0] <= 0 && w[1] <= 0 && w[2] <= 0 && w[3] <= 0) return;
    Color col[4];
    for (int i = 0; i < 4; ++i) { col[i] = colIn[i]; col[i].a *= opacity; }
    float lim = std::min(r.w, r.h) * 0.5f;
    float ro[4] = {0, 0, 0, 0};
    if (radii) for (int i = 0; i < 4; ++i) ro[i] = std::clamp(radii[i], 0.0f, lim);
    // Inner radii per corner: (x from the vertical side, y from the horizontal side).
    const int sideX[4] = {0, 2, 2, 0}, sideY[4] = {1, 1, 3, 3};   // left/right and top/bottom widths
    float irx[4], iry[4];
    for (int c = 0; c < 4; ++c) { irx[c] = std::max(0.0f, ro[c] - w[sideX[c]]); iry[c] = std::max(0.0f, ro[c] - w[sideY[c]]); }
    float physScale = std::sqrt(std::fabs(transform.a * transform.d - transform.b * transform.c));
    int seg = SegmentsFor(std::max({ro[0], ro[1], ro[2], ro[3], 1.0f}) * physScale);
    std::vector<Vec2> outer, inner;
    RoundedContour(r, ro, ro, seg, outer);
    Rect in{r.x + w[0], r.y + w[1], std::max(0.0f, r.w - w[0] - w[2]), std::max(0.0f, r.h - w[1] - w[3])};
    RoundedContour(in, irx, iry, seg, inner);
    // Side of each contour sample: first half of a corner belongs to the previous side.
    const int before[4] = {0, 1, 2, 3}, after[4] = {1, 2, 3, 0};   // TL: left->top, TR: top->right, BR: right->bottom, BL: bottom->left
    Emit(nullptr, dl_.vertices.size());
    uint32_t base = (uint32_t)dl_.vertices.size();
    size_t n = outer.size();
    std::vector<Color> vc(n);
    for (int c = 0; c < 4; ++c)
        for (int i = 0; i <= seg; ++i) vc[(size_t)c * (seg + 1) + i] = col[i * 2 < seg ? before[c] : after[c]];
    // Each sample emits (inner, outer) pairs; the quad from sample k to k+1 takes the colour of k+1's side for straight edges.
    for (size_t k = 0; k < n; ++k) {
        PushVertex(dl_, transform.Apply(inner[k]), 0, 0, vc[k]);
        PushVertex(dl_, transform.Apply(outer[k]), 0, 0, vc[k]);
    }
    for (uint32_t k = 0; k < n; ++k) {
        uint32_t j = (k + 1) % (uint32_t)n;
        uint32_t ki = base + k * 2, ko = ki + 1, ji = base + j * 2, jo = ji + 1;
        dl_.indices.insert(dl_.indices.end(), {ki, ko, jo, ki, jo, ji});
    }
    dl_.commands.back().indexCount = (uint32_t)dl_.indices.size() - dl_.commands.back().firstIndex;
}

void Painter::Image(const Rect& r, const Texture* tex, Rect uv, Color tint) {
    tint.a *= opacity;
    if (tint.a <= 0 || r.w <= 0 || r.h <= 0) return;
    Emit(tex, dl_.vertices.size());
    uint32_t base = (uint32_t)dl_.vertices.size();
    PushVertex(dl_, transform.Apply({r.x, r.y}), uv.x, uv.y, tint);
    PushVertex(dl_, transform.Apply({r.Right(), r.y}), uv.x + uv.w, uv.y, tint);
    PushVertex(dl_, transform.Apply({r.Right(), r.Bottom()}), uv.x + uv.w, uv.y + uv.h, tint);
    PushVertex(dl_, transform.Apply({r.x, r.Bottom()}), uv.x, uv.y + uv.h, tint);
    dl_.indices.insert(dl_.indices.end(), {base, base + 1, base + 2, base, base + 2, base + 3});
    dl_.commands.back().indexCount = (uint32_t)dl_.indices.size() - dl_.commands.back().firstIndex;
}

void Painter::Text(const TextLayout& t, Vec2 origin, Color c) {
    c.a *= opacity;
    if (!t.atlas || !t.atlas->texture || t.glyphs.empty() || c.a <= 0) return;
    // Keep text crisp: snap the origin to whole physical pixels when the transform has no rotation.
    Affine xf = transform;
    if (xf.b == 0 && xf.c == 0) {
        Vec2 o = xf.Apply(origin);
        float pr = std::max(pixelRatio, 0.01f);
        Vec2 snapped{std::round(o.x * pr) / pr, std::round(o.y * pr) / pr};
        xf.tx += snapped.x - o.x;
        xf.ty += snapped.y - o.y;
    }
    Emit(t.atlas->texture.get(), dl_.vertices.size());
    for (const auto& g : t.glyphs) {
        uint32_t base = (uint32_t)dl_.vertices.size();
        PushVertex(dl_, xf.Apply({origin.x + g.x0, origin.y + g.y0}), g.u0, g.v0, c);
        PushVertex(dl_, xf.Apply({origin.x + g.x1, origin.y + g.y0}), g.u1, g.v0, c);
        PushVertex(dl_, xf.Apply({origin.x + g.x1, origin.y + g.y1}), g.u1, g.v1, c);
        PushVertex(dl_, xf.Apply({origin.x + g.x0, origin.y + g.y1}), g.u0, g.v1, c);
        dl_.indices.insert(dl_.indices.end(), {base, base + 1, base + 2, base, base + 2, base + 3});
    }
    dl_.commands.back().indexCount = (uint32_t)dl_.indices.size() - dl_.commands.back().firstIndex;
}

void Painter::Triangles(const std::vector<Vec2>& pts, const std::vector<uint32_t>& idx, Color c) {
    c.a *= opacity;
    if (pts.empty() || c.a <= 0) return;
    Emit(nullptr, dl_.vertices.size());
    uint32_t base = (uint32_t)dl_.vertices.size();
    for (Vec2 p : pts) PushVertex(dl_, transform.Apply(p), 0, 0, c);
    for (uint32_t i : idx) dl_.indices.push_back(base + i);
    dl_.commands.back().indexCount = (uint32_t)dl_.indices.size() - dl_.commands.back().firstIndex;
}

void Painter::MoveTo(Vec2 p) {
    if (path_.size() > 1) subpaths_.push_back({path_, false});
    path_.assign(1, p);
}
void Painter::LineTo(Vec2 p) { if (path_.empty()) path_.push_back(p); else path_.push_back(p); }
void Painter::ArcTo(Vec2 c, float r, float a0, float a1) {
    int n = std::clamp((int)(std::fabs(a1 - a0) / 10.0f) + 2, 2, 64);
    for (int i = 0; i <= n; ++i) {
        float a = (a0 + (a1 - a0) * i / n) * kDeg2Rad;
        LineTo({c.x + std::cos(a) * r, c.y + std::sin(a) * r});
    }
}
void Painter::BezierTo(Vec2 c1, Vec2 c2, Vec2 p) {
    Vec2 p0 = path_.empty() ? c1 : path_.back();
    for (int i = 1; i <= 16; ++i) {
        float t = i / 16.0f, u = 1 - t;
        float a = u * u * u, b = 3 * u * u * t, c = 3 * u * t * t, d = t * t * t;
        LineTo({a * p0.x + b * c1.x + c * c2.x + d * p.x, a * p0.y + b * c1.y + c * c2.y + d * p.y});
    }
}
void Painter::ClosePath() {
    if (path_.size() > 1) subpaths_.push_back({path_, true});
    path_.clear();
}

void Painter::Fill(Color c) {
    if (path_.size() > 2) { subpaths_.push_back({path_, true}); path_.clear(); }
    c.a *= opacity;
    for (auto& [pts, closed] : subpaths_) {
        if (pts.size() < 3) continue;
        std::vector<Vec2> tp;
        for (Vec2 p : pts) tp.push_back(transform.Apply(p));
        // Convex polygons get anti-aliasing; others are ear-clipped.
        bool convex = true;
        int sign = 0;
        for (size_t i = 0; i < tp.size() && convex; ++i) {
            Vec2 a = tp[i], b = tp[(i + 1) % tp.size()], cc = tp[(i + 2) % tp.size()];
            float cr = (b.x - a.x) * (cc.y - b.y) - (b.y - a.y) * (cc.x - b.x);
            int s = cr > 1e-5f ? 1 : cr < -1e-5f ? -1 : 0;
            if (s && sign && s != sign) convex = false;
            if (s) sign = s;
        }
        if (convex) { FillPolygonAA(tp, c); continue; }
        std::vector<uint32_t> idx;
        std::vector<uint32_t> poly(tp.size());
        for (uint32_t i = 0; i < poly.size(); ++i) poly[i] = i;
        float area = 0;
        for (size_t i = 0; i < tp.size(); ++i) area += tp[i].x * tp[(i + 1) % tp.size()].y - tp[(i + 1) % tp.size()].x * tp[i].y;
        auto cross = [&](uint32_t a, uint32_t b, uint32_t d) {
            return (tp[b].x - tp[a].x) * (tp[d].y - tp[a].y) - (tp[b].y - tp[a].y) * (tp[d].x - tp[a].x);
        };
        int guard = 0;
        while (poly.size() > 3 && guard++ < 10000) {
            bool cut = false;
            for (size_t i = 0; i < poly.size(); ++i) {
                uint32_t a = poly[(i + poly.size() - 1) % poly.size()], b = poly[i], d = poly[(i + 1) % poly.size()];
                float cr = cross(a, b, d);
                if ((area > 0) != (cr > 0)) continue;
                bool inside = false;
                for (uint32_t q : poly) {
                    if (q == a || q == b || q == d) continue;
                    float c1 = cross(a, b, q), c2 = cross(b, d, q), c3 = cross(d, a, q);
                    if ((c1 > 0) == (area > 0) && (c2 > 0) == (area > 0) && (c3 > 0) == (area > 0)) { inside = true; break; }
                }
                if (inside) continue;
                idx.insert(idx.end(), {a, b, d});
                poly.erase(poly.begin() + (long)i);
                cut = true;
                break;
            }
            if (!cut) break;
        }
        if (poly.size() == 3) idx.insert(idx.end(), {poly[0], poly[1], poly[2]});
        Emit(nullptr, dl_.vertices.size());
        uint32_t base = (uint32_t)dl_.vertices.size();
        for (Vec2 p : tp) PushVertex(dl_, p, 0, 0, c);
        for (uint32_t i : idx) dl_.indices.push_back(base + i);
        dl_.commands.back().indexCount = (uint32_t)dl_.indices.size() - dl_.commands.back().firstIndex;
    }
    subpaths_.clear();
}

void Painter::Stroke(Color c, float width) {
    if (path_.size() > 1) { subpaths_.push_back({path_, false}); path_.clear(); }
    c.a *= opacity;
    float physScale = std::sqrt(std::fabs(transform.a * transform.d - transform.b * transform.c));
    float hw = std::max(width * physScale, 1.0f) * 0.5f;
    for (auto& [pts, closed] : subpaths_) {
        std::vector<Vec2> tp;
        for (Vec2 p : pts) tp.push_back(transform.Apply(p));
        size_t n = tp.size();
        if (n < 2) continue;
        Emit(nullptr, dl_.vertices.size());
        uint32_t base = (uint32_t)dl_.vertices.size();
        for (size_t i = 0; i < n; ++i) {
            Vec2 prev = i > 0 ? tp[i - 1] : (closed ? tp[n - 1] : tp[i]);
            Vec2 next = i + 1 < n ? tp[i + 1] : (closed ? tp[0] : tp[i]);
            Vec2 d{next.x - prev.x, next.y - prev.y};
            float l = std::sqrt(d.x * d.x + d.y * d.y);
            if (l < 1e-6f) d = {1, 0}; else { d.x /= l; d.y /= l; }
            Vec2 nrm{-d.y * hw, d.x * hw};
            PushVertex(dl_, {tp[i].x + nrm.x, tp[i].y + nrm.y}, 0, 0, c);
            PushVertex(dl_, {tp[i].x - nrm.x, tp[i].y - nrm.y}, 0, 0, c);
        }
        size_t segs = closed ? n : n - 1;
        for (uint32_t i = 0; i < segs; ++i) {
            uint32_t j = (i + 1) % (uint32_t)n;
            uint32_t a = base + i * 2, b = a + 1, cc = base + j * 2, d = cc + 1;
            dl_.indices.insert(dl_.indices.end(), {a, b, d, a, d, cc});
        }
        dl_.commands.back().indexCount = (uint32_t)dl_.indices.size() - dl_.commands.back().firstIndex;
    }
    subpaths_.clear();
}

void VisualElement::Paint(Painter& p) {
    const ComputedStyle& s = style_;
    if (s.displayNone || layout_.w < 0) return;
    Affine savedXf = p.transform;
    float savedOp = p.opacity;
    Rect savedClip = p.clip;
    float scale = panel_ ? panel_->scale : 1.0f;
    p.transform = Affine::Scale(scale, scale) * world_;
    p.opacity *= s.opacity;
    if (!s.hidden && p.opacity > 0.001f) {
        Rect r{0, 0, layout_.w, layout_.h};
        float radii[4];
        for (int i = 0; i < 4; ++i) radii[i] = s.radius[i].Resolve(std::min(r.w, r.h));
        p.FillRect(r, s.background, radii);
        if (!s.backgroundImage.empty() && panel_ && panel_->loadTexture) {
            if (const Texture* tex = panel_->loadTexture(s.backgroundImage)) {
                float tw = (float)std::max(tex->width, 1), th = (float)std::max(tex->height, 1);
                if (s.slice[0] > 0 || s.slice[1] > 0 || s.slice[2] > 0 || s.slice[3] > 0) {
                    // 9-slice: corners keep their pixel size, edges and centre stretch.
                    float xs[4] = {0, s.slice[0], r.w - s.slice[2], r.w}, ys[4] = {0, s.slice[1], r.h - s.slice[3], r.h};
                    float us[4] = {0, s.slice[0] / tw, 1 - s.slice[2] / tw, 1}, vs[4] = {0, s.slice[1] / th, 1 - s.slice[3] / th, 1};
                    for (int yi = 0; yi < 3; ++yi)
                        for (int xi = 0; xi < 3; ++xi)
                            p.Image({xs[xi], ys[yi], xs[xi + 1] - xs[xi], ys[yi + 1] - ys[yi]}, tex,
                                    {us[xi], vs[yi], us[xi + 1] - us[xi], vs[yi + 1] - vs[yi]}, s.imageTint);
                } else {
                    Rect dst = r, uv{0, 0, 1, 1};
                    float ar = tw / th, rr = r.w / std::max(r.h, 1e-3f);
                    if (s.scaleMode == 2) {   // scale-to-fit
                        if (ar > rr) { float h = r.w / ar; dst = {0, (r.h - h) * 0.5f, r.w, h}; }
                        else { float w = r.h * ar; dst = {(r.w - w) * 0.5f, 0, w, r.h}; }
                    } else if (s.scaleMode == 1) {   // scale-and-crop
                        if (ar > rr) { float u = rr / ar; uv = {(1 - u) * 0.5f, 0, u, 1}; }
                        else { float v = ar / rr; uv = {0, (1 - v) * 0.5f, 1, v}; }
                    }
                    p.Image(dst, tex, uv, s.imageTint);
                }
            }
        }
        p.Border(r, s.borderWidth, s.borderColor, radii);
        PaintContent(p);
        if (generateVisualContent) {
            generateVisualContent(p, r);
            if (liveContent && panel_) panel_->liveContent_ = true;
        }
    }
    if (s.overflowHidden) {
        Rect wb = WorldBound();
        p.clip = p.clip.Intersect({wb.x * scale, wb.y * scale, wb.w * scale, wb.h * scale});
    }
    if (!s.hidden || true)
        for (auto& c : children_) c->Paint(p);
    p.transform = savedXf;
    p.opacity = savedOp;
    p.clip = savedClip;
}

// ------------------------------------------------------------------ text
TextLayout LayoutText(const std::string& text, const std::string& font, float fontSize, float scale, float maxWidth, bool wrap,
                      TextAnchor align, float boxWidth, float letterSpacing) {
    TextLayout out;
    out.scale = scale;
    int px = std::max(1, (int)std::lround(fontSize * scale));
    out.atlas = FontLibrary::Get().Atlas(font, px);
    out.caretX.assign(text.size() + 1, 0.0f);
    if (!out.atlas) {
        out.lineHeight = fontSize * 1.2f;
        out.height = out.lineHeight;
        out.lines.push_back({0, text.size(), 0, 0, 0});
        return out;
    }
    const FontAtlas& a = *out.atlas;
    float k = 1.0f / (a.pixelSize / std::max(fontSize, 0.01f));   // logical units per atlas pixel
    out.lineHeight = std::ceil(a.lineHeight * k);
    out.ascent = a.ascent * k;
    // Break into lines: explicit newlines, and word wrap at spaces when a width limit applies.
    struct Piece { size_t b, e; };
    std::vector<Piece> lines;
    auto advanceOf = [&](uint32_t cp, uint32_t prev) {
        const GlyphInfo* g = a.Glyph(cp);
        float adv = g ? g->advance * k : 0.0f;
        if (prev) adv += a.Kerning(prev, cp) * k;
        return adv + letterSpacing;
    };
    size_t lineStart = 0, i = 0, lastSpace = std::string::npos;
    float x = 0, xAtSpace = 0;
    uint32_t prev = 0;
    while (i < text.size()) {
        size_t at = i;
        uint32_t cp = NextCodepoint(text, i);
        if (cp == '\n') {
            lines.push_back({lineStart, at});
            lineStart = i;
            x = 0;
            prev = 0;
            lastSpace = std::string::npos;
            continue;
        }
        float adv = advanceOf(cp, prev);
        if (wrap && maxWidth > 0 && x + adv > maxWidth + 0.01f && at > lineStart) {
            if (cp == ' ') {   // wrap at this space
                lines.push_back({lineStart, at});
                lineStart = i;
                x = 0;
                prev = 0;
                lastSpace = std::string::npos;
                continue;
            }
            if (lastSpace != std::string::npos && lastSpace > lineStart) {
                lines.push_back({lineStart, lastSpace});
                lineStart = lastSpace + 1;
                x -= xAtSpace;
                lastSpace = std::string::npos;
            } else {
                lines.push_back({lineStart, at});
                lineStart = at;
                x = 0;
            }
            prev = 0;
            adv = advanceOf(cp, 0);
        }
        if (cp == ' ') { lastSpace = at; xAtSpace = x + adv; }
        x += adv;
        prev = cp;
    }
    lines.push_back({lineStart, text.size()});
    // Place glyphs.
    float y = 0;
    for (auto& ln : lines) {
        float lx = 0;
        uint32_t pv = 0;
        size_t j = ln.b;
        size_t glyphStart = out.glyphs.size();
        while (j < ln.e) {
            size_t at = j;
            uint32_t cp = NextCodepoint(text, j);
            if (pv) lx += a.Kerning(pv, cp) * k;
            out.caretX[at] = lx;
            if (const GlyphInfo* g = a.Glyph(cp); g && cp != ' ') {
                float base = y + out.ascent;
                out.glyphs.push_back({lx + g->x0 * k, base + g->y0 * k, lx + g->x1 * k, base + g->y1 * k, g->u0, g->v0, g->u1, g->v1, (uint32_t)at});
            }
            const GlyphInfo* g = a.Glyph(cp);
            lx += (g ? g->advance * k : 0) + letterSpacing;
            pv = cp;
        }
        out.caretX[ln.e] = lx;
        float ox = 0;
        float bw = boxWidth > 0 ? boxWidth : 0;
        int col = (int)align % 3;
        if (bw > 0 && col == 1) ox = std::floor((bw - lx) * 0.5f);
        if (bw > 0 && col == 2) ox = bw - lx;
        if (ox != 0) {
            for (size_t gi = glyphStart; gi < out.glyphs.size(); ++gi) { out.glyphs[gi].x0 += ox; out.glyphs[gi].x1 += ox; }
            for (size_t c = ln.b; c <= ln.e; ++c) out.caretX[c] += ox;
        }
        out.lines.push_back({ln.b, ln.e, ox, y, lx});
        out.width = std::max(out.width, lx);
        y += out.lineHeight;
    }
    out.height = y;
    return out;
}

Vec2 MeasureText(const std::string& text, const std::string& font, float fontSize, float scale, float maxWidth, bool wrap) {
    TextLayout t = LayoutText(text, font, fontSize, scale, maxWidth, wrap, TextAnchor::UpperLeft, 0);
    return {std::ceil(t.width), t.height};
}

TextElement::TextElement() { AddClass("unity-text-element"); }

void TextElement::SetText(const std::string& t) {
    if (t == text_) return;
    text_ = t;
    MarkDirtyLayout();
    MarkDirtyRepaint();
}

bool TextElement::SetAttribute(const std::string& attr, const std::string& value) {
    if (attr == "text") { SetText(value); return true; }
    return VisualElement::SetAttribute(attr, value);
}

Vec2 TextElement::Measure(float width, int widthMode, float, int) {
    const ComputedStyle& s = Style();
    float scale = GetPanel() ? GetPanel()->TextScale() : 1.0f;
    bool wrap = !s.noWrap && widthMode != 0;
    Vec2 m = MeasureText(text_.empty() ? std::string(" ") : text_, s.font, s.fontSize, scale, widthMode != 0 ? width : 0.0f, wrap);
    if (text_.empty()) m.x = 0;
    if (widthMode == 1) m.x = width;
    else if (widthMode == 2) m.x = std::min(m.x, width);
    return m;
}

void TextElement::PaintContent(Painter& p) {
    if (text_.empty()) return;
    const ComputedStyle& s = Style();
    Rect cr = ContentRect();
    float scale = GetPanel() ? GetPanel()->TextScale() : 1.0f;
    PaintLayout& c = paint_;
    bool ellipsis = s.ellipsis && s.noWrap;
    if (c.text != text_ || c.font != s.font || c.fontSize != s.fontSize || c.scale != scale || c.width != cr.w ||
        c.letterSpacing != s.letterSpacing || c.align != (int)s.textAlign || c.wrap != !s.noWrap || c.ellipsis != ellipsis ||
        (c.layout.atlas && c.layout.atlas->glyphs.size() != c.glyphs)) {
        TextLayout t = LayoutText(text_, s.font, s.fontSize, scale, cr.w, !s.noWrap, s.textAlign, cr.w, s.letterSpacing);
        if (ellipsis && t.width > cr.w + 0.5f && cr.w > 0) {
            // Longest prefix for which "text…" fits (binary search over code point boundaries).
            std::vector<size_t> cuts;   // byte offsets of code point starts, after the first code point
            for (size_t i = 1; i < text_.size(); ++i)
                if (((unsigned char)text_[i] & 0xC0) != 0x80) cuts.push_back(i);
            auto fit = [&](size_t len) {
                return LayoutText(text_.substr(0, len) + "\xE2\x80\xA6", s.font, s.fontSize, scale, cr.w, false, s.textAlign, cr.w, s.letterSpacing);
            };
            size_t lo = 0, hi = cuts.size();   // candidates: cuts[0..hi), then the empty prefix
            TextLayout best = fit(0);
            while (lo < hi) {
                size_t mid = (lo + hi) / 2;
                TextLayout m = fit(cuts[mid]);
                if (m.width <= cr.w + 0.5f) { best = std::move(m); lo = mid + 1; }
                else hi = mid;
            }
            t = std::move(best);
        }
        c.text = text_;
        c.font = s.font;
        c.fontSize = s.fontSize;
        c.scale = scale;
        c.width = cr.w;
        c.letterSpacing = s.letterSpacing;
        c.align = (int)s.textAlign;
        c.wrap = !s.noWrap;
        c.ellipsis = ellipsis;
        c.layout = std::move(t);
        c.glyphs = c.layout.atlas ? c.layout.atlas->glyphs.size() : 0;
    }
    const TextLayout& t = c.layout;
    int row = (int)s.textAlign / 3;
    float y = cr.y;
    if (row == 1) y += std::floor((cr.h - t.height) * 0.5f);
    if (row == 2) y += cr.h - t.height;
    p.Text(t, {cr.x, y}, s.color);
    if (s.fontStyle & 1) p.Text(t, {cr.x + 0.6f / scale, y}, s.color);   // faux bold: no bold face in the atlas
}

// ------------------------------------------------------------------ panel
namespace {
std::vector<Panel*>& PanelList() {
    static auto* l = new std::vector<Panel*>();
    return *l;
}
}  // namespace

const std::vector<Panel*>& Panel::All() { return PanelList(); }

Panel::Panel(bool editorPanel) : editor_(editorPanel) {
    PanelList().push_back(this);
    yogaConfig_ = SharedConfig();
    root_ = std::make_unique<VisualElement>();
    root_->name = "root";
    root_->AddClass(editorPanel ? "unity-editor-panel" : "unity-runtime-panel");
    root_->AddClass("unity-panel");
    root_->SetPseudo(kRoot, true);
    overlay_ = std::make_unique<VisualElement>();
    overlay_->name = "overlay";
    overlay_->pickingMode = PickingMode::Ignore;
    overlay_->SetPseudo(kRoot, true);
    overlay_->AddClass("unity-panel");
    overlay_->AddClass("unity-panel-overlay");
    overlay_->AddClass(editorPanel ? "unity-editor-panel" : "unity-runtime-panel");
    root_->SetPanel(this);
    overlay_->SetPanel(this);
    SetSize(size_.x, size_.y);
}

Panel::~Panel() {
    PanelList().erase(std::remove(PanelList().begin(), PanelList().end(), this), PanelList().end());
    hovered_ = focused_ = capture_ = pressed_ = nullptr;
    bindings_.clear();
    scheduled_.clear();
    // Elements must not call back into a half-destroyed panel.
    if (root_) root_->Visit([](VisualElement* e) { e->panel_ = nullptr; });
    if (overlay_) overlay_->Visit([](VisualElement* e) { e->panel_ = nullptr; });
}

void Panel::SetSize(float w, float h) {
    size_ = {w, h};
    char b[96];
    std::snprintf(b, sizeof(b), "width: %gpx; height: %gpx", w, h);
    root_->SetInlineStyle(b);
    std::snprintf(b, sizeof(b), "position: absolute; left: 0; top: 0; width: %gpx; height: %gpx", w, h);
    overlay_->SetInlineStyle(b);
    RequestLayout();
}

void Panel::AddThemeSheet(std::shared_ptr<StyleSheet> s) {
    if (!s) return;
    theme_.push_back(std::move(s));
    MarkAllDirty();
}

void Panel::MarkAllDirty() {
    root_->MarkDirtyStyle();
    overlay_->MarkDirtyStyle();
    RequestStyle();
}

int Panel::AddScheduled(VisualElement* owner, std::function<void()> fn, int delayMs, int intervalMs) {
    int id = nextScheduled_++;
    scheduled_.push_back({id, owner, std::move(fn), time_ + delayMs / 1000.0, intervalMs / 1000.0f});
    return id;
}

void Panel::RemoveScheduled(int id) {
    scheduled_.erase(std::remove_if(scheduled_.begin(), scheduled_.end(), [&](auto& s) { return s.id == id; }), scheduled_.end());
}

void Panel::ElementDetached(VisualElement* e) {
    auto inside = [&](VisualElement* x) { return x && (x == e || e->IsAncestorOf(x)); };
    if (inside(hovered_)) hovered_ = nullptr;
    if (inside(focused_)) focused_ = nullptr;
    if (inside(capture_)) capture_ = nullptr;
    if (inside(pressed_)) pressed_ = nullptr;
    scheduled_.erase(std::remove_if(scheduled_.begin(), scheduled_.end(), [&](auto& s) { return inside(s.owner); }), scheduled_.end());
    bindings_.erase(std::remove_if(bindings_.begin(), bindings_.end(), [&](auto& b) { return inside(b.root); }), bindings_.end());
    for (auto& b : bindings_)
        for (auto it = b.last.begin(); it != b.last.end();) it = inside(it->first) ? b.last.erase(it) : std::next(it);
    geometryChanged_.erase(std::remove_if(geometryChanged_.begin(), geometryChanged_.end(), inside), geometryChanged_.end());
    RequestLayout();
}

void Panel::QueueGeometryChanged(VisualElement* e) { geometryChanged_.push_back(e); }

namespace {
bool InheritedDiffer(const ComputedStyle& a, const ComputedStyle& b) {
    return !(a.color.r == b.color.r && a.color.g == b.color.g && a.color.b == b.color.b && a.color.a == b.color.a) || a.fontSize != b.fontSize ||
           a.font != b.font || a.fontStyle != b.fontStyle || a.textAlign != b.textAlign || a.noWrap != b.noWrap ||
           a.letterSpacing != b.letterSpacing || a.hidden != b.hidden || a.variables != b.variables;
}

bool SameValues(const float a[4], const float b[4]) { return a[0] == b[0] && a[1] == b[1] && a[2] == b[2] && a[3] == b[3]; }

bool TransitionMatches(const std::string& name, Prop p) {
    if (name == "all" || name == PropName(p)) return true;
    std::string pn = PropName(p);
    if (name == "margin" || name == "padding") return pn.rfind(name + "-", 0) == 0;
    if (name == "border-color") return pn.rfind("border-", 0) == 0 && pn.ends_with("-color");
    if (name == "border-width") return pn.rfind("border-", 0) == 0 && pn.ends_with("-width");
    if (name == "border-radius") return pn.rfind("border-", 0) == 0 && pn.ends_with("-radius");
    return false;
}
}  // namespace

void Panel::Restyle() {
    ++stylePasses_;
    std::vector<std::shared_ptr<StyleSheet>> sheets = theme_;
    std::function<void(VisualElement*, const ComputedStyle*, bool)> rec = [&](VisualElement* e, const ComputedStyle* parent, bool force) {
        size_t n = sheets.size();
        for (auto& s : e->sheets_) sheets.push_back(s);
        bool forceChildren = false;
        if (force || e->styleDirty_) {
            ComputedStyle old = e->style_;
            ComputedStyle target;
            ComputeStyle(*e, parent, sheets, target);
            if (e->hasStyle_) {
                // Transitions: animate the properties listed in the new style that changed.
                for (int pi = 0; pi < (int)Prop::Count; ++pi) {
                    Prop p = (Prop)pi;
                    float from[4] = {0, 0, 0, 0}, to[4] = {0, 0, 0, 0};
                    if (!GetAnimatable(target, p, to)) continue;
                    auto running = std::find_if(e->transitions_.begin(), e->transitions_.end(), [&](auto& t) { return t.prop == p; });
                    if (running != e->transitions_.end() && SameValues(running->to, to)) {
                        // Keep animating towards the same target.
                        float cur[4];
                        if (GetAnimatable(old, p, cur)) SetAnimatable(target, p, cur);
                        continue;
                    }
                    if (!GetAnimatable(old, p, from) || SameValues(from, to)) {
                        if (running != e->transitions_.end()) e->transitions_.erase(running);
                        continue;
                    }
                    int ti = -1;
                    for (size_t k = 0; k < target.transitionProperty.size(); ++k)
                        if (TransitionMatches(target.transitionProperty[k], p)) ti = (int)k;
                    if (ti < 0) { if (running != e->transitions_.end()) e->transitions_.erase(running); continue; }
                    auto pick = [&](const std::vector<float>& v) { return v.empty() ? 0.0f : v[(size_t)ti % v.size()]; };
                    float dur = pick(target.transitionDuration);
                    if (dur <= 0) { if (running != e->transitions_.end()) e->transitions_.erase(running); continue; }
                    VisualElement::Transition t;
                    t.prop = p;
                    std::copy(from, from + 4, t.from);
                    std::copy(to, to + 4, t.to);
                    t.start = time_;
                    t.duration = dur;
                    t.delay = pick(target.transitionDelay);
                    t.ease = target.transitionEase.empty() ? Ease::Ease : target.transitionEase[(size_t)ti % target.transitionEase.size()];
                    if (running != e->transitions_.end()) *running = t;
                    else e->transitions_.push_back(t);
                    SetAnimatable(target, p, from);
                }
            }
            forceChildren = !e->hasStyle_ || InheritedDiffer(old, target);
            e->style_ = std::move(target);
            e->hasStyle_ = true;
            e->styleDirty_ = false;
            e->ApplyYogaStyle();
            e->OnStyleResolved();
            layoutDirty_ = true;
        }
        for (auto& c : e->children_) rec(c.get(), &e->style_, forceChildren);
        sheets.resize(n);
    };
    rec(root_.get(), nullptr, false);
    rec(overlay_.get(), nullptr, false);
    styleDirty_ = false;
}

void Panel::DoLayout() {
    ++layoutPasses_;
    YGNodeCalculateLayout(root_->yoga_, size_.x, size_.y, YGDirectionLTR);
    YGNodeCalculateLayout(overlay_->yoga_, size_.x, size_.y, YGDirectionLTR);
    root_->ReadLayout({}, 1, false);
    overlay_->ReadLayout({}, 1, false);
    layoutDirty_ = false;
    auto changed = std::move(geometryChanged_);
    geometryChanged_.clear();
    for (VisualElement* e : changed) {
        Event ev;
        ev.type = EventType::GeometryChanged;
        e->SendEvent(ev);
    }
}

void Panel::Update(float dt) {
    time_ += dt;
    // Scheduled callbacks (may add or remove items).
    std::vector<int> due;
    for (auto& s : scheduled_) if (s.due <= time_) due.push_back(s.id);
    for (int id : due) {
        auto it = std::find_if(scheduled_.begin(), scheduled_.end(), [&](auto& s) { return s.id == id; });
        if (it == scheduled_.end()) continue;
        auto fn = it->fn;
        if (it->interval > 0) it->due = time_ + it->interval;
        else scheduled_.erase(it);
        fn();
        repaint_ = true;
    }
    PollBindings();
    for (int pass = 0; pass < 3 && styleDirty_; ++pass) Restyle();
    // Transitions.
    auto tick = [&](VisualElement* e) {
        if (e->transitions_.empty()) return;
        bool layout = false;
        for (auto it = e->transitions_.begin(); it != e->transitions_.end();) {
            float t = dt > 0 || it->duration > 0 ? (float)((time_ - it->start - it->delay) / it->duration) : 1.0f;
            float k = EaseValue(it->ease, std::max(0.0f, t));
            float v[4];
            for (int i = 0; i < 4; ++i) v[i] = it->from[i] + (it->to[i] - it->from[i]) * k;
            SetAnimatable(e->style_, it->prop, v);
            layout |= AffectsLayout(it->prop);
            if (t >= 1.0f) it = e->transitions_.erase(it);
            else ++it;
        }
        if (layout) { e->ApplyYogaStyle(); layoutDirty_ = true; }
        repaint_ = true;
    };
    root_->Visit(tick);
    overlay_->Visit(tick);
    for (int pass = 0; pass < 3 && (layoutDirty_ || styleDirty_); ++pass) {
        if (styleDirty_) Restyle();
        if (layoutDirty_) DoLayout();
    }
}

void Panel::Paint(DrawList& out) {
    out.Clear();
    liveContent_ = false;
    Painter p(out);
    p.pixelRatio = renderScale;
    root_->Paint(p);
    overlay_->Paint(p);
    repaint_ = false;
}

void Panel::PaintRoot(DrawList& out) {
    out.Clear();
    liveContent_ = false;
    Painter p(out);
    p.pixelRatio = renderScale;
    root_->Paint(p);
    repaint_ = false;
}

void Panel::PaintOverlay(DrawList& out) {
    out.Clear();
    Painter p(out);
    p.pixelRatio = renderScale;
    overlay_->Paint(p);
}

VisualElement* Panel::PickIn(VisualElement* e, Vec2 p) {
    const ComputedStyle& s = e->style_;
    if (s.displayNone) return nullptr;
    Vec2 l = e->WorldToLocal(p);
    bool inside = l.x >= 0 && l.y >= 0 && l.x < e->layout_.w && l.y < e->layout_.h;
    if (s.overflowHidden && !inside) return nullptr;
    for (int i = (int)e->children_.size() - 1; i >= 0; --i)
        if (VisualElement* hit = PickIn(e->children_[(size_t)i].get(), p)) return hit;
    if (inside && !s.hidden && e->pickingMode == PickingMode::Position) return e;
    return nullptr;
}

VisualElement* Panel::Pick(Vec2 p) {
    if (VisualElement* o = PickIn(overlay_.get(), p)) return o;
    return PickIn(root_.get(), p);
}

namespace {
bool Bubbles(EventType t) {
    switch (t) {
        case EventType::PointerEnter: case EventType::PointerLeave: case EventType::AttachToPanel: case EventType::DetachFromPanel:
        case EventType::GeometryChanged: return false;
        default: return true;
    }
}
bool IsInput(EventType t) {
    switch (t) {
        case EventType::PointerDown: case EventType::PointerUp: case EventType::Click: case EventType::Wheel: case EventType::KeyDown:
        case EventType::KeyUp: case EventType::TextInput: case EventType::ContextClick: case EventType::Submit:
        case EventType::DragUpdated: case EventType::DragPerform: return true;
        default: return false;
    }
}
}  // namespace

void Panel::Dispatch(Event& e) {
    VisualElement* target = e.target;
    if (!target) return;
    std::vector<VisualElement*> path;
    for (VisualElement* a = target; a; a = a->parent_) path.push_back(a);
    std::reverse(path.begin(), path.end());   // root .. target
    bool input = IsInput(e.type);
    auto invoke = [&](VisualElement* el, bool trickle) {
        if (input && !el->EnabledInHierarchy()) return;
        e.currentTarget = el;
        e.localPosition = el->WorldToLocal(e.position);
        auto cbs = el->callbacks_;   // callbacks may unregister themselves
        for (auto& cb : cbs) {
            if (cb.type != e.type || cb.trickle != trickle) continue;
            cb.fn(e);
            if (e.stopped) break;
        }
    };
    // Trickle down (ancestors), then the target, then bubble up.
    for (size_t i = 0; i + 1 < path.size() && !e.stopped; ++i) { e.phase = 1; invoke(path[i], true); }
    if (!e.stopped) {
        e.phase = 2;
        invoke(target, true);
        if (!e.stopped) invoke(target, false);
    }
    if (!e.defaultPrevented && !(input && !target->EnabledInHierarchy())) {
        e.currentTarget = target;
        e.localPosition = target->WorldToLocal(e.position);
        target->HandleEvent(e);
    }
    if (Bubbles(e.type))
        for (int i = (int)path.size() - 2; i >= 0 && !e.stopped; --i) {
            e.phase = 3;
            invoke(path[(size_t)i], false);
            if (!e.stopped && !e.defaultPrevented && !(input && !path[(size_t)i]->EnabledInHierarchy())) {
                e.currentTarget = path[(size_t)i];
                e.localPosition = path[(size_t)i]->WorldToLocal(e.position);
                path[(size_t)i]->HandleEvent(e);
            }
        }
    repaint_ = true;
}

void Panel::UpdateHover(Vec2 p, uint32_t mods) {
    VisualElement* hit = capture_ ? capture_ : Pick(p);
    if (hit == hovered_) return;
    std::vector<VisualElement*> oldChain, newChain;
    for (VisualElement* a = hovered_; a; a = a->parent_) oldChain.push_back(a);
    for (VisualElement* a = hit; a; a = a->parent_) newChain.push_back(a);
    for (VisualElement* a : oldChain)
        if (std::find(newChain.begin(), newChain.end(), a) == newChain.end()) {
            a->SetPseudo(kHover, false);
            Event ev;
            ev.type = EventType::PointerLeave;
            ev.position = p;
            ev.modifiers = mods;
            ev.target = a;
            Dispatch(ev);
        }
    for (auto it = newChain.rbegin(); it != newChain.rend(); ++it)
        if (std::find(oldChain.begin(), oldChain.end(), *it) == oldChain.end()) {
            (*it)->SetPseudo(kHover, true);
            Event ev;
            ev.type = EventType::PointerEnter;
            ev.position = p;
            ev.modifiers = mods;
            ev.target = *it;
            Dispatch(ev);
        }
    hovered_ = hit;
    hoverSince_ = time_;
}

bool Panel::PointerMove(Vec2 p, uint32_t mods) {
    Vec2 delta{p.x - pointer_.x, p.y - pointer_.y};
    pointer_ = p;
    UpdateHover(p, mods);
    VisualElement* target = capture_ ? capture_ : hovered_;
    if (!target) return false;
    Event e;
    e.type = EventType::PointerMove;
    e.position = p;
    e.delta = delta;
    e.modifiers = mods;
    e.button = -1;
    e.target = target;
    Dispatch(e);
    return true;
}

bool Panel::PointerDown(Vec2 p, int button, int clickCount, uint32_t mods) {
    pointer_ = p;
    UpdateHover(p, mods);
    VisualElement* target = capture_ ? capture_ : hovered_;
    if (!target) { SetFocus(nullptr); return false; }
    // Focus the first focusable element from the target upwards.
    VisualElement* f = nullptr;
    for (VisualElement* a = target; a; a = a->parent_)
        if (a->focusable && a->EnabledInHierarchy()) { f = a; break; }
    if (f != focused_) SetFocus(f);
    pressed_ = target;
    Event e;
    e.type = EventType::PointerDown;
    e.position = p;
    e.button = button;
    e.clickCount = clickCount;
    e.modifiers = mods;
    e.target = target;
    Dispatch(e);
    if (button == 1) {
        Event c;
        c.type = EventType::ContextClick;
        c.position = p;
        c.button = 1;
        c.modifiers = mods;
        c.target = target;
        Dispatch(c);
    }
    return true;
}

bool Panel::PointerUp(Vec2 p, int button, uint32_t mods) {
    pointer_ = p;
    VisualElement* target = capture_ ? capture_ : Pick(p);
    VisualElement* pressed = pressed_;
    pressed_ = nullptr;
    if (target) {
        Event e;
        e.type = EventType::PointerUp;
        e.position = p;
        e.button = button;
        e.modifiers = mods;
        e.target = target;
        Dispatch(e);
    }
    // Click: released over the pressed element (or inside it).
    VisualElement* under = Pick(p);
    if (pressed && under && button == 0 && (under == pressed || pressed->IsAncestorOf(under))) {
        Event c;
        c.type = EventType::Click;
        c.position = p;
        c.button = button;
        c.modifiers = mods;
        c.target = pressed;
        Dispatch(c);
    }
    UpdateHover(p, mods);
    return target != nullptr;
}

bool Panel::Wheel(Vec2 p, Vec2 delta, uint32_t mods) {
    VisualElement* target = Pick(p);
    if (!target) return false;
    Event e;
    e.type = EventType::Wheel;
    e.position = p;
    e.delta = delta;
    e.modifiers = mods;
    e.target = target;
    Dispatch(e);
    return true;
}

bool Panel::KeyDown(Key key, uint32_t mods) {
    VisualElement* target = focused_ ? focused_ : root_.get();
    Event e;
    e.type = EventType::KeyDown;
    e.key = key;
    e.modifiers = mods;
    e.target = target;
    e.position = pointer_;
    Dispatch(e);
    if (!e.defaultPrevented && !e.stopped && key == Key::Tab) { FocusNext((mods & kShift) != 0); return true; }
    return focused_ != nullptr || e.stopped || e.defaultPrevented;
}

bool Panel::KeyUp(Key key, uint32_t mods) {
    if (!focused_) return false;
    Event e;
    e.type = EventType::KeyUp;
    e.key = key;
    e.modifiers = mods;
    e.target = focused_;
    Dispatch(e);
    return true;
}

bool Panel::TextInput(uint32_t cp) {
    if (!focused_) return false;
    Event e;
    e.type = EventType::TextInput;
    e.character = cp;
    e.target = focused_;
    Dispatch(e);
    return true;
}

void Panel::PointerLeftPanel() {
    if (capture_) return;
    std::vector<VisualElement*> chain;
    for (VisualElement* a = hovered_; a; a = a->parent_) chain.push_back(a);
    for (VisualElement* a : chain) {
        a->SetPseudo(kHover, false);
        Event ev;
        ev.type = EventType::PointerLeave;
        ev.target = a;
        Dispatch(ev);
    }
    hovered_ = nullptr;
}

void Panel::SetFocus(VisualElement* e) {
    if (e == focused_) return;
    VisualElement* old = focused_;
    focused_ = e;
    if (old) {
        old->SetPseudo(kFocus, false);
        Event ev;
        ev.type = EventType::FocusOut;
        ev.target = old;
        ev.relatedTarget = e;
        Dispatch(ev);
    }
    if (e && focused_ == e) {
        e->SetPseudo(kFocus, true);
        Event ev;
        ev.type = EventType::FocusIn;
        ev.target = e;
        ev.relatedTarget = old;
        Dispatch(ev);
    }
    repaint_ = true;
}

void Panel::FocusNext(bool backwards) {
    std::vector<VisualElement*> order;
    auto collect = [&](VisualElement* e) {
        if (e->focusable && e->tabIndex >= 0 && e->EnabledInHierarchy() && !e->style_.displayNone && !e->style_.hidden) order.push_back(e);
    };
    root_->Visit(collect);
    if (order.empty()) return;
    auto it = std::find(order.begin(), order.end(), focused_);
    size_t idx = it == order.end() ? (backwards ? order.size() - 1 : 0)
                                   : (backwards ? (size_t)((it - order.begin()) + order.size() - 1) % order.size() : (size_t)((it - order.begin()) + 1) % order.size());
    SetFocus(order[idx]);
}

bool Panel::WantsTextInput() const { return focused_ && focused_->HasClass("unity-text-input"); }

Cursor Panel::CurrentCursor() const {
    for (VisualElement* a = capture_ ? capture_ : hovered_; a; a = a->parent_)
        if (a->style_.cursor != Cursor::Arrow) return a->style_.cursor;
    return Cursor::Arrow;
}

std::string Panel::ActiveTooltip() const {
    if (!hovered_ || capture_ || time_ - hoverSince_ < 0.6) return "";
    for (VisualElement* a = hovered_; a; a = a->parent_)
        if (!a->tooltip.empty()) return a->tooltip;
    return "";
}

void Panel::Bind(VisualElement* root, std::shared_ptr<BindingSource> source) {
    Unbind(root);
    Binding b;
    b.root = root;
    b.source = std::move(source);
    bindings_.push_back(std::move(b));
    // Field edits write back to the source.
    BindingSource* src = bindings_.back().source.get();
    int id = root->RegisterCallback(EventType::Change, [this, root, src](Event& e) {
        VisualElement* t = e.target;
        if (!t || t->bindingPath.empty() || !t->IsBindable()) return;
        for (auto& b : bindings_)
            if (b.root == root && b.source.get() == src) {
                b.source->Set(t->bindingPath, e.newValue);
                b.last[t] = e.newValue;
            }
    });
    root->userJson["__bindCallback"] = id;
    PollBindings();
}

void Panel::Unbind(VisualElement* root) {
    if (root->userJson.is_object() && root->userJson.contains("__bindCallback")) {
        root->UnregisterCallback(root->userJson["__bindCallback"].get<int>());
        root->userJson.erase("__bindCallback");
    }
    bindings_.erase(std::remove_if(bindings_.begin(), bindings_.end(), [&](auto& b) { return b.root == root; }), bindings_.end());
}

void Panel::PollBindings() {
    for (auto& b : bindings_) {
        b.root->Visit([&](VisualElement* e) {
            if (e->bindingPath.empty() || !e->IsBindable()) return;
            // Do not fight the user while a field is being edited.
            if (focused_ && (focused_ == e || e->IsAncestorOf(focused_)) && e->HasClass("unity-text-field-base")) return;
            Json v = b.source->Get(e->bindingPath);
            auto it = b.last.find(e);
            if (it != b.last.end() && it->second == v) return;
            b.last[e] = v;
            if (!v.is_null()) e->SetValueJson(v, false);
        });
    }
}

}  // namespace prism::uitk
