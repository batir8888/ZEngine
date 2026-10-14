// Prism Engine editor — UI Toolkit panels hosted in ImGui windows.
#include "UIToolkitHost.h"

#include "UITKForm.h"

#include <algorithm>
#include <cmath>

#include <imgui_internal.h>

#include "prism/Assets.h"

namespace prism::editor {

std::shared_ptr<uitk::StyleSheet> UIToolkitHost::EditorSheet() {
    static std::shared_ptr<uitk::StyleSheet> sheet = [] {
        std::string font;
        for (const char* f : {"C:/Windows/Fonts/segoeui.ttf", "C:/Windows/Fonts/arial.ttf"})
            if (fs::exists(f)) { font = f; break; }
        std::string css = ".unity-editor-panel { font-size: 16px; }\n";
        if (!font.empty()) css = ".unity-editor-panel { font-size: 16px; -unity-font: url('file:" + font + "'); }\n";
        css += ".unity-editor-panel .unity-base-field { min-height: 22px; }\n";
        css += ".unity-editor-panel .unity-toggle__checkmark { color: #73B3FF; }\n";
        return uitk::StyleSheet::Parse(css, "builtin:editor.uss");
    }();
    return sheet;
}

uint32_t UIToolkitHost::highlight = 0;
bool UIToolkitHost::pickMode = false;
std::function<void(uitk::Panel*, uitk::VisualElement*)> UIToolkitHost::onPick;

UIToolkitHost::UIToolkitHost(Renderer& renderer, const std::string& debugName) : renderer_(renderer) {
    panel_ = std::make_unique<uitk::Panel>(true);
    panel_->debugName = debugName;
    panel_->AddThemeSheet(uitk::DefaultTheme("dark"));
    panel_->AddThemeSheet(EditorSheet());
    panel_->AddThemeSheet(FormSheet());   // shared editor elements (object fields, forms, toolbars)
    panel_->getClipboard = [] { const char* t = ImGui::GetClipboardText(); return std::string(t ? t : ""); };
    panel_->setClipboard = [](const std::string& s) { ImGui::SetClipboardText(s.c_str()); };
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
uitk::Key MapKey(ImGuiKey k) {
    switch (k) {
        case ImGuiKey_Tab: return uitk::Key::Tab;
        case ImGuiKey_LeftArrow: return uitk::Key::Left;
        case ImGuiKey_RightArrow: return uitk::Key::Right;
        case ImGuiKey_UpArrow: return uitk::Key::Up;
        case ImGuiKey_DownArrow: return uitk::Key::Down;
        case ImGuiKey_Home: return uitk::Key::Home;
        case ImGuiKey_End: return uitk::Key::End;
        case ImGuiKey_PageUp: return uitk::Key::PageUp;
        case ImGuiKey_PageDown: return uitk::Key::PageDown;
        case ImGuiKey_Backspace: return uitk::Key::Backspace;
        case ImGuiKey_Delete: return uitk::Key::Delete;
        case ImGuiKey_Enter: case ImGuiKey_KeypadEnter: return uitk::Key::Enter;
        case ImGuiKey_Escape: return uitk::Key::Escape;
        case ImGuiKey_Space: return uitk::Key::Space;
        case ImGuiKey_A: return uitk::Key::A;
        case ImGuiKey_C: return uitk::Key::C;
        case ImGuiKey_V: return uitk::Key::V;
        case ImGuiKey_X: return uitk::Key::X;
        case ImGuiKey_Z: return uitk::Key::Z;
        case ImGuiKey_Y: return uitk::Key::Y;
        case ImGuiKey_F2: return uitk::Key::F2;
        case ImGuiKey_B: return uitk::Key::B;
        case ImGuiKey_D: return uitk::Key::D;
        case ImGuiKey_E: return uitk::Key::E;
        case ImGuiKey_F: return uitk::Key::F;
        case ImGuiKey_G: return uitk::Key::G;
        case ImGuiKey_H: return uitk::Key::H;
        case ImGuiKey_I: return uitk::Key::I;
        case ImGuiKey_J: return uitk::Key::J;
        case ImGuiKey_K: return uitk::Key::K;
        case ImGuiKey_L: return uitk::Key::L;
        case ImGuiKey_M: return uitk::Key::M;
        case ImGuiKey_N: return uitk::Key::N;
        case ImGuiKey_O: return uitk::Key::O;
        case ImGuiKey_P: return uitk::Key::P;
        case ImGuiKey_Q: return uitk::Key::Q;
        case ImGuiKey_R: return uitk::Key::R;
        case ImGuiKey_S: return uitk::Key::S;
        case ImGuiKey_T: return uitk::Key::T;
        case ImGuiKey_U: return uitk::Key::U;
        case ImGuiKey_W: return uitk::Key::W;
        case ImGuiKey_LeftBracket: return uitk::Key::LeftBracket;
        case ImGuiKey_RightBracket: return uitk::Key::RightBracket;
        default: return uitk::Key::None;
    }
}
const ImGuiKey kKeys[] = {ImGuiKey_Tab, ImGuiKey_LeftArrow, ImGuiKey_RightArrow, ImGuiKey_UpArrow, ImGuiKey_DownArrow, ImGuiKey_Home,
                          ImGuiKey_End, ImGuiKey_PageUp, ImGuiKey_PageDown, ImGuiKey_Backspace, ImGuiKey_Delete, ImGuiKey_Enter,
                          ImGuiKey_KeypadEnter, ImGuiKey_Escape, ImGuiKey_Space, ImGuiKey_A, ImGuiKey_C, ImGuiKey_V, ImGuiKey_X,
                          ImGuiKey_Z, ImGuiKey_Y, ImGuiKey_F2, ImGuiKey_B, ImGuiKey_D, ImGuiKey_E, ImGuiKey_F, ImGuiKey_G, ImGuiKey_H, ImGuiKey_I, ImGuiKey_J, ImGuiKey_K, ImGuiKey_L, ImGuiKey_M, ImGuiKey_N, ImGuiKey_O, ImGuiKey_P, ImGuiKey_Q, ImGuiKey_R, ImGuiKey_S, ImGuiKey_T, ImGuiKey_U, ImGuiKey_W,
                          ImGuiKey_LeftBracket, ImGuiKey_RightBracket};
}  // namespace

namespace {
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
    g_tip.frame = ImGui::GetFrameCount();
}

void UIToolkitHost::ShowDragLabel(const std::string& text) { g_tip.drag = text; }

// The layer: a small panel in a foreground window at the mouse; a tooltip appears after the pointer rests on the
// same element for a moment, a drag label at once.
void UIToolkitHost::DrawTooltipLayer(Renderer& renderer) {
    static UIToolkitHost* host = nullptr;
    static uitk::Label* label = nullptr;
    ImGuiIO& io = ImGui::GetIO();
    bool fresh = g_tip.frame >= ImGui::GetFrameCount() - 1;
    std::string drag = std::move(g_tip.drag);
    g_tip.drag.clear();
    if (!fresh) { g_tip.text.clear(); g_tip.shown.clear(); g_tip.hoverTime = 0; }
    if (fresh && g_tip.text != g_tip.shown) { g_tip.shown = g_tip.text; g_tip.hoverTime = 0; }
    if (fresh) g_tip.hoverTime += io.DeltaTime;
    if (ImGui::IsMouseDown(0) && drag.empty()) g_tip.hoverTime = 0;
    std::string text = !drag.empty() ? drag : (fresh && g_tip.hoverTime > 0.45f ? g_tip.shown : std::string());
    if (text.empty()) return;
    if (!host) {
        host = new UIToolkitHost(renderer, "Tooltips");   // leaked: lives for the editor's lifetime
        host->Root()->SetInlineStyle("background-color: rgba(0, 0, 0, 0); align-items: flex-start");
        label = host->Root()->AddNew<uitk::Label>();
        label->SetInlineStyle("background-color: #2B2B30; border-width: 1px; border-color: #505058; border-radius: 3px; "
                              "padding: 3px 7px; color: #E8E8EE; white-space: nowrap; align-self: flex-start; flex-grow: 0");
    }
    if (label->Text() != text) label->SetText(text);
    uitk::Rect r = label->Layout();
    float s = host->Panel().scale;
    ImVec2 size(std::max(r.w * s, 20.0f) + 2, std::max(r.h * s, 18.0f) + 2);
    ImGuiViewport* vp = ImGui::GetMainViewport();
    ImVec2 at(io.MousePos.x + 14, io.MousePos.y + 20);
    at.x = std::min(at.x, vp->Pos.x + vp->Size.x - size.x - 4);
    if (at.y + size.y > vp->Pos.y + vp->Size.y) at.y = io.MousePos.y - size.y - 6;
    ImGui::SetNextWindowPos(at);
    ImGui::SetNextWindowSize(ImVec2(440, size.y));
    ImGui::PushStyleVar(ImGuiStyleVar_WindowPadding, ImVec2(0, 0));
    ImGui::PushStyleVar(ImGuiStyleVar_WindowBorderSize, 0.0f);
    ImGui::Begin("##uitktooltips", nullptr, ImGuiWindowFlags_NoDecoration | ImGuiWindowFlags_NoInputs | ImGuiWindowFlags_NoBackground |
                                                ImGuiWindowFlags_NoSavedSettings | ImGuiWindowFlags_NoFocusOnAppearing | ImGuiWindowFlags_NoNav |
                                                ImGuiWindowFlags_NoDocking);
    ImGui::PopStyleVar(2);
    ImGui::BringWindowToDisplayFront(ImGui::GetCurrentWindow());
    host->Draw("tips", ImVec2(440, size.y));
    ImGui::End();
}

std::unordered_map<const Texture*, void*>& UIToolkitHost::ExternalViews() {
    static auto* m = new std::unordered_map<const Texture*, void*>();
    return *m;
}

void UIToolkitHost::Input(ImVec2 origin, bool hovered, bool active) {
    ImGuiIO& io = ImGui::GetIO();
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
        if (ImGui::IsMouseClicked(b) && hovered) {
            p.PointerDown(m, b, std::max(1, (int)io.MouseClickedCount[b]), mods);
            focused_ = true;
        } else if (ImGui::IsMouseClicked(b) && !hovered) {
            if (focused_) p.SetFocus(nullptr);
            focused_ = false;
        }
        if (ImGui::IsMouseReleased(b) && (hovered || active || captured || p.PointerCapture())) p.PointerUp(m, b, mods);
    }
    if (hovered && (io.MouseWheel != 0 || io.MouseWheelH != 0)) p.Wheel(m, {-io.MouseWheelH, -io.MouseWheel}, mods);
    // An element focused from code (e.g. a search box) takes the keyboard while its window is focused.
    if (!focused_ && p.Focused() && ImGui::IsWindowFocused(ImGuiFocusedFlags_RootAndChildWindows)) focused_ = true;
    if (focused_ && p.Focused() && ImGui::IsWindowFocused(ImGuiFocusedFlags_RootAndChildWindows)) {
        for (ImGuiKey k : kKeys) {
            if (ImGui::IsKeyPressed(k, true)) p.KeyDown(MapKey(k), mods);
            if (ImGui::IsKeyReleased(k)) p.KeyUp(MapKey(k), mods);
        }
        if (p.WantsTextInput()) {
            for (int i = 0; i < io.InputQueueCharacters.Size; ++i) p.TextInput(io.InputQueueCharacters[i]);
            io.InputQueueCharacters.resize(0);
        }
    }
    if (hovered || captured) {
        switch (p.CurrentCursor()) {
            case uitk::Cursor::Text: ImGui::SetMouseCursor(ImGuiMouseCursor_TextInput); break;
            case uitk::Cursor::ResizeHorizontal: ImGui::SetMouseCursor(ImGuiMouseCursor_ResizeEW); break;
            case uitk::Cursor::ResizeVertical: ImGui::SetMouseCursor(ImGuiMouseCursor_ResizeNS); break;
            case uitk::Cursor::Link: ImGui::SetMouseCursor(ImGuiMouseCursor_Hand); break;
            case uitk::Cursor::Move: ImGui::SetMouseCursor(ImGuiMouseCursor_ResizeAll); break;
            case uitk::Cursor::NotAllowed: ImGui::SetMouseCursor(ImGuiMouseCursor_NotAllowed); break;
            case uitk::Cursor::ResizeUpLeft: ImGui::SetMouseCursor(ImGuiMouseCursor_ResizeNWSE); break;
            case uitk::Cursor::ResizeUpRight: ImGui::SetMouseCursor(ImGuiMouseCursor_ResizeNESW); break;
            default: break;
        }
        std::string tip = p.ActiveTooltip();
        if (!tip.empty() && hovered) ShowTooltip(tip);
    }
}

