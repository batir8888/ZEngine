// Prism Engine editor — settings windows built with UI Toolkit: Preferences, Project Settings, Lighting,
// Navigation and Physics Debugger; plus the shared helpers for toolkit editor windows (asset / object fields).
#include "EditorApp.h"
#include "UIToolkitHost.h"
#include "ScriptIde.h"
#include "prism/Navigation.h"

namespace prism::editor {

using namespace uitk;

void ApplyStyle(int theme);                                   // EditorApp.cpp
std::shared_ptr<NavMeshData> NavSurfaceData(NavMeshSurface& s);   // NavigationWindow.cpp

namespace {
std::string Join(const std::vector<std::string>& v) {
    std::string s;
    for (auto& x : v) s += x + '\n';
    return s;
}
ProjectSettings& PS() { return Engine::Get().MutableSettings(); }
SceneSettings& SS() { return Engine::Get().GetScene().settings; }
// A row of: [text field][button] that adds the typed name to a list.
void AddNameRow(UITKForm& f, const std::string& placeholder, const std::string& button, std::function<bool(const std::string&)> add) {
    f.BeginRow();
    auto* t = f.Add<TextField>();
    t->input->placeholder = placeholder;
    t->SetInlineStyle("width: 200px; flex-grow: 0");
    auto commit = [t, add] {
        if (!t->Value().empty() && add(t->Value())) t->SetValue("", false);
    };
    t->input->onCommit = commit;
    f.Btn(button, commit, "ed-mini");
    f.End();
}
}  // namespace

// ------------------------------------------------------------------ helpers
bool EditorApp::ToolkitWindow(const char* name, const std::function<void(UITKForm&)>& build, const char* uss, float height, float width) {
    auto& w = uitkWindows_[name];
    if (!w) w = std::make_unique<UITKWindow>();
    w->Draw(renderer_, name, build, uss, height, width);
    return true;
}

// [SettingsProvider] pages from scripts: a section per page whose guiHandler builds UI Toolkit elements.
void EditorApp::ScriptSettingsUI(UITKForm& f, int scope) {
    f.Rebuilding([this, scope] {
        RefreshScriptExtras();
        std::string k = std::to_string(scriptExtrasGen_);
        if (scriptSettings_.is_array())
            for (auto& p : scriptSettings_) if (p.value("scope", 1) == scope) k += "|" + p.value("label", std::string());
        return k;
    }, [this, scope](UITKForm& b) {
        if (!scriptSettings_.is_array()) return;
        for (auto& p : scriptSettings_) {
            if (p.value("scope", 1) != scope) continue;
            int index = p.value("index", 0);
            b.BeginSection(p.value("label", std::string("Settings")), false);
            b.Add<ImmediateGui>([this, index](ImmediateGui* self) {
                RunToolkitGui(self, [this, index] {
                    BeginScriptGuiPass();
                    Engine::Get().Scripts().Call(Json::object({{"cmd", "settingsGUI"}, {"index", index}, {"search", ""}}));
                    EndScriptGuiPass();
                });
            });
            b.End();
        }
    });
}

bool EditorApp::ToolkitPanel(const char* name, const std::function<void(UITKForm&)>& build, const char* uss, float height, float width) {
    auto& w = uitkWindows_[name];
    if (!w) w = std::make_unique<UITKWindow>();
    w->Draw(renderer_, name, build, uss, height, width);
    return true;
}

ObjectField* EditorApp::AssetField(UITKForm& f, const std::string& label, std::function<std::string()> get,
                                   std::function<void(const std::string&)> set, const std::string& assetType) {
    auto* of = f.Add<ObjectField>();
    of->SetLabel(label);
    AssetType want = AssetTypeForPicker(assetType);
    std::string type = assetType;
    of->describe = [this](const Json& v) {
        if (!v.is_string() || v.get<std::string>().empty()) return std::string();
        return AssetDisplayName(v.get<std::string>());
    };
    of->choices = [want, type] {
        std::vector<std::pair<std::string, Json>> out;
        std::vector<std::string> builtins = type == "Mesh" ? AssetDatabase::BuiltinMeshes() : type == "Material" ? AssetDatabase::BuiltinMaterials()
                                          : type == "Texture" ? AssetDatabase::BuiltinTextures() : std::vector<std::string>{};
        for (auto& b : builtins) out.push_back({b + " (builtin)", "builtin:" + b});
        for (auto& r : AssetDatabase::Get().All())
            if (r.type == want && !r.isFolder) out.push_back({fs::path(r.path).stem().string(), r.guid.ToString()});
        return out;
    };
    of->acceptDrop = [want](const Json& payload) -> Json {
        if (payload.value("type", "") != "asset") return Json();
        const AssetRecord* r = AssetDatabase::Get().FindByPath(payload.value("path", ""));
        return r && r->type == want ? Json(r->guid.ToString()) : Json();
    };
    of->ping = [this](const Json& v) {
        if (!v.is_string()) return;
        std::string p = AssetDatabase::Get().PathFromRef(v.get<std::string>());
        if (!p.empty()) PingAsset(p);
    };
    auto value = [get] { std::string s = get(); return s.empty() ? Json() : Json(s); };
    of->SetValueJson(value(), false);
    of->RegisterCallback(EventType::Change, [of, set](Event& e) {
        if (e.target != of) return;
        Json v = of->GetValueJson();
        set(v.is_string() ? v.get<std::string>() : std::string());
    });
    f.OnSync([of, value] {
        Json v = value();
        if (v != of->GetValueJson()) of->SetValueJson(v, false);
        else of->Refresh();
    });
    return of;
}

ObjectField* EditorApp::SceneObjectField(UITKForm& f, const std::string& label, std::function<ObjectId()> get, std::function<void(ObjectId)> set) {
    auto* of = f.Add<ObjectField>();
    of->SetLabel(label);
    of->describe = [](const Json& v) {
        ObjectId id = v.is_number() ? v.get<ObjectId>() : 0;
        GameObject* g = id ? Engine::Get().GetScene().Find(id) : nullptr;
        return g ? g->name : std::string();
    };
    of->choices = [] {
        std::vector<std::pair<std::string, Json>> out;
        for (GameObject* g : Engine::Get().GetScene().Objects()) out.push_back({g->name, g->id});
        return out;
    };
    of->acceptDrop = [](const Json& payload) -> Json {
        if (payload.value("type", "") != "gameObject") return Json();
        return payload.value("id", 0u);
    };
    of->ping = [this](const Json& v) { if (v.is_number()) PingObject(v.get<ObjectId>()); };
    auto value = [get] { ObjectId id = get(); return id ? Json(id) : Json(); };
    of->SetValueJson(value(), false);
    of->RegisterCallback(EventType::Change, [of, set](Event& e) {
        if (e.target != of) return;
        Json v = of->GetValueJson();
        set(v.is_number() ? v.get<ObjectId>() : 0);
    });
    f.OnSync([of, value] {
        Json v = value();
        if (v != of->GetValueJson()) of->SetValueJson(v, false);
        else of->Refresh();
    });
    return of;
}

// ------------------------------------------------------------------ Preferences
void EditorApp::BuildPreferencesUI(UITKForm& f) {
    auto save = [this] { SavePreferences(); };
    f.BeginScroll();
    f.BeginSection("General");
    f.ChoiceAt("Editor theme", {"Dark", "Light"}, [this]() -> int& { return prefs_.theme; }, [this] { ApplyStyle(prefs_.theme); SavePreferences(); });
    f.Bool("Auto refresh", prefs_.autoRefresh, save);
    f.Tip("Pick up changed assets and scripts automatically.\nOff: use Assets > Refresh.");
    f.Choice("Script changes while playing", {"Recompile after finished playing", "Recompile and continue playing", "Stop playing and recompile"},
             prefs_.scriptChangesWhilePlaying, save);
    f.Tip("Continue playing: running scripts switch to the new code and keep their serialized fields\n"
          "(OnDisable / OnEnable are called; coroutines and non-serialized state are lost).");
    f.End();

    // Display: the interface scale and the FPS lock apply immediately and are stored per user.
    f.BeginSection("Display");
    static const float kScales[] = {0.75f, 0.9f, 1.0f, 1.1f, 1.25f, 1.5f, 1.75f, 2.0f};
    f.Choice("UI scale", [] {
                 std::vector<std::string> names;
                 for (float s : kScales) names.push_back(std::to_string((int)std::lround(s * 100)) + "%");
                 return names;
             },
             [this] {
                 int best = 0;
                 for (int i = 1; i < (int)std::size(kScales); ++i)
                     if (std::fabs(kScales[i] - prefs_.uiScale) < std::fabs(kScales[best] - prefs_.uiScale)) best = i;
                 return best;
             },
             [this](int i) {
                 prefs_.uiScale = kScales[std::clamp(i, 0, (int)std::size(kScales) - 1)];
                 SavePreferences();
             });
    f.Tip("Scales the whole editor interface (text, panels, menus). 3D views keep their sharpness.");
    static const int kLimits[] = {0, 30, 60, 90, 120, 144, 165, 240, -1};
    f.Choice("Frame rate limit", [] {
                 std::vector<std::string> names;
                 for (int l : kLimits) names.push_back(l == 0 ? "VSync" : l < 0 ? "Unlimited" : std::to_string(l) + " FPS");
                 return names;
             },
             [this] {
                 int best = 0;
                 for (int i = 0; i < (int)std::size(kLimits); ++i) {
                     if (kLimits[i] == prefs_.frameLimit) return i;
                     if (kLimits[i] > 0 && prefs_.frameLimit > 0 &&
                         std::abs(kLimits[i] - prefs_.frameLimit) < std::abs(kLimits[best] - prefs_.frameLimit)) best = i;
                 }
                 return best;
             },
             [this](int i) {
                 prefs_.frameLimit = kLimits[std::clamp(i, 0, (int)std::size(kLimits) - 1)];
                 SavePreferences();
             });
    f.Tip("VSync: one frame per monitor refresh.\n"
          "A number caps the editor at that many frames per second (VSync off).\n"
          "Unlimited renders as fast as possible and keeps a CPU core busy.");
    f.End();
    ScriptSettingsUI(f, 0);   // [SettingsProvider] pages with SettingsScope.User
    f.End();
}

// ------------------------------------------------------------------ Project Settings
void EditorApp::BuildProjectSettingsUI(UITKForm& f) {
    f.BeginScroll();
    // Player
    f.BeginSection("Player");
    f.TextAt("Product name", [] () -> std::string& { return PS().productName; });
    f.TextAt("Company name", [] () -> std::string& { return PS().companyName; });
    f.TextAt("Version", [] () -> std::string& { return PS().version; });
    f.Choice("Script solution", [] { return std::vector<std::string>{"Auto", ".sln", ".slnx"}; },
             [] { return (int)ParseSolutionFormat(PS().scriptSolution); },
             [](int i) { PS().scriptSolution = SolutionFormatName((SolutionFormat)i); });
    f.Tip("Solution file used to open scripts in Visual Studio / Rider.\nAuto picks .slnx when the installed Visual Studio supports it.");
    f.TextAt("Scripting defines", [] () -> std::string& { return PS().scriptingDefines; });
    f.Tip("Preprocessor symbols for all scripts, separated by ';'.\nScripts are recompiled when this changes.");
    auto scenes = [] {
        std::vector<std::string> out;
        for (auto& r : AssetDatabase::Get().All()) if (r.type == AssetType::Scene) out.push_back(r.path);
        return out;
    };
    f.Choice("Start scene", scenes, [scenes] {
        auto s = scenes();
        auto it = std::find(s.begin(), s.end(), PS().startScene);
        return it == s.end() ? -1 : (int)(it - s.begin());
    }, [scenes](int i) {
        auto s = scenes();
        if (i >= 0 && i < (int)s.size()) PS().startScene = s[(size_t)i];
    });
    f.End();

    // Audio
    f.BeginSection("Audio", false);
    auto mixers = [] {
        std::vector<std::pair<std::string, std::string>> out{{"None (Master only)", ""}};
        for (auto& r : AssetDatabase::Get().All()) if (r.type == AssetType::AudioMixer) out.push_back({r.path, r.guid.ToString()});
        return out;
    };
    f.Choice("Mixer", [mixers] {
        std::vector<std::string> n;
        for (auto& m : mixers()) n.push_back(m.first);
        return n;
    }, [mixers] {
        auto m = mixers();
        for (size_t i = 0; i < m.size(); ++i) if (m[i].second == PS().audioMixer) return (int)i;
        return 0;
    }, [mixers](int i) {
        auto m = mixers();
        if (i >= 0 && i < (int)m.size()) PS().audioMixer = m[(size_t)i].second;
    });
    f.RangeIntAt("Max real voices", [] () -> int& { return PS().maxRealVoices; }, 1, 128);
    f.Tip("Sources beyond this count keep playing silently (lowest priority first).");
    f.End();

    // Editor
    f.BeginSection("Editor");
    f.BoolAt("Reset script statics on Play", [] () -> bool& { return PS().reloadScriptsOnPlay; });
    f.Tip("Reload script assemblies when entering Play mode, so static fields start fresh.\n"
          "Turn off for faster entering of Play mode (statics then keep their values between sessions).");
    f.End();

    // Tags
    Foldout* tags = f.BeginSection("Tags", false);
    f.Note("Built-in: Untagged, Respawn, Finish, EditorOnly (removed from builds), MainCamera, Player, GameController");
    f.Rebuilding([] { return Join(PS().tags); }, [](UITKForm& b) {
        for (const std::string& tag : PS().tags) {
            b.BeginRow();
            b.Btn("-", [tag] {
                auto& t = PS().tags;
                t.erase(std::remove(t.begin(), t.end(), tag), t.end());
            }, "ed-mini");
            b.Text(tag);
            b.End();
        }
    });
    AddNameRow(f, "New tag", "Add Tag", [](const std::string& n) {
        auto all = PS().AllTags();
        if (std::find(all.begin(), all.end(), n) != all.end()) return false;
        PS().tags.push_back(n);
        return true;
    });
    f.End();

    // Sorting layers
    Foldout* sorting = f.BeginSection("Sorting Layers", false);
    f.Note("Sprites draw layer by layer (later layers on top), then by Order in Layer.");
    f.Rebuilding([] { return Join(PS().sortingLayers); }, [](UITKForm& b) {
        b.Text("Default", "ed-cell--dim");
        auto& layers = PS().sortingLayers;
        for (size_t i = 0; i < layers.size(); ++i) {
            b.BeginRow();
            b.Btn("-", [i] { auto& l = PS().sortingLayers; if (i < l.size()) l.erase(l.begin() + (long)i); }, "ed-mini");
            Button* up = b.Btn("^", [i] { auto& l = PS().sortingLayers; if (i > 0 && i < l.size()) std::swap(l[i], l[i - 1]); }, "ed-mini");
            up->SetEnabled(i > 0);
            b.Text(layers[i]);
            b.End();
        }
    });
    AddNameRow(f, "New sorting layer", "Add Layer", [](const std::string& n) {
        auto all = PS().AllSortingLayers();
        if (std::find(all.begin(), all.end(), n) != all.end()) return false;
        PS().sortingLayers.push_back(n);
        return true;
    });
    f.ChoiceAt("Transparency Sort Mode", {"Default", "Perspective", "Orthographic", "Custom Axis"}, [] () -> int& { return PS().transparencySortMode; });
    f.ShowIf(f.VectorAt("Transparency Sort Axis", 3, [] { return &PS().transparencySortAxis.x; }), [] { return PS().transparencySortMode == 3; });
    f.End();
    f.OnSync([this, tags, sorting] {
        if (settingsSection_.empty()) return;
        tags->SetValue(settingsSection_ == "Tags", false);
        sorting->SetValue(settingsSection_ == "Sorting Layers", false);
        settingsSection_.clear();
    });

    // Script execution order
    f.BeginSection("Script Execution Order", false);
    f.Note("Lower values run first. Unset classes use [DefaultExecutionOrder] (or 0).");
    f.Rebuilding([] { return Join(Engine::Get().Scripts().ScriptTypes()); }, [](UITKForm& b) {
        for (const std::string& type : Engine::Get().Scripts().ScriptTypes()) {
            b.BeginRow();
            auto custom = [type] { return PS().executionOrder.count(type) > 0; };
            auto order = [type] {
                auto it = PS().executionOrder.find(type);
                return it != PS().executionOrder.end() ? it->second : Engine::Get().Scripts().DefaultExecutionOrder(type);
            };
            b.Bool("", custom, [type, order](bool on) {
                if (on) PS().executionOrder[type] = order();
                else PS().executionOrder.erase(type);
            });
            b.Tip("Override the order of this class");
            NumericField* n = b.Number("", true, [order] { return (double)order(); }, [type](double v) {
                if (PS().executionOrder.count(type)) PS().executionOrder[type] = (int)std::lround(v);
            });
            n->SetInlineStyle("width: 90px; flex-grow: 0");
            b.EnableIf(n, custom);
            b.Text(type);
            b.End();
        }
    });
    f.End();

    // Physics & time
    f.BeginSection("Physics & Time");
    f.VectorAt("Gravity", 3, [] { return &PS().gravity.x; });
    f.VectorAt("Gravity 2D", 2, [] { return &PS().gravity2D.x; });
    f.FloatAt("Fixed timestep", [] () -> float& { return PS().fixedTimestep; }, {}, 0.001f, 0.1f)->format = "%.4f";
    f.End();

    // Shadows of the directional light: cascades split the view so near shadows stay sharp in large scenes.
    f.BeginSection("Shadows");
    f.RangeIntAt("Shadow cascades", [] () -> int& { return PS().shadowCascades; }, 1, 4);
    f.FloatAt("Shadow distance", [] () -> float& { return PS().shadowDistance; }, {}, 1.0f, 100000.0f);
    f.End();

    // Layers & collision matrix
    f.BeginSection("Layers & Collision Matrix", false);
    auto* names = f.Add<Foldout>("Layer names");
    names->SetValue(false, false);
    f.Push(names);
    for (int i = 0; i < 32; ++i) f.TextAt("Layer " + std::to_string(i), [i] () -> std::string& { return PS().layerNames[(size_t)i]; });
    f.End();
    f.Rebuilding([] {
        std::string k;
        for (auto& n : PS().layerNames) k += n + '\n';
        return k;
    }, [](UITKForm& b) {
        std::vector<int> named;
        for (int i = 0; i < 32; ++i) if (!PS().layerNames[(size_t)i].empty()) named.push_back(i);
        b.BeginRow("ed-matrix-head");
        b.Text("", "ed-matrix-name");
        for (int j : named) {
            Label* l = b.Text(PS().layerNames[(size_t)j], "ed-matrix-col");
            l->tooltip = PS().layerNames[(size_t)j];
        }
        b.End();
        for (int i : named) {
            b.BeginRow("ed-matrix-row");
            b.Text(PS().layerNames[(size_t)i], "ed-matrix-name");
            for (int j : named) {
                Toggle* t = b.Bool("", [i, j] { return ((PS().collisionMatrix[(size_t)i] >> j) & 1u) != 0; }, [i, j](bool on) {
                    auto& m = PS().collisionMatrix;
                    if (on) { m[(size_t)i] |= 1u << j; m[(size_t)j] |= 1u << i; }
                    else { m[(size_t)i] &= ~(1u << j); m[(size_t)j] &= ~(1u << i); }
                });
                t->AddClass("ed-matrix-cell");
                t->tooltip = PS().layerNames[(size_t)i] + " / " + PS().layerNames[(size_t)j];
            }
            b.End();
        }
    });
    f.End();

    ScriptSettingsUI(f, 1);   // [SettingsProvider] pages with SettingsScope.Project
    f.End();
    f.BeginBox("ed-footer");
    f.Btn("Save", [this] { if (Engine::Get().SaveProjectSettings()) SetStatus("Project settings saved"); });
    f.End();
}

// ------------------------------------------------------------------ Lighting
void EditorApp::BuildLightingUI(UITKForm& f) {
    auto changed = [this] { MarkChanged("Edit Lighting"); };
    f.BeginScroll();
    f.BeginSection("Environment");
    f.ColorAt("Ambient colour", [] { return &SS().ambient.r; }, false, changed);
    f.RangeAt("Ambient intensity", [] () -> float& { return SS().ambientIntensity; }, 0.0f, 3.0f, changed);
    AssetField(f, "Sky panorama", [] { return SS().skyTexture; }, [changed](const std::string& v) { SS().skyTexture = v; changed(); }, "Texture");
    auto gradient = [] { return SS().skyTexture.empty(); };
    f.ShowIf(f.ColorAt("Sky top", [] { return &SS().skyTop.r; }, false, changed), gradient);
    f.ShowIf(f.ColorAt("Sky horizon", [] { return &SS().skyHorizon.r; }, false, changed), gradient);
    f.ShowIf(f.ColorAt("Ground", [] { return &SS().skyGround.r; }, false, changed), gradient);
    f.ShowIf(f.RangeAt("Exposure", [] () -> float& { return SS().skyExposure; }, 0.0f, 4.0f, changed), [gradient] { return !gradient(); });
    f.End();
    f.BeginSection("Fog");
    f.ChoiceAt("Mode", {"Off", "Linear", "Exponential"}, [] () -> int& { return SS().fogMode; }, changed);
    f.ShowIf(f.ColorAt("Fog colour", [] { return &SS().fogColor.r; }, false, changed), [] { return SS().fogMode != 0; });
    f.ShowIf(f.FloatAt("Start", [] () -> float& { return SS().fogStart; }, changed, 0.0f, 10000.0f), [] { return SS().fogMode == 1; });
    f.ShowIf(f.FloatAt("End", [] () -> float& { return SS().fogEnd; }, changed, 0.0f, 10000.0f), [] { return SS().fogMode == 1; });
    NumericField* density = f.FloatAt("Density", [] () -> float& { return SS().fogDensity; }, changed, 0.0f, 1.0f);
    density->format = "%.4f";
    f.ShowIf(density, [] { return SS().fogMode == 2; });
    f.End();
    f.Note("Settings are stored in the scene file.");
    f.End();
}

// ------------------------------------------------------------------ Navigation
void EditorApp::BuildNavigationUI(UITKForm& f) {
    f.BeginToolbar();
    f.Bool("", showNavMesh_)->SetText("Show NavMesh");
    f.Bool("", showNavPaths_)->SetText("Show Agent Paths");
    f.End();
    auto* tabs = f.Add<TabView>();
    tabs->SetInlineStyle("flex-grow: 1");
    f.Push(tabs->AddTab("Surfaces"));
    f.BeginScroll();
    f.Rebuilding([] {
        std::string k;
        for (NavMeshSurface* s : Engine::Get().GetScene().FindAll<NavMeshSurface>()) k += std::to_string(s->gameObject->id) + ",";
        return k;
    }, [this](UITKForm& b) {
        auto surfaces = Engine::Get().GetScene().FindAll<NavMeshSurface>();
        if (surfaces.empty()) {
            b.Note("No NavMeshSurface in the scene. Add one (Add Component > NavMeshSurface) to the floor or to an empty object; "
                   "it bakes everything below it, inside its volume or in the whole scene.");
            b.BeginRow();
            b.Btn("Create Surface", [this] {
                Scene& scene = Engine::Get().GetScene();
                GameObject* go = scene.Create("NavMesh Surface");
                auto* s = static_cast<NavMeshSurface*>(go->AddComponent("NavMeshSurface"));
                s->useGeometry = 0;
                Select(go->id);
                MarkChanged("Create NavMesh Surface");
            });
            b.End();
            return;
        }
        for (NavMeshSurface* s : surfaces) {
            ObjectId id = s->gameObject->id;
            auto find = [id]() -> NavMeshSurface* {
                GameObject* g = Engine::Get().GetScene().Find(id);
                return g ? g->GetComponent<NavMeshSurface>() : nullptr;
            };
            b.BeginRow();
            b.Text(s->gameObject->name, "ed-cell")->SetInlineStyle("width: 180px");
            b.Dyn([this, find] {
                NavMeshSurface* sf = find();
                auto d = sf ? NavSurfaceData(*sf) : nullptr;
                return d ? std::to_string(d->spans.size()) + " cells" : std::string("not baked");
            }, "ed-cell ed-cell--dim ed-cell--grow");
            b.Btn("Bake", [this, find] { if (NavMeshSurface* sf = find()) BakeNavSurface(*sf); }, "ed-mini");
            b.Btn("Select", [this, id] { Select(id); }, "ed-mini");
            b.End();
        }
        b.BeginRow();
        b.Btn("Bake All", [this] { for (NavMeshSurface* s : Engine::Get().GetScene().FindAll<NavMeshSurface>()) BakeNavSurface(*s); });
        b.Btn("Clear All", [this] { for (NavMeshSurface* s : Engine::Get().GetScene().FindAll<NavMeshSurface>()) ClearNavSurface(*s); });
        b.End();
    });
    f.ShowIf(f.Dyn([this] { return navReport_; }, "ed-note"), [this] { return !navReport_.empty(); });
    f.End();
    f.End();

    f.Push(tabs->AddTab("Areas"));
    f.BeginScroll();
    f.Note("Cost multiplies the distance walked through an area. 0-2 are built in.");
    f.Rebuilding([] { return std::to_string(PS().navAreas.size()); }, [](UITKForm& b) {
        for (size_t i = 0; i < PS().navAreas.size(); ++i) {
            b.BeginRow();
            b.Text(std::to_string(i), "ed-cell ed-cell--dim")->SetInlineStyle("width: 28px");
            TextField* name = b.TextAt("", [i] () -> std::string& { return PS().navAreas[i].name; });
            name->SetInlineStyle("width: 180px; flex-grow: 0");
            name->SetEnabled(i >= 3);
            NumericField* cost = b.FloatAt("", [i] () -> float& { return PS().navAreas[i].cost; }, {}, 0.01f, 1000.0f);
            cost->SetInlineStyle("width: 90px; flex-grow: 0");
            cost->SetEnabled(i != (size_t)kNavAreaNotWalkable);
            if (i >= 3) b.Btn("-", [i] { auto& a = PS().navAreas; if (i < a.size()) a.erase(a.begin() + (long)i); }, "ed-mini");
            b.End();
        }
    });
    f.BeginRow();
    Button* add = f.Btn("Add Area", [] {
        auto& a = PS().navAreas;
        if ((int)a.size() < kNavMaxAreas) a.push_back({"Area " + std::to_string(a.size()), 1.0f});
    });
    f.EnableIf(add, [] { return (int)PS().navAreas.size() < kNavMaxAreas; });
    f.Btn("Save", [] { Engine::Get().SaveProjectSettings(); });
    f.End();
    f.End();
    f.End();
}

// ------------------------------------------------------------------ Physics Debugger
void EditorApp::BuildPhysicsDebuggerUI(UITKForm& f) {
    f.BeginScroll();
    f.Bool("Show colliders", physDebug_.colliders);
    f.Bool("Show contacts", physDebug_.contacts);
    f.Bool("Selected objects only", physDebug_.selectedOnly);
    f.Header("Legend");
    auto legend = [&f](const char* colour, const char* text) {
        f.BeginRow();
        f.Add<VisualElement>()->SetInlineStyle(std::string("width: 12px; height: 12px; margin: 0 6px 0 6px; border-radius: 2px; background-color: ") + colour);
        f.Text(text);
        f.End();
    };
    legend("rgb(140, 153, 140)", "Static");
    legend("rgb(77, 255, 102)", "Dynamic, awake");
    legend("rgb(89, 140, 255)", "Dynamic, sleeping");
    legend("rgb(191, 115, 255)", "Kinematic");
    legend("rgb(255, 217, 64)", "Trigger");
    legend("rgb(255, 64, 51)", "Contact point / normal");
    f.Space();
    f.Dyn([this] {
        char b[160];
        std::snprintf(b, sizeof(b), "Colliders %d   awake %d   sleeping %d   contacts %d", physDebugStats_.colliders, physDebugStats_.awake,
                      physDebugStats_.sleeping, physDebugStats_.contacts);
        return std::string(b);
    });
    f.ShowIf(f.Note("Body states and contacts appear in Play mode."), [] { return Engine::Get().State() == PlayState::Edit; });
    f.End();
}

}  // namespace prism::editor
