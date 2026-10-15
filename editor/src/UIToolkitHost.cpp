// Prism Engine editor — UI Toolkit panels hosted in the editor's windows (Gui.h).
#include "UIToolkitHost.h"

#include "UITKForm.h"

#include "EditorPlatform.h"

#include <algorithm>
#include <cmath>

#include "prism/Assets.h"
#include "prism/Profiler.h"

namespace prism::editor {

std::shared_ptr<uitk::StyleSheet> UIToolkitHost::EditorSheet() {
    static std::shared_ptr<uitk::StyleSheet> sheet = [] {
        // The editor font: Roboto shipped next to the editor (fonts/DefaultFont.ttf), else Segoe UI. Font sizes are
        // ascent-to-descent heights: Roboto at 14px matches Segoe UI at 16px (about 12px em, Unity's editor size).
        std::string font, size = "16px";
        wchar_t exe[MAX_PATH] = {};
        GetModuleFileNameW(nullptr, exe, MAX_PATH);
        fs::path roboto = fs::path(exe).parent_path() / "fonts" / "DefaultFont.ttf";
        if (fs::exists(roboto)) {
            font = roboto.generic_string();
            size = "14px";
        }
        for (const char* f : {"C:/Windows/Fonts/segoeui.ttf", "C:/Windows/Fonts/arial.ttf"})
            if (font.empty() && fs::exists(f)) font = f;
        std::string css = ".unity-editor-panel { font-size: " + size + "; }\n";
        if (!font.empty()) css = ".unity-editor-panel { font-size: " + size + "; -unity-font: url('file:" + font + "'); }\n";
        // Unity 6 density: 18 px fields and buttons, 1 px spacing.
        css += ".unity-editor-panel .unity-base-field { min-height: 18px; }\n";
        css += ".unity-editor-panel .unity-button { min-height: 18px; }\n";
        css += ".unity-editor-panel .unity-text-input, .unity-editor-panel .unity-base-popup-field__input { min-height: 16px; }\n";
        css += ".unity-editor-panel .unity-toggle__checkmark { color: #D2D2D2; }\n";
        // Play mode tints the editor's chrome (title bar, dock gaps and tab strips, status bar), like Unity's play mode tint.
        css += ".play-mode.tb-root, .play-mode .tb-root { background-color: #1D2635; }\n";
        css += ".play-mode.dock-root, .play-mode .dock-root { background-color: #1D2635; }\n";
        css += ".play-mode .dock-bar { background-color: #26303F; }\n";
        css += ".play-mode .sb { background-color: #1D2635; }\n";
        return uitk::StyleSheet::Parse(css, "builtin:editor.uss");
    }();
    return sheet;
}

uint32_t UIToolkitHost::highlight = 0;
bool UIToolkitHost::playMode = false;
bool UIToolkitHost::pickMode = false;
std::function<void(uitk::Panel*, uitk::VisualElement*)> UIToolkitHost::onPick;

UIToolkitHost::UIToolkitHost(Renderer& renderer, const std::string& debugName) : renderer_(renderer) {
    panel_ = std::make_unique<uitk::Panel>(true);
    panel_->debugName = debugName;
    panel_->AddThemeSheet(uitk::DefaultTheme("dark"));
    panel_->AddThemeSheet(EditorSheet());
    panel_->AddThemeSheet(FormSheet());   // shared editor elements (object fields, forms, toolbars)
    panel_->getClipboard = [] { return gui::GetClipboardText(); };
    panel_->setClipboard = [](const std::string& s) { gui::SetClipboardText(s); };
    panel_->loadTexture = [this](const std::string& path) -> const Texture* {
        auto it = textures_.find(path);
        if (it != textures_.end()) return it->second.get();
        auto& db = AssetDatabase::Get();
        std::string ref = path.rfind("builtin:", 0) == 0 ? path : db.RefFromPath(path);
        auto t = ref.empty() ? nullptr : db.LoadTexture(ref);
        textures_[path] = t;
        return t.get();
    };
}

namespace {
uitk::Key MapKey(int k) {
    switch (k) {
        case gui::KeyTab: return uitk::Key::Tab;
        case gui::KeyLeft: return uitk::Key::Left;
        case gui::KeyRight: return uitk::Key::Right;
        case gui::KeyUp: return uitk::Key::Up;
        case gui::KeyDown: return uitk::Key::Down;
        case gui::KeyHome: return uitk::Key::Home;
        case gui::KeyEnd: return uitk::Key::End;
        case gui::KeyPageUp: return uitk::Key::PageUp;
        case gui::KeyPageDown: return uitk::Key::PageDown;
        case gui::KeyBackspace: return uitk::Key::Backspace;
        case gui::KeyDelete: return uitk::Key::Delete;
        case gui::KeyEnter: return uitk::Key::Enter;
        case gui::KeyEscape: return uitk::Key::Escape;
        case gui::KeySpace: return uitk::Key::Space;
        case gui::KeyF1 + 1: return uitk::Key::F2;
        case gui::KeyLeftBracket: return uitk::Key::LeftBracket;
        case gui::KeyRightBracket: return uitk::Key::RightBracket;
        default: break;
    }
    if (k >= gui::KeyA && k <= gui::KeyA + 25) {
        static const uitk::Key letters[26] = {uitk::Key::A, uitk::Key::B, uitk::Key::C, uitk::Key::D, uitk::Key::E, uitk::Key::F, uitk::Key::G,
                                              uitk::Key::H, uitk::Key::I, uitk::Key::J, uitk::Key::K, uitk::Key::L, uitk::Key::M, uitk::Key::N,
                                              uitk::Key::O, uitk::Key::P, uitk::Key::Q, uitk::Key::R, uitk::Key::S, uitk::Key::T, uitk::Key::U,
                                              uitk::Key::V, uitk::Key::W, uitk::Key::X, uitk::Key::Y, uitk::Key::Z};
        return letters[k - gui::KeyA];
    }
    return uitk::Key::None;
}
const int kKeys[] = {gui::KeyTab, gui::KeyLeft, gui::KeyRight, gui::KeyUp, gui::KeyDown, gui::KeyHome, gui::KeyEnd, gui::KeyPageUp,
                     gui::KeyPageDown, gui::KeyBackspace, gui::KeyDelete, gui::KeyEnter, gui::KeyEscape, gui::KeySpace, gui::KeyF1 + 1,
                     gui::KeyLeftBracket, gui::KeyRightBracket, 'A', 'B', 'C', 'D', 'E', 'F', 'G', 'H', 'I', 'J', 'K', 'L', 'M', 'N',
                     'O', 'P', 'Q', 'R', 'S', 'T', 'U', 'V', 'W', 'X', 'Y', 'Z'};

struct TipState {
    std::string text, shown, drag;
    float hoverTime = 0;
    int frame = -1;
};
TipState g_tip;
}  // namespace

void UIToolkitHost::ShowTooltip(const std::string& text) {
    if (text.empty()) return;
    g_tip.text = text;
    g_tip.frame = gui::GetFrameCount();
}

void UIToolkitHost::ShowDragLabel(const std::string& text) { g_tip.drag = text; }

// The layer: a small panel in a topmost window at the mouse; a tooltip appears after the pointer rests on the same
// element for a moment, a drag label at once.
void UIToolkitHost::DrawTooltipLayer(Renderer& renderer) {
    static UIToolkitHost* host = nullptr;
    static uitk::Label* label = nullptr;
    gui::IO& io = gui::GetIO();
    bool fresh = g_tip.frame >= gui::GetFrameCount() - 1;
    std::string drag = std::move(g_tip.drag);
    g_tip.drag.clear();
    if (const gui::Payload* pl = gui::GetDragPayload(); pl && drag.empty()) drag = pl->label;
    if (!fresh) { g_tip.text.clear(); g_tip.shown.clear(); g_tip.hoverTime = 0; }
    if (fresh && g_tip.text != g_tip.shown) { g_tip.shown = g_tip.text; g_tip.hoverTime = 0; }
    if (fresh) g_tip.hoverTime += io.DeltaTime;
    if (gui::IsMouseDown(0) && drag.empty()) g_tip.hoverTime = 0;
    std::string text = !drag.empty() ? drag : (fresh && g_tip.hoverTime > 0.45f ? g_tip.shown : std::string());
    if (text.empty()) return;
    if (!host) {
        host = new UIToolkitHost(renderer, "Tooltips");   // leaked: lives for the editor's lifetime
        host->Root()->SetInlineStyle("background-color: rgba(0, 0, 0, 0); align-items: flex-start");
        label = host->Root()->AddNew<uitk::Label>();
        label->SetInlineStyle("background-color: #373737; border-width: 1px; border-color: #191919; border-radius: 3px; "
                              "padding: 3px 7px; color: #E4E4E4; white-space: nowrap; align-self: flex-start; flex-grow: 0");
    }
    if (label->Text() != text) label->SetText(text);
    uitk::Rect r = label->Layout();
    float s = host->Panel().scale;
    Vec2 size(std::max(r.w * s, 20.0f) + 2, std::max(r.h * s, 18.0f) + 2);
    Vec2 vs = gui::ViewportSize();
    Vec2 at(io.MousePos.x + 14, io.MousePos.y + 20);
    at.x = std::min(at.x, vs.x - size.x - 4);
    if (at.y + size.y > vs.y) at.y = io.MousePos.y - size.y - 6;
    gui::SetNextWindowPos(at);
    gui::SetNextWindowSize(Vec2(440, size.y));
    gui::Begin("##uitktooltips", gui::WindowNoInputs | gui::WindowTopmost);
    host->Draw("tips", Vec2(440, size.y));
    gui::End();
}

std::unordered_map<const Texture*, void*>& UIToolkitHost::ExternalViews() {
    static auto* m = new std::unordered_map<const Texture*, void*>();
    return *m;
}

void UIToolkitHost::Input(Vec2 origin, bool hovered, bool active) {
    gui::IO& io = gui::GetIO();
    uitk::Panel& p = *panel_;
    float s = p.scale;
    Vec2 m{(io.MousePos.x - origin.x) / s, (io.MousePos.y - origin.y) / s};
    uint32_t mods = (io.KeyShift ? uitk::kShift : 0) | (io.KeyCtrl ? uitk::kCtrl : 0) | (io.KeyAlt ? uitk::kAlt : 0);
    bool captured = p.PointerCapture() != nullptr;
    if ((hovered || active || captured) && (io.MousePos.x != lastMouse_.x || io.MousePos.y != lastMouse_.y)) p.PointerMove(m, mods);
    lastMouse_ = io.MousePos;
    if (!hovered && !active && !captured && wasHovered_) p.PointerLeftPanel();
    wasHovered_ = hovered;
    for (int b = 0; b < 3; ++b) {
        if (gui::IsMouseClicked(b) && hovered) {
            p.PointerDown(m, b, std::max(1, io.MouseClickedCount[b]), mods);
            focused_ = true;
        } else if (gui::IsMouseClicked(b) && !hovered) {
            if (focused_) p.SetFocus(nullptr);
            focused_ = false;
        }
        if (gui::IsMouseReleased(b) && (hovered || active || captured || p.PointerCapture())) p.PointerUp(m, b, mods);
    }
    if (hovered && (io.MouseWheel != 0 || io.MouseWheelH != 0)) p.Wheel(m, {-io.MouseWheelH, -io.MouseWheel}, mods);
    // An element focused from code (e.g. a search box) takes the keyboard while its window is focused.
    bool windowFocused = gui::IsWindowFocused();
    if (!focused_ && p.Focused() && windowFocused) focused_ = true;
    if (focused_ && p.Focused() && windowFocused) {
        for (int k : kKeys) {
            if (gui::IsKeyPressed(k, true)) p.KeyDown(MapKey(k), mods);
            if (gui::IsKeyReleased(k)) p.KeyUp(MapKey(k), mods);
        }
        if (p.WantsTextInput()) {
            io.WantTextInput = true;
            for (uint32_t c : io.InputQueueCharacters) p.TextInput(c);
            io.InputQueueCharacters.clear();
        }
    }
    if (hovered || captured) {
        switch (p.CurrentCursor()) {
            case uitk::Cursor::Text: gui::SetMouseCursor(gui::Cursor::Text); break;
            case uitk::Cursor::ResizeHorizontal: gui::SetMouseCursor(gui::Cursor::ResizeEW); break;
            case uitk::Cursor::ResizeVertical: gui::SetMouseCursor(gui::Cursor::ResizeNS); break;
            case uitk::Cursor::Link: gui::SetMouseCursor(gui::Cursor::Hand); break;
            case uitk::Cursor::Move: gui::SetMouseCursor(gui::Cursor::ResizeAll); break;
            case uitk::Cursor::NotAllowed: gui::SetMouseCursor(gui::Cursor::NotAllowed); break;
            case uitk::Cursor::ResizeUpLeft: gui::SetMouseCursor(gui::Cursor::ResizeNWSE); break;
            case uitk::Cursor::ResizeUpRight: gui::SetMouseCursor(gui::Cursor::ResizeNESW); break;
            default: break;
        }
        std::string tip = p.ActiveTooltip();
        if (!tip.empty() && hovered) ShowTooltip(tip);
    }
}

void UIToolkitHost::BuildBatches(const uitk::DrawList& list, Vec2 origin, std::vector<EmitBatch>& out) {
    size_t n = 0;
    for (const uitk::DrawCommand& c : list.commands) {
        if (c.indexCount == 0) continue;
        if (n == out.size()) out.emplace_back();
        EmitBatch& b = out[n++];   // reused: keeps its vertex capacity
        b.clipMin = Vec2(origin.x + c.clip.x, origin.y + c.clip.y);
        b.clipMax = Vec2(origin.x + c.clip.Right(), origin.y + c.clip.Bottom());
        b.texture = c.texture;
        b.vertices.clear();
        b.vertices.reserve(c.indexCount);
        for (uint32_t i = c.firstIndex; i < c.firstIndex + c.indexCount; ++i) {
            const uitk::DrawVertex& dv = list.vertices[list.indices[i]];
            b.vertices.push_back({origin.x + dv.x, origin.y + dv.y, dv.u, dv.v, gui::FromColor({dv.r, dv.g, dv.b, dv.a})});
        }
    }
    out.resize(n);
}

void UIToolkitHost::SubmitBatches(const std::vector<EmitBatch>& batches) {
    for (const EmitBatch& b : batches) {
        gui::PushClipRect(b.clipMin, b.clipMax);
        void* view = nullptr;   // render targets shown in the panel (looked up every frame: the view may change)
        if (b.texture) {
            auto ext = ExternalViews().find(b.texture);
            if (ext != ExternalViews().end()) view = ext->second;
        }
        gui::AddTriangles(b.vertices.data(), b.vertices.size(), view ? nullptr : b.texture, view);
        gui::PopClipRect();
    }
}

void UIToolkitHost::DrawDebugOverlay(Vec2 origin, bool hovered) {
    uitk::Panel& p = *panel_;
    float s = p.scale;
    bool any = false;
    auto box = [&](uitk::VisualElement* e, gui::Col32 fill, gui::Col32 line) {
        if (!any) { gui::BeginForeground(); any = true; }
        uitk::Rect r = e->WorldBound();
        Vec2 a(origin.x + r.x * s, origin.y + r.y * s), b(origin.x + r.Right() * s, origin.y + r.Bottom() * s);
        gui::AddRectFilled(a, b, fill);
        gui::AddRect(a, b, line);
        uitk::Rect c = e->ContentRect();   // content box (inside padding and border)
        Vec2 ca(a.x + c.x * s, a.y + c.y * s), cb(ca.x + c.w * s, ca.y + c.h * s);
        if (c.w < r.w || c.h < r.h) gui::AddRect(ca, cb, gui::Rgba(110, 220, 120, 200));
    };
    if (pickMode && hovered) {
        gui::IO& io = gui::GetIO();
        if (uitk::VisualElement* e = p.Pick({(io.MousePos.x - origin.x) / s, (io.MousePos.y - origin.y) / s})) {
            box(e, gui::Rgba(80, 150, 255, 50), gui::Rgba(80, 150, 255, 255));
            ShowTooltip(std::string(e->TypeName()) + (e->name.empty() ? "" : " #") + e->name);
        }
    }
    if (highlight)
        if (uitk::VisualElement* e = uitk::VisualElement::FromHandle(highlight); e && e->GetPanel() == &p)
            box(e, gui::Rgba(255, 170, 60, 45), gui::Rgba(255, 170, 60, 255));
    if (any) gui::EndForeground();
}

namespace {
Json PayloadJson(const std::string& type, const uint8_t* data, size_t size) {
    Json j;
    if (type == "PRISM_ASSET") j = {{"type", "asset"}, {"path", std::string((const char*)data, size ? size - 1 : 0)}};
    else if (type == "PRISM_GO" && size >= sizeof(ObjectId)) j = {{"type", "gameObject"}, {"id", *(const ObjectId*)data}};
    else if (type == "SG_PROPERTY") j = {{"type", "sgProperty"}, {"name", std::string((const char*)data, size ? size - 1 : 0)}};
    return j;
}
}  // namespace

void UIToolkitHost::Draw(const char* id, Vec2 size) {
    Vec2 avail = gui::GetContentRegionAvail();
    if (size.x <= 0) size.x = avail.x;
    if (size.y <= 0) size.y = avail.y;
    size.x = std::max(size.x, 1.0f);
    size.y = std::max(size.y, 1.0f);
    Vec2 origin = gui::GetCursorScreenPos();
    origin_ = origin;
    uitk::Panel& p = *panel_;
    p.SetRenderScale(gui::GetPixelRatio().x);   // text is rasterized for the UI scale the gui layer stretches by
    Vec2 logical{size.x / p.scale, size.y / p.scale};
    if (logical.x != p.Size().x || logical.y != p.Size().y) p.SetSize(logical.x, logical.y);
    if (p.Root()->HasClass("play-mode") != playMode) p.Root()->EnableClass("play-mode", playMode);
    // The panel is one item: it owns mouse input inside its rectangle.
    gui::ItemState item = gui::Item(std::string(id) + "#" + std::to_string((uintptr_t)this), origin, size);
    bool active = item.active, hovered = item.hovered;
    gui::IO& io = gui::GetIO();
    Vec2 dm{(io.MousePos.x - origin.x) / p.scale, (io.MousePos.y - origin.y) / p.scale};
    // Drags that start on toolkit elements (rows, tiles) carry a payload other panels understand.
    if (item.activated && gui::IsMouseClicked(0)) {
        uitk::VisualElement* pe = p.Pick(dm);
        dragPressed_ = pe ? pe->Handle() : 0;
        drag_ = {};
        if (pe && dragSource && !dragSource(pe, drag_)) drag_ = {};
    }
    if (active && !drag_.type.empty() && gui::IsMouseDragging(0)) {
        gui::SetDragPayload({drag_.type, drag_.data, drag_.label});
        dragOwn_ = true;
    }
    if (dragOwn_ && !gui::GetDragPayload()) { dragOwn_ = false; drag_ = {}; }
    // Payloads over the panel: DragUpdated while hovering, DragPerform on release.
    if (const gui::Payload* pl = gui::GetDragPayload()) {
        bool inside = io.MousePos.x >= origin.x && io.MousePos.y >= origin.y && io.MousePos.x < origin.x + size.x && io.MousePos.y < origin.y + size.y;
        bool topmost = hovered || (dragOwn_ && inside);
        if (!topmost && inside && !gui::IsAnyItemActive()) topmost = gui::IsWindowHovered();
        if (inside && topmost)
            if (uitk::VisualElement* target = p.Pick(dm)) {
                uitk::Event e;
                e.type = gui::IsDragDropped() ? uitk::EventType::DragPerform : uitk::EventType::DragUpdated;
                e.position = dm;
                e.newValue = PayloadJson(pl->type, pl->data.data(), pl->data.size());
                if (!e.newValue.is_null()) target->SendEvent(e);
            }
    }
    // Popups may reach outside the panel (toolbar dropdowns, lists near a window's edge): they get a topmost window
    // of their own for input and painting.
    Vec2 vs = gui::ViewportSize();
    p.popupArea = {(0 - origin.x) / p.scale, (0 - origin.y) / p.scale, vs.x / p.scale, vs.y / p.scale};
    bool escaping = false;
    uitk::Rect popupRect{0, 0, 0, 0};
    if (p.Overlay()->ChildCount() > 0) {
        uint32_t first = p.Overlay()->ChildAt(0)->Handle();
        if (first != overlayFirst_) { overlayFirst_ = first; overlayFrames_ = 0; }
        bool any = false;
        for (int i = 0; i < p.Overlay()->ChildCount(); ++i) {
            uitk::VisualElement* layer = p.Overlay()->ChildAt(i);
            for (int j = 0; j < layer->ChildCount(); ++j) {
                uitk::Rect r = layer->ChildAt(j)->WorldBound();
                if (!any) { popupRect = r; any = true; continue; }
                float x0 = std::min(popupRect.x, r.x), y0 = std::min(popupRect.y, r.y);
                popupRect = {x0, y0, std::max(popupRect.Right(), r.Right()) - x0, std::max(popupRect.Bottom(), r.Bottom()) - y0};
            }
        }
        escaping = any && (popupRect.x < 0 || popupRect.y < 0 || popupRect.Right() > p.Size().x + 0.5f || popupRect.Bottom() > p.Size().y + 0.5f);
        if (escaping) {
            Vec2 a(origin.x + popupRect.x * p.scale, origin.y + popupRect.y * p.scale), sz(popupRect.w * p.scale, popupRect.h * p.scale);
            gui::SetNextWindowPos(a);
            gui::SetNextWindowSize(sz);
            std::string wid = std::string("##uitkpopup_") + id + std::to_string((uintptr_t)this);
            gui::Begin(wid, gui::WindowTopmost | gui::WindowNoFocusOnAppearing);
            gui::ItemState pi = gui::Item("##hit", a, sz);
            gui::End();
            hovered = hovered || pi.hovered;
            active = active || pi.active;
        }
        // A click outside the panel and its popups closes them (not the click that opened them).
        if (overlayFrames_ > 0 && !hovered && !active && (gui::IsMouseClicked(0) || gui::IsMouseClicked(1))) uitk::CloseMenus(p);
        // Escape closes them too (the panel may not have the keyboard: menus of the title bar, popups of toolbars).
        else if (overlayFrames_ > 0 && gui::IsKeyPressed(gui::KeyEscape, false)) uitk::CloseMenus(p);
        ++overlayFrames_;
    } else {
        overlayFrames_ = 0;
        overlayFirst_ = 0;
    }
    // Pick mode (UI Toolkit Debugger): clicks select elements instead of reaching the panel.
    if (pickMode && hovered) {
        if (gui::IsMouseClicked(0)) {
            uitk::VisualElement* e = p.Pick(dm);
            pickMode = false;
            if (e && onPick) onPick(&p, e);
        }
    } else {
        Input(origin, hovered, active);
    }
    // Immediate-mode containers (script GUI) rebuild before layout. They are found again only when the panel's
    // hierarchy changed (handles: a container removed by another one's build is skipped, not dereferenced).
    {
        if (immVersion_ != p.StructureVersion() || immVersion_ == ~0ull) {
            immHandles_.clear();
            Root()->Visit([&](uitk::VisualElement* e) {
                if (auto* g = dynamic_cast<ImmediateGui*>(e)) immHandles_.push_back(g->Handle());
            });
            immVersion_ = p.StructureVersion();
        }
        immBuild_.clear();
        for (uint32_t h : immHandles_) {
            auto* g = static_cast<ImmediateGui*>(uitk::VisualElement::FromHandle(h));
            if (!g || g->GetPanel() != &p || !g->build) continue;
            bool shown = true;
            for (uitk::VisualElement* a = g; a && shown; a = a->Parent()) shown = !a->Style().displayNone;
            if (shown) immBuild_.push_back(h);
        }
        for (uint32_t h : immBuild_)
            if (auto* g = static_cast<ImmediateGui*>(uitk::VisualElement::FromHandle(h)); g && g->build) g->build(g);
    }
    if (beforePaint) beforePaint();
    {
        PRISM_PROFILE("UITK.Update");
        p.Update(io.DeltaTime);
    }
    // Repaint when something marked the panel dirty, when it draws live content, or while the pointer is on it
    // (cheap insurance for paint code that reads hover or capture state); otherwise last frame's vertices are reused.
    if (p.NeedsRepaint() || p.HasLiveContent() || hovered || active || !batchesValid_) {
        PRISM_PROFILE("UITK.Paint");
        p.PaintRoot(list_);
        BuildBatches(list_, origin, batches_);
        batchOrigin_ = origin;
        batchesValid_ = true;
    } else if (origin.x != batchOrigin_.x || origin.y != batchOrigin_.y) {
        BuildBatches(list_, origin, batches_);   // moved (docking, scrolling of the host window): same paint
        batchOrigin_ = origin;
    }
    // Toolkit content never paints outside its panel (escaping popups go to their own window).
    gui::PushClipRect(origin, Vec2(origin.x + size.x, origin.y + size.y));
    SubmitBatches(batches_);
    bool popup = p.Overlay()->ChildCount() > 0;
    if (popup && !escaping) {
        p.PaintOverlay(overlayList_);
        BuildBatches(overlayList_, origin, overlayBatches_);
        SubmitBatches(overlayBatches_);
    }
    gui::PopClipRect();
    if (popup && escaping) {
        std::string wid = std::string("##uitkpopup_") + id + std::to_string((uintptr_t)this);
        Vec2 a(origin.x + popupRect.x * p.scale, origin.y + popupRect.y * p.scale);
        gui::SetNextWindowPos(a);
        gui::SetNextWindowSize(Vec2(popupRect.w * p.scale, popupRect.h * p.scale));
        gui::Begin(wid, gui::WindowTopmost | gui::WindowNoFocusOnAppearing);
        p.PaintOverlay(overlayList_);
        BuildBatches(overlayList_, origin, overlayBatches_);
        SubmitBatches(overlayBatches_);
        gui::End();
    }
    DrawDebugOverlay(origin, hovered);
    gui::SetCursorScreenPos(Vec2(origin.x, origin.y + size.y));
}

}  // namespace prism::editor