void UIToolkitHost::Emit(ImDrawList* dl, ImVec2 origin) {
    ImGuiIO& io = ImGui::GetIO();
    ImVec2 white = ImGui::GetFontTexUvWhitePixel();
    ImVec2 clipMin = dl->GetClipRectMin(), clipMax = dl->GetClipRectMax();
    std::vector<uint32_t> remap(list_.vertices.size(), UINT32_MAX);
    std::vector<uint32_t> used;
    for (const uitk::DrawCommand& c : list_.commands) {
        if (c.indexCount == 0) continue;
        ImVec2 a(std::max(clipMin.x, origin.x + c.clip.x), std::max(clipMin.y, origin.y + c.clip.y));
        ImVec2 b(std::min(clipMax.x, origin.x + c.clip.Right()), std::min(clipMax.y, origin.y + c.clip.Bottom()));
        if (b.x <= a.x || b.y <= a.y) continue;
        dl->PushClipRect(a, b, false);
        ImTextureRef tex = io.Fonts->TexRef;
        bool solid = c.texture == nullptr;
        if (!solid) {
            auto ext = ExternalViews().find(c.texture);
            void* srv = ext != ExternalViews().end() ? ext->second : renderer_.TextureView(const_cast<Texture&>(*c.texture));
            if (srv) tex = ImTextureRef((ImTextureID)(intptr_t)srv);
            else solid = true;
        }
        dl->PushTexture(tex);
        // Chunks under the 16-bit index limit.
        uint32_t i = c.firstIndex, end = c.firstIndex + c.indexCount;
        while (i < end) {
            used.clear();
            uint32_t chunkEnd = i;
            while (chunkEnd < end && used.size() < 60000) {
                for (int k = 0; k < 3; ++k) {
                    uint32_t v = list_.indices[chunkEnd + k];
                    if (remap[v] == UINT32_MAX) { remap[v] = (uint32_t)used.size(); used.push_back(v); }
                }
                chunkEnd += 3;
            }
            dl->PrimReserve((int)(chunkEnd - i), (int)used.size());
            ImDrawIdx base = (ImDrawIdx)dl->_VtxCurrentIdx;
            for (uint32_t v : used) {
                const uitk::DrawVertex& dv = list_.vertices[v];
                ImU32 col = IM_COL32((int)std::clamp(dv.r * 255.0f + 0.5f, 0.0f, 255.0f), (int)std::clamp(dv.g * 255.0f + 0.5f, 0.0f, 255.0f),
                                     (int)std::clamp(dv.b * 255.0f + 0.5f, 0.0f, 255.0f), (int)std::clamp(dv.a * 255.0f + 0.5f, 0.0f, 255.0f));
                ImVec2 uv = solid ? white : ImVec2(dv.u, dv.v);
                dl->PrimWriteVtx(ImVec2(origin.x + dv.x, origin.y + dv.y), uv, col);
            }
            for (uint32_t k = i; k < chunkEnd; ++k) dl->PrimWriteIdx((ImDrawIdx)(base + remap[list_.indices[k]]));
            for (uint32_t v : used) remap[v] = UINT32_MAX;
            i = chunkEnd;
        }
        dl->PopTexture();
        dl->PopClipRect();
    }
}

