// Prism Engine — UI Toolkit documents in games.
#include "prism/UIDocument.h"

#include <windows.h>

#include <algorithm>
#include <chrono>
#include <cmath>

#include "prism/Assets.h"
#include "prism/Platform.h"
#include "prism/UI.h"
#include "prism/UIToolkitControls.h"

namespace prism {

void UIDocument::Describe(IArchive& ar) {
    ar.AssetRef(PAsset("sourceAsset", "VisualTreeAsset"), sourceAsset);
    ar.AssetRef(PAsset("styleSheet", "StyleSheet"), styleSheet);
    ar.Int(P("sortingOrder"), sortingOrder);
    static const char* kModes[] = {"Constant Pixel Size", "Scale With Screen Size"};
    ar.Choice(P("scaleMode"), scaleMode, kModes, 2);
    ar.Float(P("scaleFactor"), scaleFactor);
    ar.Vector2(P("referenceResolution"), referenceResolution);
    ar.Float(PRange("match", 0, 1), match);
    static const char* kThemes[] = {"Runtime", "Dark"};
    ar.Choice(P("theme"), theme, kThemes, 2);
}

void RegisterUIDocumentComponents() { ComponentRegistry::Register<UIDocument>("UIDocument"); }

UIDocumentSystem::Doc* UIDocumentSystem::Ensure(UIDocument& d) {
    Doc& doc = docs_[d.id];
    if (doc.comp != &d) {   // new component, or the scene was rebuilt (play mode ended)
        doc = Doc{};
        doc.comp = &d;
    }
    if (!doc.panel) {
        doc.panel = std::make_unique<uitk::Panel>(false);
        doc.panel->debugName = "UIDocument: " + (d.gameObject ? d.gameObject->name : std::string("?"));
        doc.panel->Root()->pickingMode = uitk::PickingMode::Ignore;
        doc.panel->loadTexture = [&doc](const std::string& path) -> const Texture* {
            auto it = doc.textures.find(path);
            if (it != doc.textures.end()) return it->second.get();
            auto& db = AssetDatabase::Get();
            std::string ref = path.rfind("builtin:", 0) == 0 ? path : db.RefFromPath(path);
            auto t = ref.empty() ? nullptr : db.LoadTexture(ref);
            doc.textures[path] = t;
            return t.get();
        };
        doc.panel->getClipboard = [] {
            std::string out;
            if (!OpenClipboard(nullptr)) return out;
            if (HANDLE h = GetClipboardData(CF_UNICODETEXT)) {
                if (auto* w = (const wchar_t*)GlobalLock(h)) { out = Narrow(w); GlobalUnlock(h); }
            }
            CloseClipboard();
            return out;
        };
        doc.panel->setClipboard = [](const std::string& s) {
            if (!OpenClipboard(nullptr)) return;
            EmptyClipboard();
            std::wstring w = Widen(s);
            if (HGLOBAL g = GlobalAlloc(GMEM_MOVEABLE, (w.size() + 1) * sizeof(wchar_t))) {
                std::memcpy(GlobalLock(g), w.c_str(), (w.size() + 1) * sizeof(wchar_t));
                GlobalUnlock(g);
                SetClipboardData(CF_UNICODETEXT, g);
            }
            CloseClipboard();
        };
    }
    if (doc.theme != d.theme) {
        doc.theme = d.theme;
        doc.panel->ClearThemeSheets();
        doc.panel->AddThemeSheet(uitk::DefaultTheme(d.theme == 1 ? "dark" : "runtime"));
    }
    // (Re)load the document when the reference or the file changes.
    auto& db = AssetDatabase::Get();
    std::string treePath = db.PathFromRef(d.sourceAsset), sheetPath = db.PathFromRef(d.styleSheet);
    auto tree = treePath.empty() ? nullptr : uitk::VisualTreeAsset::Load(treePath);
    auto sheet = sheetPath.empty() ? nullptr : uitk::LoadStyleSheet(sheetPath);
    if (tree != doc.tree || sheet != doc.sheet || d.sourceAsset != doc.treeRef || d.styleSheet != doc.sheetRef) {
        doc.tree = tree;
        doc.sheet = sheet;
        doc.treeRef = d.sourceAsset;
        doc.sheetRef = d.styleSheet;
        uitk::VisualElement* root = doc.panel->Root();
        root->Clear();
        for (auto& s : std::vector<std::shared_ptr<uitk::StyleSheet>>(root->StyleSheets())) root->RemoveStyleSheet(s);
        if (sheet) root->AddStyleSheet(sheet);
        if (tree) tree->CloneTree(root);
    }
    return &doc;
}

void UIDocumentSystem::Build(Scene& scene, int width, int height, UIDrawData& out) {
    double now = std::chrono::duration<double>(std::chrono::steady_clock::now().time_since_epoch()).count();
    float dt = lastTime_ > 0 ? (float)std::min(now - lastTime_, 0.25) : 0.0f;
    lastTime_ = now;
    std::vector<UIDocument*> list;
    for (UIDocument* d : scene.FindAll<UIDocument>())
        if (d->enabled && d->gameObject && d->gameObject->ActiveInHierarchy()) list.push_back(d);
    // Forget documents that went away.
    for (auto it = docs_.begin(); it != docs_.end();) {
        bool alive = std::any_of(list.begin(), list.end(), [&](UIDocument* d) { return d->id == it->first && d == it->second.comp; });
        it = alive ? std::next(it) : docs_.erase(it);
    }
    std::stable_sort(list.begin(), list.end(), [](UIDocument* a, UIDocument* b) { return a->sortingOrder < b->sortingOrder; });
    auto lin = [](float c) { return std::pow(std::max(c, 0.0f), 2.2f); };
    if (out.width == 0) { out.width = width; out.height = height; }
    for (UIDocument* d : list) {
        Doc* doc = Ensure(*d);
        float scale = std::max(d->scaleFactor, 0.01f);
        if (d->scaleMode == 1 && d->referenceResolution.x > 0 && d->referenceResolution.y > 0) {
            float lw = std::log2(std::max(1, width) / d->referenceResolution.x), lh = std::log2(std::max(1, height) / d->referenceResolution.y);
            scale = std::pow(2.0f, lw + (lh - lw) * std::clamp(d->match, 0.0f, 1.0f));
        }
        doc->scale = scale;
        uitk::Panel& p = *doc->panel;
        p.scale = scale;
        Vec2 logical{width / scale, height / scale};
        if (logical.x != p.Size().x || logical.y != p.Size().y) p.SetSize(logical.x, logical.y);
        p.Update(dt);
        p.Paint(list_);
        // Indexed draw list -> the UI renderer's triangle list (linear colour), one batch per command.
        for (const uitk::DrawCommand& c : list_.commands) {
            if (c.indexCount == 0) continue;
            UIBatch b;
            b.texture = const_cast<Texture*>(c.texture);
            b.first = (uint32_t)out.vertices.size();
            b.count = c.indexCount;
            b.clipped = true;
            b.clip[0] = c.clip.x;
            b.clip[1] = c.clip.y;
            b.clip[2] = c.clip.Right();
            b.clip[3] = c.clip.Bottom();
            for (uint32_t i = c.firstIndex; i < c.firstIndex + c.indexCount; ++i) {
                const uitk::DrawVertex& v = list_.vertices[list_.indices[i]];
                out.vertices.push_back({v.x, v.y, v.u, v.v, lin(v.r), lin(v.g), lin(v.b), v.a});
            }
            out.batches.push_back(b);
        }
    }
}

namespace {
uitk::Key KeyFromVk(int vk) {
    switch (vk) {
        case VK_TAB: return uitk::Key::Tab;
        case VK_LEFT: return uitk::Key::Left;
        case VK_RIGHT: return uitk::Key::Right;
        case VK_UP: return uitk::Key::Up;
        case VK_DOWN: return uitk::Key::Down;
        case VK_HOME: return uitk::Key::Home;
        case VK_END: return uitk::Key::End;
        case VK_PRIOR: return uitk::Key::PageUp;
        case VK_NEXT: return uitk::Key::PageDown;
        case VK_BACK: return uitk::Key::Backspace;
        case VK_DELETE: return uitk::Key::Delete;
        case VK_RETURN: return uitk::Key::Enter;
        case VK_ESCAPE: return uitk::Key::Escape;
        case VK_SPACE: return uitk::Key::Space;
        case 'A': return uitk::Key::A;
        case 'C': return uitk::Key::C;
        case 'V': return uitk::Key::V;
        case 'X': return uitk::Key::X;
        case 'Z': return uitk::Key::Z;
        case 'Y': return uitk::Key::Y;
        case VK_F2: return uitk::Key::F2;
        case 'B': return uitk::Key::B;
        case 'D': return uitk::Key::D;
        case 'E': return uitk::Key::E;
        case 'F': return uitk::Key::F;
        case 'G': return uitk::Key::G;
        case 'H': return uitk::Key::H;
        case 'I': return uitk::Key::I;
        case 'J': return uitk::Key::J;
        case 'K': return uitk::Key::K;
        case 'L': return uitk::Key::L;
        case 'M': return uitk::Key::M;
        case 'N': return uitk::Key::N;
        case 'O': return uitk::Key::O;
        case 'P': return uitk::Key::P;
        case 'Q': return uitk::Key::Q;
        case 'R': return uitk::Key::R;
        case 'S': return uitk::Key::S;
        case 'T': return uitk::Key::T;
        case 'U': return uitk::Key::U;
        case 'W': return uitk::Key::W;
        case VK_OEM_4: return uitk::Key::LeftBracket;
        case VK_OEM_6: return uitk::Key::RightBracket;
        default: return uitk::Key::None;
    }
}
}  // namespace

bool UIDocumentSystem::Update(Scene&, Vec2 mouse, bool enabled) {
    if (docs_.empty()) return false;
    std::vector<Doc*> order;
    for (auto& [id, d] : docs_) if (d.panel) order.push_back(&d);
    std::stable_sort(order.begin(), order.end(), [](Doc* a, Doc* b) { return a->comp->sortingOrder > b->comp->sortingOrder; });
    if (!enabled) {
        for (Doc* d : order) if (d->hovered) { d->panel->PointerLeftPanel(); d->hovered = false; }
        return false;
    }
    uint32_t mods = (Input::KeyDown(VK_SHIFT) ? uitk::kShift : 0) | (Input::KeyDown(VK_CONTROL) ? uitk::kCtrl : 0) | (Input::KeyDown(VK_MENU) ? uitk::kAlt : 0);
    // The topmost document with an element under the pointer (or the one holding the pointer) gets mouse input.
    Doc* target = nullptr;
    if (pressed_ && docs_.contains(pressed_)) target = &docs_[pressed_];
    if (!target)
        for (Doc* d : order)
            if (d->panel->Pick({mouse.x / d->scale, mouse.y / d->scale})) { target = d; break; }
    for (Doc* d : order) {
        Vec2 p{mouse.x / d->scale, mouse.y / d->scale};
        if (d == target) { d->panel->PointerMove(p, mods); d->hovered = true; }
        else if (d->hovered) { d->panel->PointerLeftPanel(); d->hovered = false; }
    }
    if (target) {
        Vec2 p{mouse.x / target->scale, mouse.y / target->scale};
        for (int b = 0; b < 3; ++b) {
            if (Input::MousePressed(b)) {
                target->panel->PointerDown(p, b, 1, mods);
                pressed_ = target->comp->id;
                focused_ = target->panel->Focused() ? target->comp->id : 0;
            }
            if (Input::MouseReleased(b)) { target->panel->PointerUp(p, b, mods); pressed_ = 0; }
        }
        if (Input::Wheel() != 0) target->panel->Wheel(p, {0, -Input::Wheel()}, mods);
    } else {
        for (int b = 0; b < 3; ++b)
            if (Input::MousePressed(b) && focused_ && docs_.contains(focused_)) { docs_[focused_].panel->SetFocus(nullptr); focused_ = 0; }
        if (Input::MouseReleased(0)) pressed_ = 0;
    }
    // Keyboard to the document with a focused element.
    if (focused_ && docs_.contains(focused_)) {
        uitk::Panel& p = *docs_[focused_].panel;
        if (!p.Focused()) focused_ = 0;
        else {
            static const int kVks[] = {VK_TAB, VK_LEFT, VK_RIGHT, VK_UP, VK_DOWN, VK_HOME, VK_END, VK_PRIOR, VK_NEXT, VK_BACK, VK_DELETE,
                                       VK_RETURN, VK_ESCAPE, VK_SPACE, 'A', 'C', 'V', 'X', 'Z', 'Y', VK_F2};
            for (int vk : kVks)
                if (Input::KeyPressed(vk)) p.KeyDown(KeyFromVk(vk), mods);
            if (p.WantsTextInput())
                for (char32_t ch : Input::Chars()) p.TextInput((uint32_t)ch);
        }
    }
    return target != nullptr;
}

void UIDocumentSystem::Reset() {
    docs_.clear();
    pressed_ = focused_ = 0;
}

uitk::Panel* UIDocumentSystem::PanelFor(ObjectId id) {
    auto it = docs_.find(id);
    return it == docs_.end() ? nullptr : it->second.panel.get();
}

bool UIDocumentSystem::HasKeyboardFocus() const {
    auto it = docs_.find(focused_);
    return it != docs_.end() && it->second.panel && it->second.panel->Focused();
}

}  // namespace prism
