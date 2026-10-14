// Prism Engine editor — immediate-mode canvases on UI Toolkit (see CanvasUITK.h).
#include "CanvasUITK.h"

#include <algorithm>
#include <cmath>
#include <unordered_map>

#include "UIToolkitHost.h"
#include "prism/Assets.h"

namespace prism::editor {

using namespace uitk;

namespace {
Color Col(ImU32 c) {
    return {(float)((c >> IM_COL32_R_SHIFT) & 0xFF) / 255.0f, (float)((c >> IM_COL32_G_SHIFT) & 0xFF) / 255.0f,
            (float)((c >> IM_COL32_B_SHIFT) & 0xFF) / 255.0f, (float)((c >> IM_COL32_A_SHIFT) & 0xFF) / 255.0f};
}

const char* CursorName(Cursor c) {
    switch (c) {
        case Cursor::Text: return "text";
        case Cursor::ResizeHorizontal: return "resize-horizontal";
        case Cursor::ResizeVertical: return "resize-vertical";
        case Cursor::Link: return "link";
        case Cursor::Move: return "move-arrow";
        case Cursor::NotAllowed: return "not-allowed";
        case Cursor::ResizeUpLeft: return "resize-up-left";
        case Cursor::ResizeUpRight: return "resize-up-right";
        default: return "arrow";
    }
}

// Placeholder textures standing for GPU views (one per view, kept for the editor's lifetime).
const Texture* ViewTexture(void* srv) {
    static auto* views = new std::unordered_map<void*, std::unique_ptr<Texture>>();
    auto& t = (*views)[srv];
    if (!t) {
        t = std::make_unique<Texture>();
        t->name = "external view";
        t->width = t->height = 1;
        UIToolkitHost::ExternalViews()[t.get()] = srv;
    }
    return t.get();
}
}  // namespace

namespace {
int g_keyboardFrame = -10;
}

bool UITKCanvas::AnyHasKeyboard() { return g_keyboardFrame >= ImGui::GetFrameCount() - 1; }

UITKCanvas::UITKCanvas(const char* debugName) {
    (void)debugName;
}

UITKCanvas::~UITKCanvas() = default;

Vec2 UITKCanvas::L(ImVec2 p) const {
    float s = host_ ? host_->Panel().scale : 1.0f;
    return {(p.x - origin_.x) / s, (p.y - origin_.y) / s};
}

float UITKCanvas::S(float v) const { return v / (host_ ? host_->Panel().scale : 1.0f); }

bool UITKCanvas::Dragging(int b, float threshold) const {
    if (!down_[b]) return false;
    float dx = mouse.x - press_[b].x, dy = mouse.y - press_[b].y;
    return dx * dx + dy * dy > threshold * threshold;
}

bool UITKCanvas::KeyPressed(Key k) const { return std::find(keys_.begin(), keys_.end(), k) != keys_.end(); }
bool UITKCanvas::KeyHeld(Key k) const { return focused && std::find(held_.begin(), held_.end(), k) != held_.end(); }

void UITKCanvas::Reset() {
    for (int b = 0; b < 3; ++b) clicked_[b] = double_[b] = released_[b] = false;
    keys_.clear();
    wheelAcc_ = 0;
    dragOverAcc_ = Json();
    droppedAcc_ = Json();
}

void UITKCanvas::Draw(Renderer& renderer, const char* id, ImVec2 size, const std::function<void(UITKCanvas&)>& draw) {
    if (!host_) {
        host_ = std::make_unique<UIToolkitHost>(renderer, "Canvas");
        VisualElement* root = host_->Root();
        root->SetInlineStyle("flex-grow: 1");
        element_ = root->AddNew<VisualElement>();
        element_->AddClass("prism-canvas");
        element_->SetInlineStyle("flex-grow: 1; overflow: hidden");
        element_->focusable = true;
        element_->generateVisualContent = [this](Painter& p, const Rect&) { Paint(p); };
        auto mods = [this](const Event& e) {
            ctrl = (e.modifiers & kCtrl) != 0;
            shift = (e.modifiers & kShift) != 0;
            alt = (e.modifiers & kAlt) != 0;
        };
        auto screen = [this](const Event& e) {
            float s = host_->Panel().scale;
            return ImVec2(origin_.x + e.position.x * s, origin_.y + e.position.y * s);
        };
        element_->RegisterCallback(EventType::PointerDown, [this, mods, screen](Event& e) {
            mods(e);
            int b = std::clamp(e.button, 0, 2);
            mouse = screen(e);
            haveMouse_ = true;
            clicked_[b] = true;
            double_[b] = e.clickCount >= 2;
            down_[b] = true;
            press_[b] = mouse;
            element_->GetPanel()->SetFocus(element_);
            element_->GetPanel()->CapturePointer(element_);
            e.StopPropagation();
        });
        element_->RegisterCallback(EventType::PointerUp, [this, mods, screen](Event& e) {
            mods(e);
            int b = std::clamp(e.button, 0, 2);
            mouse = screen(e);
            if (down_[b]) released_[b] = true;
            down_[b] = false;
            if (!down_[0] && !down_[1] && !down_[2] && element_->GetPanel()->PointerCapture() == element_)
                element_->GetPanel()->CapturePointer(nullptr);
        });
        element_->RegisterCallback(EventType::PointerMove, [this, mods, screen](Event& e) {
            mods(e);
            mouse = screen(e);
            haveMouse_ = true;
        });
        element_->RegisterCallback(EventType::PointerEnter, [this](Event&) { hovered = true; });
        element_->RegisterCallback(EventType::PointerLeave, [this](Event&) { hovered = false; });
        element_->RegisterCallback(EventType::Wheel, [this, mods, screen](Event& e) {
            mods(e);
            mouse = screen(e);
            wheelAcc_ += -e.delta.y;
            e.StopPropagation();
        });
        element_->RegisterCallback(EventType::KeyDown, [this, mods](Event& e) {
            mods(e);
            keys_.push_back(e.key);
            if (std::find(held_.begin(), held_.end(), e.key) == held_.end()) held_.push_back(e.key);
        });
        element_->RegisterCallback(EventType::KeyUp, [this, mods](Event& e) {
            mods(e);
            held_.erase(std::remove(held_.begin(), held_.end(), e.key), held_.end());
        });
        element_->RegisterCallback(EventType::FocusIn, [this](Event&) { focused = true; });
        element_->RegisterCallback(EventType::FocusOut, [this](Event&) { focused = false; held_.clear(); });
        element_->RegisterCallback(EventType::DragUpdated, [this](Event& e) { dragOverAcc_ = e.newValue; });
        element_->RegisterCallback(EventType::DragPerform, [this](Event& e) { droppedAcc_ = e.newValue; });
    }
    if (size.x <= 0) size.x = ImGui::GetContentRegionAvail().x;
    if (size.y <= 0) size.y = ImGui::GetContentRegionAvail().y;
    size.x = std::max(size.x, 1.0f);
    size.y = std::max(size.y, 1.0f);
    ImVec2 at = ImGui::GetCursorScreenPos();
    host_->beforePaint = [this, at, size, &draw]() {
        // Coordinates follow the window (it may move between frames: keep the mouse where it is on screen).
        origin_ = at;
        size_ = size;
        if (!haveMouse_) mouse = ImGui::GetIO().MousePos;
        mouseDelta = ImVec2(mouse.x - lastMouse_.x, mouse.y - lastMouse_.y);
        lastMouse_ = mouse;
        wheel = wheelAcc_;
        dragOver_ = dragOverAcc_;
        dropped_ = droppedAcc_;
        // A popup over the canvas (menus) takes the pointer.
        bool overlay = host_->Panel().Overlay()->ChildCount() > 0;
        bool wasHovered = hovered;
        if (overlay) hovered = false;
        tooltip_.clear();
        cursor_ = Cursor::Arrow;
        cmds_.clear();
        const ComputedStyle& st = element_->Style();
        fontSize_ = st.fontSize > 0 ? st.fontSize : 13.0f;
        font_ = st.font;
        if (focused && host_->HasFocus() && ImGui::IsWindowFocused(ImGuiFocusedFlags_RootAndChildWindows)) g_keyboardFrame = ImGui::GetFrameCount();
        draw(*this);
        hovered = wasHovered;
        element_->tooltip = tooltip_;
        if (cursor_ != shownCursor_) {
            shownCursor_ = cursor_;
            element_->SetStyle("cursor", CursorName(cursor_));
        }
        element_->MarkDirtyRepaint();
        Reset();
    };
    host_->Draw(id, size);
    host_->beforePaint = nullptr;
}

void UITKCanvas::Paint(Painter& p) {
    Rect saved = p.clip;
    clipStack_.clear();
    for (auto& c : cmds_) c(p);
    p.clip = saved;
}

// ------------------------------------------------------------------ shapes
void UITKCanvas::AddLine(ImVec2 a, ImVec2 b, ImU32 col, float th) {
    Vec2 la = L(a), lb = L(b);
    float w = S(th);
    Color c = Col(col);
    cmds_.push_back([la, lb, w, c](Painter& p) {
        p.BeginPath();
        p.MoveTo(la);
        p.LineTo(lb);
        p.Stroke(c, w);
    });
}

void UITKCanvas::AddPolyline(const std::vector<ImVec2>& pts, ImU32 col, float th) {
    if (pts.size() < 2) return;
    std::vector<Vec2> lp;
    lp.reserve(pts.size());
    for (auto& q : pts) lp.push_back(L(q));
    float w = S(th);
    Color c = Col(col);
    cmds_.push_back([lp = std::move(lp), w, c](Painter& p) {
        p.BeginPath();
        p.MoveTo(lp[0]);
        for (size_t i = 1; i < lp.size(); ++i) p.LineTo(lp[i]);
        p.Stroke(c, w);
    });
}

void UITKCanvas::AddRectFilled(ImVec2 a, ImVec2 b, ImU32 col, float rounding) {
    Vec2 la = L(a), lb = L(b);
    Rect r{std::min(la.x, lb.x), std::min(la.y, lb.y), std::fabs(lb.x - la.x), std::fabs(lb.y - la.y)};
    float rr = S(rounding);
    Color c = Col(col);
    cmds_.push_back([r, rr, c](Painter& p) {
        float radii[4] = {rr, rr, rr, rr};
        p.FillRect(r, c, rr > 0 ? radii : nullptr);
    });
}

void UITKCanvas::AddRect(ImVec2 a, ImVec2 b, ImU32 col, float rounding, float th) {
    Vec2 la = L(a), lb = L(b);
    Rect r{std::min(la.x, lb.x), std::min(la.y, lb.y), std::fabs(lb.x - la.x), std::fabs(lb.y - la.y)};
    float rr = S(rounding), w = S(th);
    Color c = Col(col);
    cmds_.push_back([r, rr, w, c](Painter& p) {
        float radii[4] = {rr, rr, rr, rr};
        float widths[4] = {w, w, w, w};
        Color colors[4] = {c, c, c, c};
        p.Border(r, widths, colors, radii);
    });
}

void UITKCanvas::AddTriangleFilled(ImVec2 a, ImVec2 b, ImVec2 c3, ImU32 col) {
    Vec2 la = L(a), lb = L(b), lc = L(c3);
    Color c = Col(col);
    cmds_.push_back([la, lb, lc, c](Painter& p) {
        p.BeginPath();
        p.MoveTo(la);
        p.LineTo(lb);
        p.LineTo(lc);
        p.ClosePath();
        p.Fill(c);
    });
}

void UITKCanvas::AddQuadFilled(ImVec2 a, ImVec2 b, ImVec2 c3, ImVec2 d, ImU32 col) {
    Vec2 la = L(a), lb = L(b), lc = L(c3), ld = L(d);
    Color c = Col(col);
    cmds_.push_back([la, lb, lc, ld, c](Painter& p) {
        p.BeginPath();
        p.MoveTo(la);
        p.LineTo(lb);
        p.LineTo(lc);
        p.LineTo(ld);
        p.ClosePath();
        p.Fill(c);
    });
}

void UITKCanvas::AddQuad(ImVec2 a, ImVec2 b, ImVec2 c3, ImVec2 d, ImU32 col, float th) {
    Vec2 la = L(a), lb = L(b), lc = L(c3), ld = L(d);
    float w = S(th);
    Color c = Col(col);
    cmds_.push_back([la, lb, lc, ld, w, c](Painter& p) {
        p.BeginPath();
        p.MoveTo(la);
        p.LineTo(lb);
        p.LineTo(lc);
        p.LineTo(ld);
        p.ClosePath();
        p.Stroke(c, w);
    });
}

void UITKCanvas::AddCircleFilled(ImVec2 center, float r, ImU32 col) {
    Vec2 lc = L(center);
    float lr = S(r);
    Color c = Col(col);
    cmds_.push_back([lc, lr, c](Painter& p) {
        p.BeginPath();
        p.ArcTo(lc, lr, 0, 360);
        p.ClosePath();
        p.Fill(c);
    });
}

void UITKCanvas::AddCircle(ImVec2 center, float r, ImU32 col, float th) {
    Vec2 lc = L(center);
    float lr = S(r), w = S(th);
    Color c = Col(col);
    cmds_.push_back([lc, lr, w, c](Painter& p) {
        p.BeginPath();
        p.ArcTo(lc, lr, 0, 360);
        p.ClosePath();
        p.Stroke(c, w);
    });
}

void UITKCanvas::AddBezierCubic(ImVec2 p0, ImVec2 p1, ImVec2 p2, ImVec2 p3, ImU32 col, float th) {
    Vec2 a = L(p0), b = L(p1), c2 = L(p2), d = L(p3);
    float w = S(th);
    Color c = Col(col);
    cmds_.push_back([a, b, c2, d, w, c](Painter& p) {
        p.BeginPath();
        p.MoveTo(a);
        p.BezierTo(b, c2, d);
        p.Stroke(c, w);
    });
}

void UITKCanvas::AddText(ImVec2 pos, ImU32 col, const std::string& text, float fontSize) {
    if (text.empty()) return;
    Vec2 lp = L(pos);
    float fs = fontSize > 0 ? S(fontSize) : fontSize_;
    float scale = host_ ? host_->Panel().scale : 1.0f;
    TextLayout t = LayoutText(text, font_, fs, scale, 0, false, TextAnchor::UpperLeft, 0);
    Color c = Col(col);
    cmds_.push_back([t = std::move(t), lp, c](Painter& p) { p.Text(t, lp, c); });
}

ImVec2 UITKCanvas::CalcTextSize(const std::string& text, float fontSize) const {
    float fs = fontSize > 0 ? S(fontSize) : fontSize_;
    float scale = host_ ? host_->Panel().scale : 1.0f;
    Vec2 m = MeasureText(text, font_, fs, scale, 0, false);
    return ImVec2(m.x * scale, m.y * scale);
}

void UITKCanvas::AddImage(const Texture* tex, ImVec2 a, ImVec2 b, ImVec2 uv0, ImVec2 uv1, ImU32 tint) {
    if (!tex) return;
    Vec2 la = L(a), lb = L(b);
    Rect r{la.x, la.y, lb.x - la.x, lb.y - la.y};
    Rect uv{uv0.x, uv0.y, uv1.x - uv0.x, uv1.y - uv0.y};
    Color c = Col(tint);
    cmds_.push_back([tex, r, uv, c](Painter& p) { p.Image(r, tex, uv, c); });
}

void UITKCanvas::AddImage(void* srv, ImVec2 a, ImVec2 b, ImVec2 uv0, ImVec2 uv1, ImU32 tint) {
    if (!srv) return;
    AddImage(ViewTexture(srv), a, b, uv0, uv1, tint);
}

void UITKCanvas::PushClipRect(ImVec2 a, ImVec2 b) {
    Vec2 la = L(a), lb = L(b);
    cmds_.push_back([this, la, lb](Painter& p) {
        clipStack_.push_back(p.clip);
        Vec2 wa = p.transform.Apply(la), wb = p.transform.Apply(lb);
        Rect r{std::min(wa.x, wb.x), std::min(wa.y, wb.y), std::fabs(wb.x - wa.x), std::fabs(wb.y - wa.y)};
        p.clip = p.clip.Intersect(r);
    });
}

void UITKCanvas::PopClipRect() {
    cmds_.push_back([this](Painter& p) {
        if (clipStack_.empty()) return;
        p.clip = clipStack_.back();
        clipStack_.pop_back();
    });
}

}  // namespace prism::editor