void UIToolkitHost::RunIMGUI(ImVec2 origin) {
    std::vector<uitk::IMGUIContainer*> regions;
    Root()->Visit([&](uitk::VisualElement* e) {
        if (auto* c = dynamic_cast<uitk::IMGUIContainer*>(e); c && c->onGUI && !c->Style().displayNone) {
            for (uitk::VisualElement* a = c; a; a = a->Parent()) if (a->Style().displayNone) return;
            regions.push_back(c);
        }
    });
    float s = panel_->scale;
    ImVec2 savedCursor = ImGui::GetCursorScreenPos();
    for (uitk::IMGUIContainer* c : regions) {
        uitk::Rect r = c->WorldBound();
        // Clip to the visible part of scrolling ancestors.
        uitk::Rect vis = r;
        for (uitk::VisualElement* a = c->Parent(); a; a = a->Parent())
            if (a->Style().overflowHidden) vis = vis.Intersect(a->WorldBound());
        // Unmeasured regions (height 0) still run once so their content height is known.
        if (vis.w <= 0 || (r.h > 0 && vis.h <= 0)) continue;
        ImGui::PushID(c);
        ImGui::SetCursorScreenPos(ImVec2(origin.x + r.x * s, origin.y + r.y * s));
        ImGui::PushClipRect(ImVec2(origin.x + vis.x * s, origin.y + vis.y * s), ImVec2(origin.x + vis.Right() * s, origin.y + vis.Bottom() * s), true);
        ImGui::BeginGroup();
        ImGui::PushItemWidth(r.w * s * 0.6f);
        c->onGUI();
        ImGui::PopItemWidth();
        ImGui::EndGroup();
        ImGui::PopClipRect();
        float h = ImGui::GetItemRectSize().y / s;
        if (c->autoHeight && std::fabs(h - c->contentHeight) > 0.5f) {
            c->contentHeight = h;
            char b[32];
            std::snprintf(b, sizeof(b), "%gpx", std::ceil(h));
            c->SetStyle("height", b);
        }
        ImGui::PopID();
    }
    ImGui::SetCursorScreenPos(savedCursor);
}

