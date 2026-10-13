// Inspector for .inputactions assets (FR-INP-01): action maps, actions, bindings, composites, control schemes.
#include "EditorApp.h"
#include "EditorUtil.h"

namespace prism::editor {

namespace {

// Control paths offered by the binding picker (same names as the runtime's InputControls).
const std::vector<std::string>& ControlPaths() {
    static std::vector<std::string> paths = [] {
        std::vector<std::string> p;
        for (const char* k : {"space", "enter", "escape", "tab", "backspace", "leftShift", "leftCtrl", "leftAlt", "upArrow", "downArrow",
                              "leftArrow", "rightArrow"})
            p.push_back(std::string("<Keyboard>/") + k);
        for (char c = 'a'; c <= 'z'; ++c) p.push_back(std::string("<Keyboard>/") + c);
        for (int d = 0; d <= 9; ++d) p.push_back("<Keyboard>/" + std::to_string(d));
        for (int f = 1; f <= 12; ++f) p.push_back("<Keyboard>/f" + std::to_string(f));
        for (const char* m : {"leftButton", "rightButton", "middleButton", "position", "delta", "scroll"}) p.push_back(std::string("<Mouse>/") + m);
        for (const char* g : {"buttonSouth", "buttonEast", "buttonWest", "buttonNorth", "leftShoulder", "rightShoulder", "leftTrigger",
                              "rightTrigger", "start", "select", "leftStick", "rightStick", "leftStick/x", "leftStick/y", "rightStick/x",
                              "rightStick/y", "leftStickPress", "rightStickPress", "dpad", "dpad/up", "dpad/down", "dpad/left", "dpad/right"})
            p.push_back(std::string("<Gamepad>/") + g);
        return p;
    }();
    return paths;
}

Json Binding(const std::string& action, const std::string& path, const std::string& groups = {}) {
    Json b = Json::object({{"action", action}, {"path", path}});
    if (!groups.empty()) b["groups"] = groups;
    return b;
}

void AddComposite(Json& bindings, const std::string& action, const std::string& kind) {
    Json c = Binding(action, kind);
    c["isComposite"] = true;
    bindings.push_back(c);
    auto part = [&](const char* name, const char* path) {
        Json p = Binding(action, path, "Keyboard");
        p["name"] = name;
        p["isPartOfComposite"] = true;
        bindings.push_back(p);
    };
    if (kind == "2DVector") { part("up", "<Keyboard>/w"); part("down", "<Keyboard>/s"); part("left", "<Keyboard>/a"); part("right", "<Keyboard>/d"); }
    else if (kind == "1DAxis") { part("negative", "<Keyboard>/a"); part("positive", "<Keyboard>/d"); }
    else { part("modifier", "<Keyboard>/leftCtrl"); part("button", "<Keyboard>/s"); }
}

}  // namespace

std::string EditorApp::CreateInputActionsAsset(const std::string& folder) {
    AssetDatabase& db = AssetDatabase::Get();
    std::string rel = db.UniquePath(folder, "PlayerControls", ".inputactions");
    Json bindings = Json::array();
    AddComposite(bindings, "Move", "2DVector");
    bindings.push_back(Binding("Move", "<Gamepad>/leftStick", "Gamepad"));
    bindings.back()["processors"] = "stickDeadzone";
    bindings.push_back(Binding("Look", "<Mouse>/delta", "Keyboard"));
    bindings.push_back(Binding("Look", "<Gamepad>/rightStick", "Gamepad"));
    bindings.push_back(Binding("Jump", "<Keyboard>/space", "Keyboard"));
    bindings.push_back(Binding("Jump", "<Gamepad>/buttonSouth", "Gamepad"));
    bindings.push_back(Binding("Fire", "<Mouse>/leftButton", "Keyboard"));
    bindings.push_back(Binding("Fire", "<Gamepad>/rightTrigger", "Gamepad"));
    Json actions = Json::array({Json::object({{"name", "Move"}, {"type", "Value"}, {"expectedControlType", "Vector2"}}),
                                Json::object({{"name", "Look"}, {"type", "Value"}, {"expectedControlType", "Vector2"}}),
                                Json::object({{"name", "Jump"}, {"type", "Button"}}), Json::object({{"name", "Fire"}, {"type", "Button"}})});
    Json doc = Json::object({{"name", fs::path(rel).stem().string()},
                             {"maps", Json::array({Json::object({{"name", "Player"}, {"actions", actions}, {"bindings", bindings}})})},
                             {"controlSchemes", Json::array({Json::object({{"name", "Keyboard"}, {"devices", Json::array({"Keyboard", "Mouse"})}}),
                                                             Json::object({{"name", "Gamepad"}, {"devices", Json::array({"Gamepad"})}})})}});
    WriteTextFile(db.AbsolutePath(rel), doc.dump(2) + "\n");
    db.Refresh();
    return rel;
}

void EditorApp::DrawInputActionsInspector(const std::string& path) {
    AssetDatabase& db = AssetDatabase::Get();
    if (inputActionsPath_ != path) {
        inputActionsPath_ = path;
        std::string text;
        inputActions_ = ReadTextFile(db.AbsolutePath(path), text) ? Json::parse(text, nullptr, false) : Json::object();
        if (!inputActions_.is_object()) inputActions_ = Json::object();
        if (!inputActions_.contains("maps")) inputActions_["maps"] = Json::array();
        if (!inputActions_.contains("controlSchemes")) inputActions_["controlSchemes"] = Json::array();
        inputMap_ = 0;
        inputAction_ = 0;
    }
    Json& doc = inputActions_;
    Json& maps = doc["maps"];
    bool changed = false;
    ImGui::TextDisabled("Scripts: InputActionAsset.Load(\"%s\")", path.c_str());

    // ---- maps ----
    ImGui::SeparatorText("Action Maps");
    for (int i = 0; i < (int)maps.size(); ++i) {
        ImGui::PushID(i);
        if (i) ImGui::SameLine();
        if (ImGui::Selectable(maps[(size_t)i].value("name", std::string("Map")).c_str(), inputMap_ == i, 0,
                              ImVec2(ImGui::CalcTextSize(maps[(size_t)i].value("name", std::string("Map")).c_str()).x + 8, 0))) {
            inputMap_ = i;
            inputAction_ = 0;
        }
        ImGui::PopID();
    }
    ImGui::SameLine();
    if (ImGui::SmallButton("+##map")) {
        maps.push_back(Json::object({{"name", "Map" + std::to_string(maps.size() + 1)}, {"actions", Json::array()}, {"bindings", Json::array()}}));
        inputMap_ = (int)maps.size() - 1;
        changed = true;
    }
    if (inputMap_ >= (int)maps.size()) inputMap_ = (int)maps.size() - 1;
    if (inputMap_ >= 0) {
        Json& map = maps[(size_t)inputMap_];
        std::string mapName = map.value("name", std::string());
        BeginField("Map Name");
        if (InputString("##mapname", mapName)) { map["name"] = mapName; changed = true; }
        if (ImGui::SmallButton("Delete Map")) { maps.erase((size_t)inputMap_); inputMap_ = 0; changed = true; }
        else {
            Json& actions = map["actions"];
            Json& bindings = map["bindings"];
            // ---- actions ----
            ImGui::SeparatorText("Actions");
            for (int a = 0; a < (int)actions.size(); ++a) {
                ImGui::PushID(1000 + a);
                if (ImGui::Selectable(actions[(size_t)a].value("name", std::string()).c_str(), inputAction_ == a)) inputAction_ = a;
                ImGui::PopID();
            }
            if (ImGui::SmallButton("+ Action")) {
                actions.push_back(Json::object({{"name", "Action" + std::to_string(actions.size() + 1)}, {"type", "Button"}}));
                inputAction_ = (int)actions.size() - 1;
                changed = true;
            }
            if (inputAction_ >= 0 && inputAction_ < (int)actions.size()) {
                Json& act = actions[(size_t)inputAction_];
                std::string oldName = act.value("name", std::string()), name = oldName;
                ImGui::SeparatorText(("Action: " + oldName).c_str());
                BeginField("Name");
                if (InputString("##an", name) && !name.empty()) {
                    act["name"] = name;
                    for (auto& b : bindings) if (b.value("action", std::string()) == oldName) b["action"] = name;
                    changed = true;
                }
                static const char* kTypes[] = {"Value", "Button", "PassThrough"};
                static const char* kControls[] = {"Button", "Axis", "Vector2"};
                std::string t = act.value("type", std::string("Button")), ct = act.value("expectedControlType", std::string("Button"));
                int ti = t == "Value" ? 0 : t == "PassThrough" ? 2 : 1, ci = ct == "Axis" ? 1 : ct == "Vector2" ? 2 : 0;
                BeginField("Action Type");
                if (ImGui::Combo("##at", &ti, kTypes, 3)) { act["type"] = kTypes[ti]; changed = true; }
                BeginField("Control Type");
                if (ImGui::Combo("##ct", &ci, kControls, 3)) { act["expectedControlType"] = kControls[ci]; changed = true; }
                std::string inter = act.value("interactions", std::string()), proc = act.value("processors", std::string());
                BeginField("Interactions");
                if (InputString("##ai", inter)) { act["interactions"] = inter; changed = true; }
                if (ImGui::IsItemHovered()) ImGui::SetTooltip("press | hold(duration=0.4) | tap(duration=0.2)");
                BeginField("Processors");
                if (InputString("##ap", proc)) { act["processors"] = proc; changed = true; }
                if (ImGui::IsItemHovered()) ImGui::SetTooltip("invert; scale(factor=2); normalize; clamp(min=0,max=1); stickDeadzone; axisDeadzone");

                // ---- bindings of the action ----
                ImGui::SeparatorText("Bindings");
                int removeAt = -1;
                for (size_t bi = 0; bi < bindings.size(); ++bi) {
                    Json& b = bindings[bi];
                    if (b.value("action", std::string()) != name) continue;
                    ImGui::PushID(2000 + (int)bi);
                    bool part = b.value("isPartOfComposite", false), composite = b.value("isComposite", false);
                    if (part) ImGui::Indent(18);
                    if (ImGui::SmallButton("x")) removeAt = (int)bi;
                    ImGui::SameLine();
                    if (composite) {
                        ImGui::Text("%s (composite)", b.value("path", std::string()).c_str());
                    } else {
                        if (part) { ImGui::TextUnformatted(b.value("name", std::string()).c_str()); ImGui::SameLine(110); }
                        std::string p = b.value("path", std::string());
                        ImGui::SetNextItemWidth(170);
                        if (ImGui::BeginCombo("##path", p.c_str())) {
                            for (auto& c : ControlPaths())
                                if (ImGui::Selectable(c.c_str(), c == p)) { b["path"] = c; changed = true; }
                            ImGui::EndCombo();
                        }
                        ImGui::SameLine();
                        std::string groups = b.value("groups", std::string());
                        ImGui::SetNextItemWidth(80);
                        if (InputString("##groups", groups)) { b["groups"] = groups; changed = true; }
                        if (ImGui::IsItemHovered()) ImGui::SetTooltip("Control schemes (';'-separated)");
                        std::string bp = b.value("processors", std::string());
                        ImGui::SameLine();
                        ImGui::SetNextItemWidth(-FLT_MIN);
                        if (InputString("##bp", bp)) { b["processors"] = bp; changed = true; }
                        if (ImGui::IsItemHovered()) ImGui::SetTooltip("Processors of this binding");
                    }
                    if (part) ImGui::Unindent(18);
                    ImGui::PopID();
                }
                if (removeAt >= 0) {
                    // Removing a composite removes its parts.
                    size_t end = (size_t)removeAt + 1;
                    if (bindings[(size_t)removeAt].value("isComposite", false))
                        while (end < bindings.size() && bindings[end].value("isPartOfComposite", false)) ++end;
                    bindings.erase(bindings.begin() + removeAt, bindings.begin() + (ptrdiff_t)end);
                    changed = true;
                }
                if (ImGui::SmallButton("+ Binding")) { bindings.push_back(Binding(name, "<Keyboard>/space")); changed = true; }
                ImGui::SameLine();
                if (ImGui::BeginCombo("##addcomp", "+ Composite", ImGuiComboFlags_NoArrowButton)) {
                    for (const char* k : {"2DVector", "1DAxis", "ButtonWithOneModifier"})
                        if (ImGui::Selectable(k)) { AddComposite(bindings, name, k); changed = true; }
                    ImGui::EndCombo();
                }
                if (ImGui::SmallButton("Delete Action")) {
                    bindings.erase(std::remove_if(bindings.begin(), bindings.end(), [&](const Json& b) { return b.value("action", std::string()) == name; }),
                                   bindings.end());
                    actions.erase((size_t)inputAction_);
                    inputAction_ = 0;
                    changed = true;
                }
            }
        }
    }

    // ---- control schemes ----
    ImGui::SeparatorText("Control Schemes");
    Json& schemes = doc["controlSchemes"];
    int removeScheme = -1;
    for (size_t si = 0; si < schemes.size(); ++si) {
        ImGui::PushID(3000 + (int)si);
        if (ImGui::SmallButton("x")) removeScheme = (int)si;
        ImGui::SameLine();
        std::string n = schemes[si].value("name", std::string());
        ImGui::SetNextItemWidth(110);
        if (InputString("##sn", n)) { schemes[si]["name"] = n; changed = true; }
        ImGui::SameLine();
        for (const char* dev : {"Keyboard", "Mouse", "Gamepad"}) {
            Json& devs = schemes[si]["devices"];
            if (!devs.is_array()) devs = Json::array();
            bool on = std::find(devs.begin(), devs.end(), Json(dev)) != devs.end();
            ImGui::SameLine();
            if (ImGui::Checkbox(dev, &on)) {
                if (on) devs.push_back(dev);
                else devs.erase(std::remove(devs.begin(), devs.end(), Json(dev)), devs.end());
                changed = true;
            }
        }
        ImGui::PopID();
    }
    if (removeScheme >= 0) { schemes.erase((size_t)removeScheme); changed = true; }
    if (ImGui::SmallButton("+ Scheme")) { schemes.push_back(Json::object({{"name", "Scheme"}, {"devices", Json::array()}})); changed = true; }

    if (changed) WriteTextFile(db.AbsolutePath(path), doc.dump(2) + "\n");
}

}  // namespace prism::editor
