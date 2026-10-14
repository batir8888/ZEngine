// Prism Engine — UI Toolkit for C# scripts: element handles, properties, styles, queries, events and list views
// exposed as "uitk.*" engine services. Events and ListView callbacks call into managed code synchronously
// (ScriptSystem::Call), so C# handlers can stop propagation.
#include <algorithm>
#include <cstring>

#include "prism/Engine.h"
#include "prism/UI.h"
#include "prism/UIToolkitControls.h"

namespace prism {

namespace {
using namespace uitk;

int CopyOut(const std::string& s, char* buf, int cap) {
    if (buf && cap > 0) {
        size_t n = std::min(s.size(), (size_t)cap - 1);
        std::memcpy(buf, s.data(), n);
        buf[n] = 0;
    }
    return (int)s.size() + 1;
}

// Elements created by scripts and not (yet) in a tree.
std::unordered_map<uint32_t, std::unique_ptr<VisualElement>>& Orphans() {
    static auto* o = new std::unordered_map<uint32_t, std::unique_ptr<VisualElement>>();   // released by UITKBridgeReset
    return *o;
}

VisualElement* El(const std::string& h) { return VisualElement::FromHandle((uint32_t)std::strtoul(h.c_str(), nullptr, 10)); }

const char* kEventNames[] = {"PointerDown", "PointerUp", "PointerMove", "PointerEnter", "PointerLeave", "Click", "Wheel", "KeyDown", "KeyUp",
                             "TextInput", "FocusIn", "FocusOut", "Change", "AttachToPanel", "DetachFromPanel", "GeometryChanged",
                             "ContextClick", "Submit", "DragUpdated", "DragPerform"};
static_assert(sizeof(kEventNames) / sizeof(kEventNames[0]) == (size_t)EventType::Count, "event names out of sync");

int KeyCodeOf(Key k) {   // PrismEngine.KeyCode values (Win32 virtual keys)
    switch (k) {
        case Key::Tab: return 9;
        case Key::Backspace: return 8;
        case Key::Enter: return 13;
        case Key::Escape: return 27;
        case Key::Space: return 32;
        case Key::PageUp: return 33;
        case Key::PageDown: return 34;
        case Key::End: return 35;
        case Key::Home: return 36;
        case Key::Left: return 37;
        case Key::Up: return 38;
        case Key::Right: return 39;
        case Key::Down: return 40;
        case Key::Delete: return 46;
        case Key::A: return 65;
        case Key::C: return 67;
        case Key::V: return 86;
        case Key::X: return 88;
        case Key::Y: return 89;
        case Key::Z: return 90;
        case Key::F2: return 113;
        case Key::B: return 66;
        case Key::D: return 68;
        case Key::E: return 69;
        case Key::F: return 70;
        case Key::G: return 71;
        case Key::H: return 72;
        case Key::I: return 73;
        case Key::J: return 74;
        case Key::K: return 75;
        case Key::L: return 76;
        case Key::M: return 77;
        case Key::N: return 78;
        case Key::O: return 79;
        case Key::P: return 80;
        case Key::Q: return 81;
        case Key::R: return 82;
        case Key::S: return 83;
        case Key::T: return 84;
        case Key::U: return 85;
        case Key::W: return 87;
        case Key::LeftBracket: return 219;
        case Key::RightBracket: return 221;
        default: return 0;
    }
}

Json RectJson(const Rect& r) { return Json::array({r.x, r.y, r.w, r.h}); }

void HookEvent(VisualElement& e, EventType type, bool trickle) {
    std::string key = std::string("__cs_") + kEventNames[(int)type] + (trickle ? "_t" : "");
    if (e.userJson.is_object() && e.userJson.contains(key)) return;
    uint32_t handle = e.Handle();
    int id = e.RegisterCallback(type, [handle, type, trickle](Event& ev) {
        ScriptSystem& scripts = Engine::Get().Scripts();
        if (!scripts.Ready()) return;
        Json j = {{"cmd", "uitkEvent"}, {"h", handle}, {"type", kEventNames[(int)type]}, {"target", ev.target ? ev.target->Handle() : 0},
                  {"phase", ev.phase}, {"pos", {ev.position.x, ev.position.y}}, {"local", {ev.localPosition.x, ev.localPosition.y}},
                  {"delta", {ev.delta.x, ev.delta.y}}, {"button", ev.button}, {"clicks", ev.clickCount}, {"mods", ev.modifiers},
                  {"key", KeyCodeOf(ev.key)}, {"char", ev.character}, {"trickle", trickle}};
        if (type == EventType::Change) { j["prev"] = ev.previousValue; j["new"] = ev.newValue; }
        if (type == EventType::GeometryChanged && ev.target) j["rect"] = RectJson(ev.target->Layout());
        Json r = scripts.Call(j);
        if (r.is_object()) {
            if (r.value("stop", false)) ev.StopPropagation();
            if (r.value("prevent", false)) ev.PreventDefault();
        }
    }, trickle);
    e.userJson[key] = id;
}

Json ResolvedStyle(const VisualElement& e, const std::string& p) {
    const ComputedStyle& s = e.Style();
    auto col = [](const Color& c) { return Json::array({c.r, c.g, c.b, c.a}); };
    Rect l = e.Layout();
    if (p == "width") return l.w;
    if (p == "height") return l.h;
    if (p == "left") return l.x;
    if (p == "top") return l.y;
    if (p == "opacity") return s.opacity;
    if (p == "color") return col(s.color);
    if (p == "backgroundColor") return col(s.background);
    if (p == "fontSize") return s.fontSize;
    if (p == "display") return s.displayNone ? "None" : "Flex";
    if (p == "visibility") return s.hidden ? "Hidden" : "Visible";
    if (p == "rotate") return s.rotate;
    if (p == "scale") return Json::array({s.scale.x, s.scale.y});
    if (p == "flexGrow") return s.flexGrow;
    return Json();
}
}  // namespace

// Releases elements scripts created during play (called when play mode ends).
void UITKBridgeReset() { Orphans().clear(); }

int UITKService(const std::string& s, const std::string& k, const std::string& v, float* result, char* sbuf, int scap) {
    auto num = [&](float x) { if (result) *result = x; return 1; };
    auto reply = [&](const std::string& x) { return CopyOut(x, sbuf, scap); };
    auto json = [&](const Json& j) { return reply(j.dump()); };
    Engine& eng = Engine::Get();

    if (s == "uitk.docRoot") {   // UIDocument component id -> root element
        UIDocumentSystem& docs = eng.UI().Documents();
        uitk::Panel* p = docs.PanelFor((ObjectId)std::strtoul(k.c_str(), nullptr, 10));
        if (!p) {   // not drawn yet this frame: build once so the tree exists
            UIDrawData scratch;
            eng.UI().Build(eng.GetScene(), std::max(1, eng.screenWidth), std::max(1, eng.screenHeight), scratch);
            p = docs.PanelFor((ObjectId)std::strtoul(k.c_str(), nullptr, 10));
        }
        return num(p ? (float)p->Root()->Handle() : 0.0f);
    }
    if (s == "uitk.create") {
        auto e = CreateElement(k);
        if (!e) e = std::make_unique<VisualElement>();
        uint32_t h = e->Handle();
        Orphans()[h] = std::move(e);
        return num((float)h);
    }
    if (s == "uitk.cloneAsset") {   // path -> new TemplateContainer
        auto a = VisualTreeAsset::Load(k);
        if (!a) return num(0);
        auto e = a->Instantiate();
        uint32_t h = e->Handle();
        Orphans()[h] = std::move(e);
        return num((float)h);
    }
    VisualElement* e = El(k);
    if (!e) return 0;
    if (s == "uitk.type") return reply(e->TypeName());
    if (s == "uitk.release") { if (!e->Parent()) Orphans().erase(e->Handle()); return num(1); }
    if (s == "uitk.add" || s == "uitk.insert") {   // v = "child [index]"
        uint32_t ch = 0;
        int index = -1;
        std::sscanf(v.c_str(), "%u %d", &ch, &index);
        VisualElement* child = VisualElement::FromHandle(ch);
        if (!child || child == e || child->IsAncestorOf(e)) return num(0);
        std::unique_ptr<VisualElement> owned;
        auto it = Orphans().find(ch);
        if (it != Orphans().end()) { owned = std::move(it->second); Orphans().erase(it); }
        else owned = child->RemoveFromHierarchy();
        if (!owned) return num(0);
        if (s == "uitk.insert") e->Insert(index, std::move(owned));
        else e->Add(std::move(owned));
        return num(1);
    }
    if (s == "uitk.remove") {   // detach (keeps the element alive for the script)
        auto owned = e->RemoveFromHierarchy();
        if (owned) Orphans()[e->Handle()] = std::move(owned);
        return num(1);
    }
    if (s == "uitk.clear") { e->Clear(); return num(1); }
    if (s == "uitk.children") {   // v: "content" (default) or "hierarchy"
        VisualElement* c = v == "hierarchy" ? e : e->ContentContainer();
        Json arr = Json::array();
        for (int i = 0; i < c->ChildCount(); ++i) arr.push_back({c->ChildAt(i)->Handle(), c->ChildAt(i)->TypeName()});
        return json(arr);
    }
    if (s == "uitk.parent") {
        VisualElement* p = e->Parent();
        // Report the logical parent: the element whose content container holds e.
        if (p && p->Parent() && p->Parent()->ContentContainer() == p) p = p->Parent();
        return json(p ? Json::array({p->Handle(), p->TypeName()}) : Json());
    }
    if (s == "uitk.query") {   // v = {"name","class","type"}
        Json q = Json::parse(v, nullptr, false);
        std::vector<VisualElement*> found;
        e->Query(q.value("name", ""), q.value("class", ""), q.value("type", ""), found);
        Json arr = Json::array();
        for (VisualElement* f : found)
            if (f != e) arr.push_back({f->Handle(), f->TypeName()});
        return json(arr);
    }
    if (s == "uitk.class") {   // v = "+name" add, "-name" remove, "~name" toggle, "?name" test
        if (v.size() < 2) return num(0);
        std::string c = v.substr(1);
        if (v[0] == '+') e->AddClass(c);
        else if (v[0] == '-') e->RemoveClass(c);
        else if (v[0] == '~') e->ToggleClass(c);
        return num(e->HasClass(c) ? 1.0f : 0.0f);
    }
    if (s == "uitk.focus") { if (v == "0") e->Blur(); else e->Focus(); return num(e->HasFocus() ? 1.0f : 0.0f); }
    if (s == "uitk.on") {   // v = event name, optionally "|trickle"
        std::string name = v;
        bool trickle = false;
        if (size_t bar = name.find('|'); bar != std::string::npos) { trickle = name.substr(bar + 1) == "trickle"; name.resize(bar); }
        for (int i = 0; i < (int)EventType::Count; ++i)
            if (name == kEventNames[i]) { HookEvent(*e, (EventType)i, trickle); return num(1); }
        return num(0);
    }
    if (s == "uitk.clone") {   // CloneTree of a UXML path into e
        auto a = VisualTreeAsset::Load(v);
        if (a) a->CloneTree(e);
        return num(a ? 1.0f : 0.0f);
    }
    if (s == "uitk.styleSheet") {   // "+path" / "-path"
        if (v.size() < 2) return num(0);
        auto sh = LoadStyleSheet(v.substr(1));
        if (!sh) return num(0);
        if (v[0] == '+') e->AddStyleSheet(sh);
        else e->RemoveStyleSheet(sh);
        return num(1);
    }
    if (s == "uitk.listView") {   // enables script-driven rows (makeItem / bindItem in C#)
        auto* lv = dynamic_cast<ListView*>(e);
        if (!lv) return num(0);
        uint32_t h = lv->Handle();
        lv->makeItem = [h]() -> std::unique_ptr<VisualElement> {
            Json r = Engine::Get().Scripts().Call({{"cmd", "uitkMakeItem"}, {"h", h}});
            uint32_t item = r.is_object() ? r.value("e", 0u) : 0u;
            auto it = Orphans().find(item);
            if (it == Orphans().end()) return std::make_unique<Label>();
            auto owned = std::move(it->second);
            Orphans().erase(it);
            return owned;
        };
        lv->bindItem = [h](VisualElement* item, int index) {
            Engine::Get().Scripts().Call({{"cmd", "uitkBindItem"}, {"h", h}, {"e", item->Handle()}, {"i", index}});
        };
        lv->onSelectionChanged = [h](const std::vector<int>& sel) {
            Engine::Get().Scripts().Call({{"cmd", "uitkSelection"}, {"h", h}, {"sel", sel}, {"chosen", false}});
        };
        lv->onItemsChosen = [h](const std::vector<int>& sel) {
            Engine::Get().Scripts().Call({{"cmd", "uitkSelection"}, {"h", h}, {"sel", sel}, {"chosen", true}});
        };
        lv->Rebuild();
        return num(1);
    }
    if (s == "uitk.get") {
        const std::string& p = v;
        if (p == "name") return json(e->name);
        if (p == "text") { auto* t = dynamic_cast<TextElement*>(e); return json(t ? Json(t->Text()) : Json()); }
        if (p == "tooltip") return json(e->tooltip);
        if (p == "classes") return json(e->Classes());
        if (p == "enabledSelf") return json(e->enabledSelf);
        if (p == "enabledInHierarchy") return json(e->EnabledInHierarchy());
        if (p == "focusable") return json(e->focusable);
        if (p == "tabIndex") return json(e->tabIndex);
        if (p == "pickingMode") return json(e->pickingMode == PickingMode::Ignore ? 1 : 0);
        if (p == "bindingPath") return json(e->bindingPath);
        if (p == "viewDataKey") return json(e->viewDataKey);
        if (p == "value") return json(e->GetValueJson());
        if (p == "layout") return json(RectJson(e->Layout()));
        if (p == "worldBound") return json(RectJson(e->WorldBound()));
        if (p == "contentRect") return json(RectJson(e->ContentRect()));
        if (p == "inlineStyle") return json(e->InlineStyleText());
        if (p == "focused") return json(e->HasFocus());
        if (p.rfind("resolved.", 0) == 0) return json(ResolvedStyle(*e, p.substr(9)));
        if (p == "label") { auto* f = dynamic_cast<BaseField*>(e); return json(f ? Json(f->GetLabel()) : Json()); }
        if (auto* d = dynamic_cast<DropdownField*>(e)) {
            if (p == "choices") return json(d->choices);
            if (p == "index") return json(d->Index());
        }
        if (auto* sl = dynamic_cast<Slider*>(e)) {
            if (p == "lowValue") return json(sl->lowValue);
            if (p == "highValue") return json(sl->highValue);
        }
        if (auto* pb = dynamic_cast<ProgressBar*>(e)) {
            if (p == "lowValue") return json(pb->lowValue);
            if (p == "highValue") return json(pb->highValue);
            if (p == "title") return json(pb->title->Text());
        }
        if (auto* lv = dynamic_cast<ListView*>(e)) {
            if (p == "selection") return json(lv->SelectedIndices());
            if (p == "itemCount") return json(lv->itemCount);
        }
        if (auto* sv = dynamic_cast<ScrollView*>(e)) {
            if (p == "scrollOffset") return json(Json::array({sv->ScrollOffset().x, sv->ScrollOffset().y}));
        }
        if (auto* tf = dynamic_cast<TextField*>(e)) {
            if (p == "multiline") return json(tf->input->multiline);
            if (p == "password") return json(tf->input->password);
        }
        return json(Json());
    }
    if (s == "uitk.set") {   // v = {"k": property, "v": value}
        Json q = Json::parse(v, nullptr, false);
        if (!q.is_object()) return num(0);
        std::string p = q.value("k", "");
        const Json& val = q.contains("v") ? q["v"] : Json();
        auto str = [&]() { return val.is_string() ? val.get<std::string>() : val.dump(); };
        if (p == "name") { e->name = str(); e->MarkDirtyStyle(); }
        else if (p == "text") { if (auto* t = dynamic_cast<TextElement*>(e)) t->SetText(str()); else e->SetAttribute("text", str()); }
        else if (p == "tooltip") e->tooltip = str();
        else if (p == "enabled") e->SetEnabled(val.is_boolean() && val.get<bool>());
        else if (p == "focusable") e->focusable = val.is_boolean() && val.get<bool>();
        else if (p == "tabIndex") e->tabIndex = val.is_number() ? val.get<int>() : 0;
        else if (p == "pickingMode") e->pickingMode = val.is_number() && val.get<int>() == 1 ? PickingMode::Ignore : PickingMode::Position;
        else if (p == "bindingPath") e->bindingPath = str();
        else if (p == "viewDataKey") e->viewDataKey = str();
        else if (p == "value") e->SetValueJson(val, true);
        else if (p == "valueNoNotify") e->SetValueJson(val, false);
        else if (p == "inlineStyle") e->SetInlineStyle(str());
        else if (p.rfind("style.", 0) == 0) e->SetStyle(p.substr(6), str());
        else if (p == "label") { if (auto* f = dynamic_cast<BaseField*>(e)) f->SetLabel(str()); }
        else if (p == "itemCount") { if (auto* lv = dynamic_cast<ListView*>(e)) lv->SetItemCount(val.get<int>()); }
        else if (p == "refreshItems") { if (auto* lv = dynamic_cast<ListView*>(e)) lv->RefreshItems(); }
        else if (p == "rebuild") { if (auto* lv = dynamic_cast<ListView*>(e)) lv->Rebuild(); }
        else if (p == "selection") {
            if (auto* lv = dynamic_cast<ListView*>(e); lv && val.is_array()) lv->SetSelection(val.get<std::vector<int>>(), true);
        } else if (p == "scrollToItem") {
            if (auto* lv = dynamic_cast<ListView*>(e)) lv->ScrollToItem(val.get<int>());
        } else if (p == "scrollOffset") {
            if (auto* sv = dynamic_cast<ScrollView*>(e); sv && val.is_array()) sv->SetScrollOffset({val[0].get<float>(), val[1].get<float>()});
        } else if (p == "choices") {
            if (auto* d = dynamic_cast<DropdownField*>(e)) { d->choices = val.get<std::vector<std::string>>(); d->SetIndex(d->Index(), false); }
            else if (auto* r = dynamic_cast<RadioButtonGroup*>(e)) r->SetChoices(val.get<std::vector<std::string>>());
        } else if (p == "index") {
            if (auto* d = dynamic_cast<DropdownField*>(e)) d->SetIndex(val.get<int>());
        } else if (p == "title") {
            if (auto* pb = dynamic_cast<ProgressBar*>(e)) pb->SetTitle(str());
        } else if (!e->SetAttribute(p, str())) return num(0);   // any UXML attribute (low-value, multiline, ...)
        return num(1);
    }
    return 0;
}

}  // namespace prism