void UIToolkitHost::DrawDebugOverlay(ImVec2 origin, bool hovered) {
    uitk::Panel& p = *panel_;
    ImDrawList* dl = ImGui::GetForegroundDrawList();
    float s = p.scale;
    auto box = [&](uitk::VisualElement* e, ImU32 fill, ImU32 line) {
        uitk::Rect r = e->WorldBound();
        ImVec2 a(origin.x + r.x * s, origin.y + r.y * s), b(origin.x + r.Right() * s, origin.y + r.Bottom() * s);
        dl->AddRectFilled(a, b, fill);
        dl->AddRect(a, b, line);
        uitk::Rect c = e->ContentRect();   // content box (inside padding and border)
        ImVec2 ca(a.x + c.x * s, a.y + c.y * s), cb(ca.x + c.w * s, ca.y + c.h * s);
        if (c.w < r.w || c.h < r.h) dl->AddRect(ca, cb, IM_COL32(110, 220, 120, 200));
    };
    if (pickMode && hovered) {
        ImGuiIO& io = ImGui::GetIO();
        if (uitk::VisualElement* e = p.Pick({(io.MousePos.x - origin.x) / s, (io.MousePos.y - origin.y) / s})) {
            box(e, IM_COL32(80, 150, 255, 50), IM_COL32(80, 150, 255, 255));
            ShowTooltip(std::string(e->TypeName()) + (e->name.empty() ? "" : " #") + e->name);
        }
    }
    if (highlight)
        if (uitk::VisualElement* e = uitk::VisualElement::FromHandle(highlight); e && e->GetPanel() == &p)
            box(e, IM_COL32(255, 170, 60, 45), IM_COL32(255, 170, 60, 255));
}

void UIToolkitHost::Draw(const char* id, ImVec2 size) {
    ImVec2 avail = ImGui::GetContentRegionAvail();
    if (size.x <= 0) size.x = avail.x;
    if (size.y <= 0) size.y = avail.y;
    size.x = std::max(size.x, 1.0f);
    size.y = std::max(size.y, 1.0f);
    ImVec2 origin = ImGui::GetCursorScreenPos();
    origin_ = origin;
    uitk::Panel& p = *panel_;
    Vec2 logical{size.x / p.scale, size.y / p.scale};
    if (logical.x != p.Size().x || logical.y != p.Size().y) p.SetSize(logical.x, logical.y);
    ImGui::PushID(id);
    // The panel is one ImGui item: it owns mouse input inside its rectangle (IMGUIContainers overlap it).
    ImGui::SetNextItemAllowOverlap();
    ImGui::InvisibleButton("##uitk", size, ImGuiButtonFlags_MouseButtonLeft | ImGuiButtonFlags_MouseButtonRight | ImGuiButtonFlags_MouseButtonMiddle);
    bool active = ImGui::IsItemActive();
    bool hovered = ImGui::IsItemHovered();
    ImGuiIO& dio = ImGui::GetIO();
    Vec2 dm{(dio.MousePos.x - origin.x) / p.scale, (dio.MousePos.y - origin.y) / p.scale};
    auto payloadJson = [](const std::string& type, const void* data, int size) {
        Json j;
        if (type == "PRISM_ASSET") j = {{"type", "asset"}, {"path", std::string((const char*)data, (size_t)std::max(0, size - 1))}};
        else if (type == "PRISM_GO" && size >= (int)sizeof(ObjectId)) j = {{"type", "gameObject"}, {"id", *(const ObjectId*)data}};
        else if (type == "SG_PROPERTY") j = {{"type", "sgProperty"}, {"name", std::string((const char*)data, (size_t)std::max(0, size - 1))}};
        return j;
    };
    // Drags that start on toolkit elements (rows, tiles) become ImGui drags other windows understand.
    if (ImGui::IsItemActivated()) {
        uitk::VisualElement* pe = p.Pick(dm);
        dragPressed_ = pe ? pe->Handle() : 0;
        drag_ = {};
        if (pe && dragSource && !dragSource(pe, drag_)) drag_ = {};
    }
    if (active && !drag_.type.empty() && ImGui::BeginDragDropSource(ImGuiDragDropFlags_SourceNoPreviewTooltip)) {
        ImGui::SetDragDropPayload(drag_.type.c_str(), drag_.data.data(), drag_.data.size());
        ShowDragLabel(drag_.label);
        ImGui::EndDragDropSource();
        dragOwn_ = true;
    }
    if (dragOwn_) {
        // Drops inside the same panel are delivered here (ImGui never drops onto the source item).
        bool inside = dio.MousePos.x >= origin.x && dio.MousePos.y >= origin.y && dio.MousePos.x < origin.x + size.x && dio.MousePos.y < origin.y + size.y;
        uitk::VisualElement* target = inside ? p.Pick(dm) : nullptr;
        if (target) {
            uitk::Event e;
            e.type = ImGui::IsMouseReleased(0) ? uitk::EventType::DragPerform : uitk::EventType::DragUpdated;
            e.position = dm;
            e.newValue = payloadJson(drag_.type, drag_.data.data(), (int)drag_.data.size());
            if (!e.newValue.is_null()) target->SendEvent(e);
        }
        if (!ImGui::IsMouseDown(0)) { dragOwn_ = false; drag_ = {}; }
    }
    // ImGui drag & drop (assets, scene objects) onto toolkit elements.
    if (ImGui::BeginDragDropTarget()) {
        ImGuiIO& io = ImGui::GetIO();
        Vec2 m{(io.MousePos.x - origin.x) / p.scale, (io.MousePos.y - origin.y) / p.scale};
        if (uitk::VisualElement* target = p.Pick(m)) {
            const ImGuiPayload* peek = ImGui::GetDragDropPayload();
            auto payloadJson = [](const ImGuiPayload* pl) {
                Json j;
                if (pl->IsDataType("PRISM_ASSET")) j = {{"type", "asset"}, {"path", std::string((const char*)pl->Data, (size_t)std::max(0, pl->DataSize - 1))}};
                else if (pl->IsDataType("PRISM_GO")) j = {{"type", "gameObject"}, {"id", *(const ObjectId*)pl->Data}};
                else if (pl->IsDataType("SG_PROPERTY")) j = {{"type", "sgProperty"}, {"name", std::string((const char*)pl->Data, (size_t)std::max(0, pl->DataSize - 1))}};
                return j;
            };
            if (peek) {
                uitk::Event e;
                e.type = uitk::EventType::DragUpdated;
                e.position = m;
                e.newValue = payloadJson(peek);
                if (!e.newValue.is_null()) target->SendEvent(e);
            }
            for (const char* type : {"PRISM_ASSET", "PRISM_GO", "SG_PROPERTY"})
                if (const ImGuiPayload* pl = ImGui::AcceptDragDropPayload(type, ImGuiDragDropFlags_AcceptNoDrawDefaultRect)) {
                    uitk::Event e;
                    e.type = uitk::EventType::DragPerform;
                    e.position = m;
                    e.newValue = payloadJson(pl);
                    target->SendEvent(e);
                }
        }
        ImGui::EndDragDropTarget();
    }
    // ImGui widgets of IMGUIContainers take the mouse when they are hovered or in use.
    if (ImGui::IsAnyItemActive() && !active) hovered = false;
    // Popups may reach outside the panel (toolbar dropdowns, lists near a window's edge): they get an input window
    // of their own on top and are painted in the foreground.
    ImGuiViewport* vp = ImGui::GetMainViewport();
    p.popupArea = {(vp->WorkPos.x - origin.x) / p.scale, (vp->WorkPos.y - origin.y) / p.scale, vp->WorkSize.x / p.scale, vp->WorkSize.y / p.scale};
    bool escaping = false;
    if (p.Overlay()->ChildCount() > 0) {
        uint32_t first = p.Overlay()->ChildAt(0)->Handle();
        if (first != overlayFirst_) { overlayFirst_ = first; overlayFrames_ = 0; }
        uitk::Rect u{0, 0, 0, 0};
        bool any = false;
        for (int i = 0; i < p.Overlay()->ChildCount(); ++i) {
            uitk::VisualElement* layer = p.Overlay()->ChildAt(i);
            for (int j = 0; j < layer->ChildCount(); ++j) {
                uitk::Rect r = layer->ChildAt(j)->WorldBound();
                if (!any) { u = r; any = true; continue; }
                float x0 = std::min(u.x, r.x), y0 = std::min(u.y, r.y);
                u = {x0, y0, std::max(u.Right(), r.Right()) - x0, std::max(u.Bottom(), r.Bottom()) - y0};
            }
        }
        escaping = any && (u.x < 0 || u.y < 0 || u.Right() > p.Size().x + 0.5f || u.Bottom() > p.Size().y + 0.5f);
        if (escaping) {
            ImVec2 a(origin.x + u.x * p.scale, origin.y + u.y * p.scale), sz(u.w * p.scale, u.h * p.scale);
            ImGui::SetNextWindowPos(a);
            ImGui::SetNextWindowSize(sz);
            ImGui::PushStyleVar(ImGuiStyleVar_WindowPadding, ImVec2(0, 0));
            ImGui::PushStyleVar(ImGuiStyleVar_WindowBorderSize, 0.0f);
            std::string wid = std::string("##uitkpopup_") + id + std::to_string((uintptr_t)this);
            ImGui::Begin(wid.c_str(), nullptr, ImGuiWindowFlags_NoDecoration | ImGuiWindowFlags_NoBackground | ImGuiWindowFlags_NoSavedSettings |
                                                   ImGuiWindowFlags_NoFocusOnAppearing | ImGuiWindowFlags_NoNav | ImGuiWindowFlags_NoDocking |
                                                   ImGuiWindowFlags_NoMove);
            ImGui::BringWindowToDisplayFront(ImGui::GetCurrentWindow());
            ImGui::InvisibleButton("##hit", sz, ImGuiButtonFlags_MouseButtonLeft | ImGuiButtonFlags_MouseButtonRight);
            bool ph = ImGui::IsItemHovered(), pa = ImGui::IsItemActive();
            ImGui::End();
            ImGui::PopStyleVar(2);
            hovered = hovered || ph;
            active = active || pa;
        }
        // A click outside the panel and its popups closes them (not the click that opened them).
        if (overlayFrames_ > 0 && !hovered && !active && (ImGui::IsMouseClicked(0) || ImGui::IsMouseClicked(1))) uitk::CloseMenus(p);
        ++overlayFrames_;
    } else {
        overlayFrames_ = 0;
        overlayFirst_ = 0;
    }
    // Pick mode (UI Toolkit Debugger): clicks select elements instead of reaching the panel.
    if (pickMode && hovered) {
        if (ImGui::IsMouseClicked(0)) {
            ImGuiIO& io = ImGui::GetIO();
            uitk::VisualElement* e = p.Pick({(io.MousePos.x - origin.x) / p.scale, (io.MousePos.y - origin.y) / p.scale});
            pickMode = false;
            if (e && onPick) onPick(&p, e);
        }
    } else {
        Input(origin, hovered, active);
    }
    // Immediate-mode containers (script GUI) rebuild before layout.
    {
        std::vector<ImmediateGui*> imm;
        Root()->Visit([&](uitk::VisualElement* e) {
            if (auto* g = dynamic_cast<ImmediateGui*>(e); g && g->build) {
                for (uitk::VisualElement* a = g; a; a = a->Parent()) if (a->Style().displayNone) return;
                imm.push_back(g);
            }
        });
        for (ImmediateGui* g : imm) g->build(g);
    }
    if (beforePaint) beforePaint();
    p.Update(ImGui::GetIO().DeltaTime);
    p.PaintRoot(list_);
    // Toolkit content never paints outside its panel (escaping popups go to the foreground list below).
    ImGui::PushClipRect(origin, ImVec2(origin.x + size.x, origin.y + size.y), true);
    Emit(ImGui::GetWindowDrawList(), origin);
    ImGui::SetCursorScreenPos(origin);
    // While a popup is open, immediate-mode widgets below it must not take the mouse.
    bool popup = p.Overlay()->ChildCount() > 0;
    if (popup) ImGui::PushItemFlag(ImGuiItemFlags_Disabled, true);
    RunIMGUI(origin);
    if (popup) ImGui::PopItemFlag();
    if (popup && !escaping) {
        p.PaintOverlay(list_);
        Emit(ImGui::GetWindowDrawList(), origin);
    }
    ImGui::PopClipRect();
    if (popup && escaping) {
        p.PaintOverlay(list_);
        Emit(ImGui::GetForegroundDrawList(), origin);
    }
    DrawDebugOverlay(origin, hovered);
    ImGui::SetCursorScreenPos(ImVec2(origin.x, origin.y + size.y));
    ImGui::Dummy(ImVec2(0, 0));
    ImGui::PopID();
}

}  // namespace prism::editor
