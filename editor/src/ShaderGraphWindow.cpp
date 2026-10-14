// Shader Graph editor (FR-GFX-06): node canvas (pan, connect, move, delete), blackboard (graph settings,
// properties, keywords), node inspector, main / node previews, undo, generated code. Opens .shadergraph and
// .shadersubgraph assets.
#include "EditorApp.h"
#include "DockUITK.h"
#include "MenuAdapter.h"
#include "CanvasUITK.h"
#include "UIToolkitHost.h"
#include "EditorUtil.h"
#include "imgui.h"
#include "prism/ShaderGraph.h"

#include <cmath>

namespace prism::editor {

namespace {
constexpr float kNodeWidth = 190.0f, kTitleH = 22.0f, kRowH = 20.0f;
const char* kMainShaderRef = "5ead0000000000000000000000000001";
const char* kMainMaterialRef = "5ead0000000000000000000000000002";
const char* kNodeShaderRef = "5ead0000000000000000000000000003";
const char* kNodeMaterialRef = "5ead0000000000000000000000000004";

ImU32 CategoryColor(const std::string& type) {
    for (auto& t : ShaderGraphNodeTypes()) {
        if (t.type != type) continue;
        if (t.category == "Input") return IM_COL32(60, 120, 70, 255);
        if (t.category == "Texture") return IM_COL32(110, 70, 140, 255);
        if (t.category == "Math") return IM_COL32(55, 90, 150, 255);
        if (t.category == "Channel") return IM_COL32(150, 100, 40, 255);
        if (t.category == "Procedural") return IM_COL32(40, 120, 120, 255);
        return IM_COL32(90, 90, 100, 255);
    }
    return IM_COL32(150, 60, 60, 255);   // outputs
}

ImU32 PortColor(int dims) {
    switch (dims) {
        case 0: return IM_COL32(220, 120, 220, 255);
        case 1: return IM_COL32(130, 200, 255, 255);
        case 2: return IM_COL32(140, 230, 140, 255);
        case 3: return IM_COL32(250, 230, 120, 255);
        case 4: return IM_COL32(250, 160, 200, 255);
        default: return IM_COL32(200, 200, 200, 255);
    }
}

std::string NodeTitle(const ShaderGraph& g, const SGNode& n) {
    if (n.type == "Master") return g.target + " Output";
    if (n.type == "SubgraphOutput") return "Sub Graph Output";
    if (n.type == "Property") return n.params.value("property", std::string("Property"));
    if (n.type == "Keyword") return "Keyword " + n.params.value("keyword", std::string("?"));
    if (n.type == "Custom Function") return n.params.value("function", std::string("Custom Function"));
    if (n.type == "SubGraph") {
        std::string p = AssetDatabase::Get().PathFromRef(n.params.value("asset", std::string()));
        return p.empty() ? std::string("Sub Graph") : Narrow(fs::path(Widen(p)).stem().wstring());
    }
    return n.type;
}

float NodeHeight(const ShaderGraph& g, const SGNode& n) {
    size_t rows = std::max(g.Inputs(n).size(), g.Outputs(n).size());
    return kTitleH + std::max<size_t>(rows, 1) * kRowH + 6;
}
}  // namespace

void EditorApp::OpenShaderGraph(const std::string& path) {
    auto& db = AssetDatabase::Get();
    std::string text;
    ShaderGraph g;
    if (!ReadTextFile(db.AbsolutePath(path), text) || !ShaderGraph::FromJson(Json::parse(text, nullptr, false), g)) {
        SetStatus("Not a shader graph: " + path);
        return;
    }
    if (graph_.dirty && graph_.path != path) SaveShaderGraph();
    graph_ = GraphEditorState{};
    graph_.open = true;
    graph_.path = path;
    graph_.graph = g;
    graph_.lastSaved = g.ToJson();
    graph_.version = 1;
    pendingFocusWindow_ = "Shader Graph";
}

void EditorApp::SaveShaderGraph() {
    if (graph_.path.empty()) return;
    auto& db = AssetDatabase::Get();
    if (WriteTextFile(db.AbsolutePath(graph_.path), graph_.graph.ToJson().dump(2) + "\n")) {
        graph_.dirty = false;
        graph_.lastSaved = graph_.graph.ToJson();
        SetStatus("Saved " + graph_.path);
    }
}

void EditorApp::GraphCommit() {
    graph_.undo.push_back(graph_.lastState);
    if (graph_.undo.size() > 100) graph_.undo.erase(graph_.undo.begin());
    graph_.redo.clear();
    graph_.lastState = graph_.graph.ToJson();
    graph_.dirty = true;
    ++graph_.version;
}

std::string EditorApp::CreateShaderGraphAsset(const std::string& folder, bool subgraph, const std::string& target) {
    auto& db = AssetDatabase::Get();
    std::string path = db.UniquePath(folder, subgraph ? "NewSubGraph" : "NewShaderGraph", subgraph ? ".shadersubgraph" : ".shadergraph");
    ShaderGraph g = ShaderGraph::NewGraph(subgraph);
    g.target = target;
    if (!subgraph) {
        // A starting point: a color property feeding the surface.
        g.properties.push_back({"_BaseColor", "Base Color", ShaderProperty::Color, {0.8f, 0.8f, 0.8f, 1}});
        int p = g.AddNode("Property", 120, 140);
        g.Find(p)->params["property"] = "_BaseColor";
        g.Connect(p, 0, g.nodes[0].id, 0);
    }
    WriteTextFile(db.AbsolutePath(path), g.ToJson().dump(2) + "\n");
    db.Refresh();
    return path;
}

// Renders the graph (or one node's output) on a sphere into `rt`.
void EditorApp::RenderGraphPreview(bool node, std::shared_ptr<RenderTarget>& rt, int size) {
    auto& db = AssetDatabase::Get();
    ShaderGraph& g = graph_.graph;
    std::string shaderRef = node ? kNodeShaderRef : kMainShaderRef, matRef = node ? kNodeMaterialRef : kMainMaterialRef;
    uint64_t& builtVersion = node ? graph_.nodePreviewVersion : graph_.mainPreviewVersion;
    if (builtVersion != graph_.version || (node && graph_.nodePreviewKey != graph_.previewNode * 16 + graph_.previewPort)) {
        builtVersion = graph_.version;
        if (node) graph_.nodePreviewKey = graph_.previewNode * 16 + graph_.previewPort;
        ShaderGraphOutput out = GenerateShader(g, "Preview", graph_.path + (node ? "#node" : "#main"), node ? graph_.previewNode : -1, graph_.previewPort);
        auto s = std::make_shared<ShaderAsset>();
        ShaderAsset::Parse(out.shaderText, graph_.path + (node ? "#node" : "#main"), *s);
        for (auto& e : out.errors) s->errors.push_back(e);
        if (!node) {
            graph_.code = out.shaderText;
            graph_.errors = out.errors;
            for (auto& e : s->errors) if (std::find(graph_.errors.begin(), graph_.errors.end(), e) == graph_.errors.end()) graph_.errors.push_back(e);
        }
        db.RegisterTransientShader(shaderRef, s, (uint64_t)graph_.version * 2 + (node ? 1 : 0) + ((uint64_t)graph_.previewNode << 32));
        auto m = std::make_shared<Material>();
        m->shader = shaderRef;
        for (auto& k : graph_.previewKeywords) m->keywords.push_back(k);
        for (auto& p : g.properties) {
            if (p.type == ShaderProperty::Texture) continue;
            m->shaderProperties[p.name] = Json::array({p.value[0], p.value[1], p.value[2], p.value[3]});
        }
        db.RegisterTransientMaterial(matRef, m);
    }
    if (!graph_.previewScene) {
        graph_.previewScene = std::make_unique<Scene>();
        Scene& s = *graph_.previewScene;
        GameObject* light = s.Create("Light");
        static_cast<Light*>(light->AddComponent("Light"))->type = 0;
        light->transform->localRotation = Quat::Euler({40, -35, 0});
        GameObject* ball = s.Create("Ball");
        auto* mr = static_cast<MeshRenderer*>(ball->AddComponent("MeshRenderer"));
        mr->mesh = "builtin:Sphere";
    }
    Scene& s = *graph_.previewScene;
    auto* mr = s.FindByName("Ball")->GetComponent<MeshRenderer>();
    mr->material = matRef;
    mr->keywords = graph_.previewKeywords;
    if (!rt) rt = renderer_.CreateRenderTarget(size, size);
    else renderer_.ResizeRenderTarget(*rt, size, size);
    Quat r = Quat::Euler({graph_.pitch, graph_.yaw, 0});
    Vec3 fwd = r.Rotate({0, 0, 1});
    ViewParams vp;
    vp.cameraPos = fwd * -2.4f;
    vp.view = Mat4::LookAtLH(vp.cameraPos, {0, 0, 0}, {0, 1, 0});
    vp.proj = Mat4::PerspectiveFovLH(40 * kDeg2Rad, 1.0f, 0.1f, 20.0f);
    vp.clearColor = {0.14f, 0.15f, 0.17f, 1};
    vp.useSkybox = false;
    vp.drawDebugLines = false;
    RendererStats keep = renderer_.Stats();
    renderer_.RenderScene(s, vp, *rt);
    renderer_.RestoreStats(keep);
}

// Adds a node chosen in the add-node menu ("Type" or "Property:<name>") at graph_.addAt, connected to the dragged
// output when there is one.
void EditorApp::CreateGraphNode(const std::string& created) {
    ShaderGraph& g = graph_.graph;
    std::string type = created.rfind("Property:", 0) == 0 ? "Property" : created;
    int id = g.AddNode(type, graph_.addAt.x, graph_.addAt.y);
    SGNode* nn = g.Find(id);
    if (type == "Property") nn->params["property"] = created.substr(9);
    if (type == "Custom Function")
        nn->params = Json::object({{"function", "MyFunction"}, {"mode", "String"}, {"body", "Out = In;"},
                                   {"inputs", Json::array({Json::object({{"name", "In"}, {"dims", 3}})})},
                                   {"outputs", Json::array({Json::object({{"name", "Out"}, {"dims", 3}})})}});
    if (graph_.connectFromNode >= 0 && !g.Inputs(*nn).empty()) g.Connect(graph_.connectFromNode, graph_.connectFromPort, id, 0);
    graph_.connectFromNode = -1;
    graph_.selected = id;
    GraphCommit();
}

void EditorApp::OpenAddNodeMenu() {
    if (!uitkWindowsEnabled_) { ImGui::OpenPopup("##addnode"); return; }
    std::vector<std::pair<std::string, Json>> items;
    for (const char* cat : {"Input", "Texture", "Math", "Channel", "Procedural", "Utility"})
        for (auto& t : ShaderGraphNodeTypes())
            if (t.category == cat) items.push_back({std::string(cat) + " / " + t.type, t.type});
    for (auto& p : graph_.graph.properties) items.push_back({"Property / " + p.name, "Property:" + p.name});
    OpenSearchList(std::move(items), [this](const Json& v) { if (v.is_string()) CreateGraphNode(v.get<std::string>()); }, ImGui::GetIO().MousePos, 300);
}

void EditorApp::DrawShaderGraphWindow() {
    ImGui::SetNextWindowSize(ImVec2(1200, 720), ImGuiCond_FirstUseEver);
    std::string title = "Shader Graph###ShaderGraph";
    const bool uitk = uitkWindowsEnabled_;
    if (!DockBegin(title.c_str(), &graph_.open, (uitk ? 0 : ImGuiWindowFlags_MenuBar) | (graph_.dirty ? ImGuiWindowFlags_UnsavedDocument : 0))) {
        ImGui::End();
        return;
    }
    ShaderGraph& g = graph_.graph;
    if (graph_.lastState.is_null()) graph_.lastState = g.ToJson();
    bool focused = ImGui::IsWindowFocused(ImGuiFocusedFlags_RootAndChildWindows);
    ImGuiIO& io = ImGui::GetIO();

    // ---- toolbar: a UI Toolkit strip (the IMGUI version is a menu bar)
    if (uitk) ToolkitWindow("Shader Graph Toolbar", [this](UITKForm& f) { BuildShaderGraphToolbarUI(f); }, nullptr, 30);
    if (!uitk && ImGui::BeginMenuBar()) {
        ImGui::TextUnformatted(graph_.path.c_str());
        ImGui::SameLine();
        if (ImGui::SmallButton("Save")) SaveShaderGraph();
        ImGui::BeginDisabled(graph_.undo.empty());
        if (ImGui::SmallButton("Undo")) graph_.wantUndo = true;
        ImGui::EndDisabled();
        ImGui::BeginDisabled(graph_.redo.empty());
        if (ImGui::SmallButton("Redo")) graph_.wantRedo = true;
        ImGui::EndDisabled();
        ImGui::Checkbox("Generated Code", &graph_.showCode);
        ImGui::EndMenuBar();
    }
    if (focused && io.KeyCtrl && ImGui::IsKeyPressed(ImGuiKey_S, false)) SaveShaderGraph();
    if (focused && io.KeyCtrl && ImGui::IsKeyPressed(ImGuiKey_Z, false) && !io.WantTextInput) graph_.wantUndo = true;
    if (focused && io.KeyCtrl && ImGui::IsKeyPressed(ImGuiKey_Y, false) && !io.WantTextInput) graph_.wantRedo = true;
    if (graph_.wantUndo && !graph_.undo.empty()) {
        graph_.redo.push_back(g.ToJson());
        ShaderGraph::FromJson(graph_.undo.back(), g);
        graph_.undo.pop_back();
        graph_.lastState = g.ToJson();
        graph_.dirty = true;
        ++graph_.version;
    }
    if (graph_.wantRedo && !graph_.redo.empty()) {
        graph_.undo.push_back(g.ToJson());
        ShaderGraph::FromJson(graph_.redo.back(), g);
        graph_.redo.pop_back();
        graph_.lastState = g.ToJson();
        graph_.dirty = true;
        ++graph_.version;
    }
    graph_.wantUndo = graph_.wantRedo = false;
    bool changed = false;   // a value edit this frame (committed to undo when the mouse is released)

    // ---- blackboard ----
    if (uitk) {
        ImVec2 at = ImGui::GetCursorScreenPos();
        ToolkitWindow("Shader Graph Blackboard", [this](UITKForm& f) { BuildShaderGraphBlackboardUI(f); }, nullptr, ImGui::GetContentRegionAvail().y, 250);
        ImGui::SetCursorScreenPos(ImVec2(at.x + 250 + ImGui::GetStyle().ItemSpacing.x, at.y));
    } else {
        ImGui::BeginChild("##blackboard", ImVec2(250, 0), ImGuiChildFlags_Borders);
        if (!g.subgraph) {
            ImGui::SeparatorText("Graph");
            int target = g.target == "Unlit" ? 1 : 0;
            const char* targets[] = {"Lit", "Unlit"};
            ImGui::SetNextItemWidth(120);
            if (ImGui::Combo("Target", &target, targets, 2)) { g.target = targets[target]; GraphCommit(); }
            const char* culls[] = {"Off", "Front", "Back"};
            ImGui::SetNextItemWidth(120);
            if (ImGui::Combo("Cull", &g.cull, culls, 3)) GraphCommit();
            if (ImGui::Checkbox("Transparent", &g.transparent)) GraphCommit();
            if (ImGui::Checkbox("Alpha Clip", &g.alphaClip)) GraphCommit();
            ImGui::TextDisabled("Pipeline: built-in forward");
        }
        ImGui::SeparatorText(g.subgraph ? "Inputs" : "Properties");
        int removeProp = -1;
        static const char* kTypes[] = {"Float", "Range", "Int", "Color", "Vector", "Texture"};
        for (size_t i = 0; i < g.properties.size(); ++i) {
            SGProperty& p = g.properties[i];
            ImGui::PushID((int)i);
            bool openProp = ImGui::TreeNodeEx("##p", ImGuiTreeNodeFlags_SpanAvailWidth, "%s  (%s)", p.name.c_str(), kTypes[p.type]);
            if (ImGui::BeginDragDropSource()) {   // drag onto the canvas to create a Property node
                ImGui::SetDragDropPayload("SG_PROPERTY", p.name.c_str(), p.name.size() + 1);
                ImGui::Text("%s", p.name.c_str());
                ImGui::EndDragDropSource();
            }
            if (openProp) {
                char buf[64];
                std::snprintf(buf, sizeof(buf), "%s", p.name.c_str());
                if (ImGui::InputText("Name", buf, sizeof(buf), ImGuiInputTextFlags_EnterReturnsTrue) && buf[0]) {
                    for (auto& n : g.nodes)
                        if (n.type == "Property" && n.params.value("property", std::string()) == p.name) n.params["property"] = buf;
                    p.name = buf;
                    GraphCommit();
                }
                std::snprintf(buf, sizeof(buf), "%s", p.display.c_str());
                if (ImGui::InputText("Display", buf, sizeof(buf))) { p.display = buf; changed = true; }
                int t = p.type;
                if (ImGui::Combo("Type", &t, kTypes, g.subgraph ? 5 : 6)) { p.type = (ShaderProperty::Type)t; GraphCommit(); }
                switch (p.type) {
                    case ShaderProperty::Color: changed |= ImGui::ColorEdit4("Default", p.value); break;
                    case ShaderProperty::Vector: changed |= ImGui::DragFloat4("Default", p.value, 0.01f); break;
                    case ShaderProperty::Range:
                        changed |= ImGui::DragFloat2("Min / Max", &p.min, 0.01f);
                        changed |= ImGui::SliderFloat("Default", &p.value[0], p.min, p.max);
                        break;
                    case ShaderProperty::Texture: {
                        const char* defs[] = {"white", "black", "gray", "bump"};
                        int d = 0;
                        for (int k = 0; k < 4; ++k) if (p.texture == defs[k]) d = k;
                        if (ImGui::Combo("Default", &d, defs, 4)) { p.texture = defs[d]; GraphCommit(); }
                        break;
                    }
                    default: changed |= ImGui::DragFloat("Default", &p.value[0], 0.01f); break;
                }
                if (ImGui::SmallButton("Remove")) removeProp = (int)i;
                ImGui::TreePop();
            }
            ImGui::PopID();
        }
        if (removeProp >= 0) { g.properties.erase(g.properties.begin() + removeProp); GraphCommit(); }
        if (ImGui::Button("+ Property")) menu::OpenPopup("##addprop");
        if (menu::BeginPopup("##addprop")) {
            for (int t = 0; t < (g.subgraph ? 5 : 6); ++t)
                if (menu::MenuItem(kTypes[t])) {
                    SGProperty p;
                    std::string base = g.subgraph ? "In" : std::string("_") + kTypes[t];
                    p.name = base;
                    for (int k = 1; std::any_of(g.properties.begin(), g.properties.end(), [&](auto& q) { return q.name == p.name; }); ++k) p.name = base + std::to_string(k);
                    p.display = p.name;
                    p.type = (ShaderProperty::Type)t;
                    if (t == ShaderProperty::Color) p.value[0] = p.value[1] = p.value[2] = p.value[3] = 1;
                    g.properties.push_back(p);
                    GraphCommit();
                }
            menu::EndPopup();
        }
        ImGui::SeparatorText("Keywords");
        int removeKw = -1;
        for (size_t i = 0; i < g.keywords.size(); ++i) {
            ImGui::PushID((int)i + 1000);
            bool on = std::find(graph_.previewKeywords.begin(), graph_.previewKeywords.end(), g.keywords[i].name) != graph_.previewKeywords.end();
            if (ImGui::Checkbox("##prev", &on)) {
                if (on) graph_.previewKeywords.push_back(g.keywords[i].name);
                else graph_.previewKeywords.erase(std::remove(graph_.previewKeywords.begin(), graph_.previewKeywords.end(), g.keywords[i].name), graph_.previewKeywords.end());
                ++graph_.version;
            }
            if (ImGui::IsItemHovered()) ImGui::SetTooltip("Enabled in the preview");
            ImGui::SameLine();
            ImGui::TextUnformatted(g.keywords[i].name.c_str());
            ImGui::SameLine();
            if (ImGui::SmallButton("x")) removeKw = (int)i;
            ImGui::PopID();
        }
        if (removeKw >= 0) { g.keywords.erase(g.keywords.begin() + removeKw); GraphCommit(); }
        static char kwBuf[64] = "";
        ImGui::SetNextItemWidth(150);
        if (ImGui::InputTextWithHint("##kw", "NEW_KEYWORD", kwBuf, sizeof(kwBuf), ImGuiInputTextFlags_EnterReturnsTrue | ImGuiInputTextFlags_CharsUppercase) && kwBuf[0]) {
            g.keywords.push_back({kwBuf, false});
            kwBuf[0] = 0;
            GraphCommit();
        }
        ImGui::EndChild();
        ImGui::SameLine();
    }

    // ---- canvas (a UI Toolkit canvas) ----
    float rightW = 290;
    ImVec2 avail = ImGui::GetContentRegionAvail();
    const ImVec2 canvasAt = ImGui::GetCursorScreenPos();
    const float canvasW = std::max(100.0f, avail.x - rightW - 8);
    int deleteNode = -1;
    bool openAddMenu = false;
    static UITKCanvas* canvas = new UITKCanvas("Shader Graph");
    canvas->Draw(renderer_, "##canvas", ImVec2(canvasW, avail.y), [&](UITKCanvas& dl) {
        const ImVec2 c0 = dl.Origin(), csize = dl.Size();
        const ImVec2 m = dl.mouse;
        // Pan: middle drag, or right drag that did not start a link.
        if (dl.Dragging(2) || (dl.Dragging(1) && graph_.dragFromNode < 0)) {
            graph_.pan.x += dl.mouseDelta.x;
            graph_.pan.y += dl.mouseDelta.y;
            graph_.panned = true;
        }
        ImVec2 origin(c0.x + graph_.pan.x, c0.y + graph_.pan.y);
        auto portPos = [&](const SGNode& n, int port, bool output) {
            return ImVec2(origin.x + n.x + (output ? kNodeWidth : 0), origin.y + n.y + kTitleH + port * kRowH + kRowH * 0.5f + 3);
        };
        // Inline default of an unconnected input: the field's span (empty when the row has no room).
        struct Field { float x0 = 0, x1 = 0, y = 0; int dims = 0; float v[4] = {0, 0, 0, 0}; };
        auto fieldOf = [&](const SGNode& n, const std::vector<SGPort>& ins, size_t outsCount, size_t i, Field& f) {
            if (g.InputEdge(n.id, (int)i) || ins[i].dims <= 0 || !ins[i].special.empty()) return false;
            ImVec2 pp = portPos(n, (int)i, false);
            f.dims = ins[i].dims < 0 ? 1 : ins[i].dims;
            std::memcpy(f.v, ins[i].def, sizeof(f.v));
            std::string key = "in." + ins[i].name;
            if (n.params.contains(key) && n.params[key].is_array())
                for (size_t c = 0; c < 4 && c < n.params[key].size(); ++c) f.v[c] = n.params[key][c].get<float>();
            // The field fills the row up to the node's edge (or up to the middle when an output shares the row).
            f.x0 = pp.x + 14 + dl.CalcTextSize(ins[i].name).x;
            f.x1 = origin.x + n.x + (i < outsCount ? kNodeWidth * 0.5f : kNodeWidth - 6);
            f.y = pp.y;
            return f.x1 - f.x0 >= 24;
        };

        // ---- hit testing (the top-most node first)
        enum { HitNone, HitTitle, HitBody, HitIn, HitOut, HitField };
        int hitKind = HitNone, hitNode = -1, hitPort = -1, hitComp = -1;
        if (dl.hovered) {
            for (size_t k = g.nodes.size(); k-- > 0 && hitKind == HitNone;) {
                const SGNode& n = g.nodes[k];
                auto ins = g.Inputs(n);
                auto outs = g.Outputs(n);
                for (size_t i = 0; i < ins.size() && hitKind == HitNone; ++i) {
                    ImVec2 pp = portPos(n, (int)i, false);
                    if (std::fabs(m.x - pp.x) <= 7 && std::fabs(m.y - pp.y) <= 7) { hitKind = HitIn; hitNode = n.id; hitPort = (int)i; }
                    Field f;
                    if (hitKind == HitNone && fieldOf(n, ins, outs.size(), i, f) && m.x >= f.x0 && m.x < f.x1 && std::fabs(m.y - f.y) <= 8) {
                        hitKind = HitField;
                        hitNode = n.id;
                        hitPort = (int)i;
                        hitComp = std::clamp((int)((m.x - f.x0) / ((f.x1 - f.x0) / f.dims)), 0, f.dims - 1);
                    }
                }
                for (size_t o = 0; o < outs.size() && hitKind == HitNone; ++o) {
                    ImVec2 pp = portPos(n, (int)o, true);
                    if (std::fabs(m.x - pp.x) <= 7 && std::fabs(m.y - pp.y) <= 7) { hitKind = HitOut; hitNode = n.id; hitPort = (int)o; }
                }
                if (hitKind != HitNone) break;
                float h = NodeHeight(g, n);
                float ax = origin.x + n.x, ay = origin.y + n.y;
                if (m.x >= ax && m.x < ax + kNodeWidth && m.y >= ay && m.y < ay + h) {
                    hitKind = m.y < ay + kTitleH ? HitTitle : HitBody;
                    hitNode = n.id;
                }
            }
        }

        // ---- drawing
        dl.AddRectFilled(c0, ImVec2(c0.x + csize.x, c0.y + csize.y), IM_COL32(28, 29, 33, 255));
        for (float x = std::fmod(graph_.pan.x, 32.0f); x < csize.x; x += 32) dl.AddLine(ImVec2(c0.x + x, c0.y), ImVec2(c0.x + x, c0.y + csize.y), IM_COL32(40, 42, 47, 255));
        for (float y = std::fmod(graph_.pan.y, 32.0f); y < csize.y; y += 32) dl.AddLine(ImVec2(c0.x, c0.y + y), ImVec2(c0.x + csize.x, c0.y + y), IM_COL32(40, 42, 47, 255));
        // Links.
        for (const SGEdge& e : g.edges) {
            const SGNode* a = g.Find(e.fromNode);
            const SGNode* b = g.Find(e.toNode);
            if (!a || !b) continue;
            ImVec2 p0 = portPos(*a, e.fromPort, true), p1 = portPos(*b, e.toPort, false);
            auto outs = g.Outputs(*a);
            ImU32 col = e.fromPort < (int)outs.size() ? PortColor(outs[e.fromPort].dims) : IM_COL32(200, 200, 200, 255);
            float dx = std::max(40.0f, std::fabs(p1.x - p0.x) * 0.5f);
            dl.AddBezierCubic(p0, ImVec2(p0.x + dx, p0.y), ImVec2(p1.x - dx, p1.y), p1, col, 2.5f);
        }
        // Nodes.
        for (size_t ni = 0; ni < g.nodes.size(); ++ni) {
            const SGNode& n = g.nodes[ni];
            auto ins = g.Inputs(n);
            auto outs = g.Outputs(n);
            float h = NodeHeight(g, n);
            ImVec2 a(origin.x + n.x, origin.y + n.y), b(a.x + kNodeWidth, a.y + h);
            if (b.x < c0.x || a.x > c0.x + csize.x || b.y < c0.y || a.y > c0.y + csize.y) continue;
            bool sel = graph_.selected == n.id;
            dl.AddRectFilled(a, b, IM_COL32(48, 50, 56, 245), 6);
            dl.AddRectFilled(a, ImVec2(b.x, a.y + kTitleH), CategoryColor(n.type), 6);
            dl.AddRectFilled(ImVec2(a.x, a.y + kTitleH - 6), ImVec2(b.x, a.y + kTitleH), CategoryColor(n.type));   // square lower corners
            dl.AddRect(a, b, sel ? IM_COL32(255, 200, 80, 255) : IM_COL32(20, 20, 24, 255), 6, sel ? 2.0f : 1.0f);
            dl.AddText(ImVec2(a.x + 8, a.y + 4), IM_COL32(240, 240, 245, 255), NodeTitle(g, n));
            if (graph_.previewNode == n.id) dl.AddText(ImVec2(b.x - 18, a.y + 4), IM_COL32(255, 220, 120, 255), "P");
            // Inputs (with inline defaults when not connected).
            for (size_t i = 0; i < ins.size(); ++i) {
                ImVec2 pp = portPos(n, (int)i, false);
                bool connected = g.InputEdge(n.id, (int)i) != nullptr;
                bool hot = (hitKind == HitIn && hitNode == n.id && hitPort == (int)i);
                ImU32 pc = PortColor(ins[i].dims);
                if (connected) dl.AddCircleFilled(pp, 5, pc);
                else dl.AddCircle(pp, 5, pc, 1.5f);
                if (hot) dl.AddCircle(pp, 7.5f, IM_COL32(255, 255, 255, 160), 1.0f);
                dl.AddText(ImVec2(pp.x + 9, pp.y - 7), IM_COL32(210, 210, 215, 255), ins[i].name);
                Field f;
                if (!fieldOf(n, ins, outs.size(), i, f)) continue;
                float cw = (f.x1 - f.x0) / f.dims;
                for (int c = 0; c < f.dims; ++c) {
                    ImVec2 fa(f.x0 + c * cw, f.y - 8), fb(f.x0 + (c + 1) * cw - 2, f.y + 8);
                    bool active = graph_.fieldNode == n.id && graph_.fieldPort == (int)i && graph_.fieldComp == c;
                    bool over = hitKind == HitField && hitNode == n.id && hitPort == (int)i && hitComp == c;
                    dl.AddRectFilled(fa, fb, active ? IM_COL32(58, 74, 105, 255) : over ? IM_COL32(44, 46, 54, 255) : IM_COL32(32, 33, 38, 255), 3);
                    char txt[32];
                    std::snprintf(txt, sizeof(txt), f.dims == 1 ? "%.2f" : "%.1f", f.v[c]);
                    ImVec2 ts = dl.CalcTextSize(txt);
                    dl.PushClipRect(fa, fb);
                    dl.AddText(ImVec2((fa.x + fb.x - ts.x) * 0.5f, f.y - ts.y * 0.5f), IM_COL32(200, 202, 210, 255), txt);
                    dl.PopClipRect();
                }
            }
            // Outputs.
            for (size_t o = 0; o < outs.size(); ++o) {
                ImVec2 pp = portPos(n, (int)o, true);
                dl.AddCircleFilled(pp, 5, PortColor(outs[o].dims));
                if (hitKind == HitOut && hitNode == n.id && hitPort == (int)o) dl.AddCircle(pp, 7.5f, IM_COL32(255, 255, 255, 160), 1.0f);
                ImVec2 ts = dl.CalcTextSize(outs[o].name);
                dl.AddText(ImVec2(pp.x - 9 - ts.x, pp.y - 7), IM_COL32(210, 210, 215, 255), outs[o].name);
            }
        }
        // Link being dragged.
        if (graph_.dragFromNode >= 0)
            if (const SGNode* a = g.Find(graph_.dragFromNode)) {
                ImVec2 p0 = portPos(*a, graph_.dragFromPort, true), p1 = m;
                float dx = std::max(40.0f, std::fabs(p1.x - p0.x) * 0.5f);
                dl.AddBezierCubic(p0, ImVec2(p0.x + dx, p0.y), ImVec2(p1.x - dx, p1.y), p1, IM_COL32(255, 255, 255, 200), 2.0f);
            }
        if (dl.DragOver().is_object() && dl.DragOver().value("type", std::string()) == "sgProperty")
            dl.AddRect(c0, ImVec2(c0.x + csize.x, c0.y + csize.y), IM_COL32(90, 160, 255, 200), 0, 2.0f);
        dl.AddText(ImVec2(c0.x + 8, c0.y + csize.y - 20), IM_COL32(120, 120, 130, 255),
                   "Right-click: add node   Drag output -> input: connect   Drag a field: edit   Middle/right drag: pan   Del: delete");
        if (hitKind == HitField || graph_.fieldNode >= 0) dl.SetCursor(uitk::Cursor::ResizeHorizontal);
        if (hitKind == HitIn || hitKind == HitOut)
            if (const SGNode* hn = g.Find(hitNode)) {
                auto ports = hitKind == HitIn ? g.Inputs(*hn) : g.Outputs(*hn);
                if (hitPort < (int)ports.size()) {
                    int d = ports[(size_t)hitPort].dims;
                    CanvasTooltip(dl, "%s (%s)", ports[(size_t)hitPort].name.c_str(), d <= 0 ? "any" : d == 1 ? "float" : d == 2 ? "float2" : d == 3 ? "float3" : "float4");
                }
            }

        // ---- interaction
        if (dl.Clicked(0)) {
            if (hitKind == HitOut) {
                graph_.dragFromNode = hitNode;
                graph_.dragFromPort = hitPort;
            } else if (hitKind == HitIn) {
                if (const SGEdge* e = g.InputEdge(hitNode, hitPort)) {
                    // Pick an existing link up from its input end.
                    graph_.dragFromNode = e->fromNode;
                    graph_.dragFromPort = e->fromPort;
                    int tn = hitNode, tp = hitPort;
                    g.edges.erase(std::remove_if(g.edges.begin(), g.edges.end(), [&](const SGEdge& x) { return x.toNode == tn && x.toPort == tp; }), g.edges.end());
                    GraphCommit();
                }
            } else if (hitKind == HitField) {
                graph_.selected = hitNode;
                graph_.fieldNode = hitNode;
                graph_.fieldPort = hitPort;
                graph_.fieldComp = hitComp;
                graph_.fieldStartX = m.x;
                graph_.fieldStartV = 0;
                if (const SGNode* fn = g.Find(hitNode)) {
                    auto ins = g.Inputs(*fn);
                    Field f;
                    if (fieldOf(*fn, ins, g.Outputs(*fn).size(), (size_t)hitPort, f)) graph_.fieldStartV = f.v[hitComp];
                }
            } else if (hitKind == HitTitle || hitKind == HitBody) {
                graph_.selected = hitNode;
                graph_.dragNode = hitNode;
            } else {
                graph_.selected = -1;
            }
        }
        // Moving a node by its title or body.
        if (graph_.dragNode >= 0) {
            if (!dl.Down(0)) {
                graph_.dragNode = -1;
                if (graph_.moved) { graph_.moved = false; GraphCommit(); }
            } else if (dl.Dragging(0, 2) && (dl.mouseDelta.x != 0 || dl.mouseDelta.y != 0)) {
                if (SGNode* n = g.Find(graph_.dragNode)) { n->x += dl.mouseDelta.x; n->y += dl.mouseDelta.y; graph_.moved = true; }
            }
        }
        // Dragging an inline field changes it (Shift: x10, Ctrl: x0.1).
        if (graph_.fieldNode >= 0) {
            SGNode* fn = g.Find(graph_.fieldNode);
            if (!dl.Down(0) || !fn) {
                graph_.fieldNode = -1;
            } else if (dl.Dragging(0, 2)) {
                auto ins = g.Inputs(*fn);
                Field f;
                if (graph_.fieldPort < (int)ins.size() && fieldOf(*fn, ins, g.Outputs(*fn).size(), (size_t)graph_.fieldPort, f)) {
                    float speed = 0.01f * (dl.shift ? 10.0f : 1.0f) * (dl.ctrl ? 0.1f : 1.0f);
                    f.v[graph_.fieldComp] = graph_.fieldStartV + (m.x - graph_.fieldStartX) * speed;
                    Json arr = Json::array();
                    for (int c = 0; c < f.dims; ++c) arr.push_back(f.v[c]);
                    fn->params["in." + ins[(size_t)graph_.fieldPort].name] = arr;
                    changed = true;
                }
            }
        }
        // Right button: on a node its menu, on empty space (without panning) the add-node menu.
        if (dl.Clicked(1)) {
            graph_.rightPending = hitNode < 0;
            if (hitNode >= 0) {
                graph_.selected = hitNode;
                graph_.ctxNode = hitNode;
                menu::OpenPopup("##nodectx");
            }
        }
        if (dl.Released(1)) {
            if (graph_.rightPending && !graph_.panned) {
                graph_.addAt = ImVec2(m.x - origin.x, m.y - origin.y);
                graph_.search[0] = 0;
                openAddMenu = true;
            }
            graph_.rightPending = false;
            graph_.panned = false;
        }
        if (dl.Released(2)) graph_.panned = false;
        // Link dropped: on an input connects, on empty space offers a node connected to this output.
        if (graph_.dragFromNode >= 0 && !dl.Down(0)) {
            if (hitKind == HitIn) {
                if (g.Connect(graph_.dragFromNode, graph_.dragFromPort, hitNode, hitPort)) GraphCommit();
                else SetStatus("Cannot connect these ports (type mismatch or cycle)");
            } else if (hitKind != HitOut) {
                graph_.addAt = ImVec2(m.x - origin.x, m.y - origin.y);
                graph_.connectFromNode = graph_.dragFromNode;
                graph_.connectFromPort = graph_.dragFromPort;
                graph_.search[0] = 0;
                openAddMenu = true;
            }
            graph_.dragFromNode = -1;
        }
        if (menu::BeginPopup("##nodectx")) {
            if (SGNode* n = g.Find(graph_.ctxNode)) {
                bool fixed = n->type == "Master" || n->type == "SubgraphOutput";
                if (!g.Outputs(*n).empty() && menu::MenuItem("Preview this node")) { graph_.previewNode = n->id; graph_.previewPort = 0; }
                if (!fixed && menu::MenuItem("Delete", "Del")) deleteNode = n->id;
                if (!fixed && menu::MenuItem("Duplicate")) {
                    std::string type = n->type;
                    Json params = n->params;
                    float x = n->x, y = n->y;
                    int id = g.AddNode(type, x + 30, y + 30);
                    g.Find(id)->params = params;
                    graph_.selected = id;
                    GraphCommit();
                }
            }
            menu::EndPopup();
        }
        if (dl.focused && graph_.selected >= 0 && dl.KeyPressed(uitk::Key::Delete)) deleteNode = graph_.selected;
        // Properties dragged from the blackboard become Property nodes.
        const Json& drop = dl.Dropped();
        if (drop.is_object() && drop.value("type", std::string()) == "sgProperty") {
            int id = g.AddNode("Property", m.x - origin.x, m.y - origin.y);
            g.Find(id)->params["property"] = drop.value("name", std::string());
            GraphCommit();
        }
    });
    if (openAddMenu) OpenAddNodeMenu();
    if (deleteNode >= 0) {
        const SGNode* dn = g.Find(deleteNode);
        if (dn && dn->type != "Master" && dn->type != "SubgraphOutput") {
            g.RemoveNode(deleteNode);
            if (graph_.previewNode == deleteNode) graph_.previewNode = -1;
            graph_.selected = -1;
            GraphCommit();
        }
    }
    // Add-node menu with search.
    if (ImGui::BeginPopup("##addnode")) {
        if (ImGui::IsWindowAppearing()) ImGui::SetKeyboardFocusHere();
        ImGui::SetNextItemWidth(220);
        ImGui::InputTextWithHint("##search", "Search nodes", graph_.search, sizeof(graph_.search));
        std::string q = graph_.search;
        std::transform(q.begin(), q.end(), q.begin(), ::tolower);
        std::string created;
        auto matches = [&](const SGNodeType& t) {
            if (q.empty()) return true;
            std::string hay = t.type + " " + t.category + " " + t.description;
            std::transform(hay.begin(), hay.end(), hay.begin(), ::tolower);
            return hay.find(q) != std::string::npos;
        };
        ImGui::BeginChild("##list", ImVec2(260, 320));
        for (const char* cat : {"Input", "Texture", "Math", "Channel", "Procedural", "Utility"}) {
            bool any = false;
            for (auto& t : ShaderGraphNodeTypes()) if (t.category == cat && matches(t)) any = true;
            if (!any) continue;
            if (!q.empty() || ImGui::TreeNodeEx(cat, ImGuiTreeNodeFlags_DefaultOpen * 0)) {
                for (auto& t : ShaderGraphNodeTypes()) {
                    if (t.category != cat || !matches(t)) continue;
                    if (ImGui::Selectable(t.type.c_str())) created = t.type;
                    if (ImGui::IsItemHovered() && !t.description.empty()) ImGui::SetTooltip("%s", t.description.c_str());
                }
                if (q.empty()) ImGui::TreePop();
            }
        }
        if (!g.properties.empty() && (q.empty() || std::string("property").find(q) != std::string::npos)) {
            ImGui::SeparatorText("Properties");
            for (auto& p : g.properties)
                if (ImGui::Selectable(p.name.c_str())) created = "Property:" + p.name;
        }
        ImGui::EndChild();
        if (!created.empty()) {
            CreateGraphNode(created);
            ImGui::CloseCurrentPopup();
        }
        ImGui::EndPopup();
    } else {
        graph_.connectFromNode = -1;
    }
    ImGui::SetCursorScreenPos(ImVec2(canvasAt.x + canvasW + ImGui::GetStyle().ItemSpacing.x, canvasAt.y));

    // ---- inspector and previews ----
    if (uitk) {
        ImVec2 sideAvail = ImGui::GetContentRegionAvail();
        ToolkitWindow("Shader Graph Inspector", [this](UITKForm& f) { BuildShaderGraphInspectorUI(f); }, nullptr, sideAvail.y, sideAvail.x);
    } else {
        ImGui::BeginChild("##side", ImVec2(rightW, 0), ImGuiChildFlags_Borders);
        if (SGNode* n = g.Find(graph_.selected)) {
            ImGui::SeparatorText(NodeTitle(g, *n).c_str());
            ImGui::TextDisabled("%s (node %d)", n->type.c_str(), n->id);
            auto edit4 = [&](const char* label, int dims, float d0) {
                float v[4] = {d0, d0, d0, 1};
                if (n->params.contains("value") && n->params["value"].is_array())
                    for (size_t i = 0; i < 4 && i < n->params["value"].size(); ++i) v[i] = n->params["value"][i].get<float>();
                bool e = dims == 4 && n->type == "Color" ? ImGui::ColorEdit4(label, v) : dims == 2 ? ImGui::DragFloat2(label, v, 0.01f)
                       : dims == 3 ? ImGui::DragFloat3(label, v, 0.01f) : ImGui::DragFloat4(label, v, 0.01f);
                if (e) { n->params["value"] = Json::array({v[0], v[1], v[2], v[3]}); changed = true; }
            };
            if (n->type == "Float") {
                float v = n->params.value("value", 0.0f);
                if (ImGui::DragFloat("Value", &v, 0.01f)) { n->params["value"] = v; changed = true; }
            } else if (n->type == "Vector 2") edit4("Value", 2, 0);
            else if (n->type == "Vector 3") edit4("Value", 3, 0);
            else if (n->type == "Vector 4") edit4("Value", 4, 0);
            else if (n->type == "Color") edit4("Value", 4, 1);
            else if (n->type == "Position" || n->type == "Normal") {
                int sp = n->params.value("space", std::string("World")) == "Object" ? 1 : 0;
                const char* spaces[] = {"World", "Object"};
                if (ImGui::Combo("Space", &sp, spaces, 2)) { n->params["space"] = spaces[sp]; GraphCommit(); }
            } else if (n->type == "Swizzle") {
                char buf[8];
                std::snprintf(buf, sizeof(buf), "%s", n->params.value("mask", std::string("xyz")).c_str());
                if (ImGui::InputText("Mask", buf, sizeof(buf))) { n->params["mask"] = buf; GraphCommit(); }
            } else if (n->type == "Property") {
                std::string cur = n->params.value("property", std::string());
                if (ImGui::BeginCombo("Property", cur.c_str())) {
                    for (auto& p : g.properties) if (ImGui::Selectable(p.name.c_str(), p.name == cur)) { n->params["property"] = p.name; GraphCommit(); }
                    ImGui::EndCombo();
                }
            } else if (n->type == "Keyword") {
                std::string cur = n->params.value("keyword", std::string());
                if (ImGui::BeginCombo("Keyword", cur.empty() ? "(choose)" : cur.c_str())) {
                    for (auto& k : g.keywords) if (ImGui::Selectable(k.name.c_str(), k.name == cur)) { n->params["keyword"] = k.name; GraphCommit(); }
                    ImGui::EndCombo();
                }
                if (g.keywords.empty()) ImGui::TextDisabled("Add keywords on the left first.");
            } else if (n->type == "SubGraph") {
                std::string ref = n->params.value("asset", std::string());
                std::string label = ref.empty() ? "(choose)" : AssetDatabase::Get().PathFromRef(ref);
                if (ImGui::BeginCombo("Asset", label.c_str())) {
                    for (auto& r : AssetDatabase::Get().All())
                        if (r.path.size() > 15 && r.path.compare(r.path.size() - 15, 15, ".shadersubgraph") == 0 && r.path != graph_.path)
                            if (ImGui::Selectable(r.path.c_str(), r.guid.ToString() == ref)) { n->params["asset"] = r.guid.ToString(); GraphCommit(); }
                    ImGui::EndCombo();
                }
            } else if (n->type == "SubgraphOutput" || n->type == "Custom Function") {
                if (n->type == "Custom Function") {
                    char fn[64];
                    std::snprintf(fn, sizeof(fn), "%s", n->params.value("function", std::string("MyFunction")).c_str());
                    if (ImGui::InputText("Name", fn, sizeof(fn))) { n->params["function"] = fn; changed = true; }
                    int mode = n->params.value("mode", std::string("String")) == "File" ? 1 : 0;
                    const char* modes[] = {"String", "File"};
                    if (ImGui::Combo("Mode", &mode, modes, 2)) { n->params["mode"] = modes[mode]; GraphCommit(); }
                    if (mode == 1) {
                        char file[256];
                        std::snprintf(file, sizeof(file), "%s", n->params.value("file", std::string()).c_str());
                        if (ImGui::InputTextWithHint("File", "Assets/Shaders/My.hlsl", file, sizeof(file))) { n->params["file"] = file; changed = true; }
                        ImGui::TextDisabled("The file defines: void %s(inputs..., out outputs...)", fn);
                    } else {
                        static char body[4096];
                        std::snprintf(body, sizeof(body), "%s", n->params.value("body", std::string()).c_str());
                        if (ImGui::InputTextMultiline("##body", body, sizeof(body), ImVec2(-1, 110))) { n->params["body"] = body; changed = true; }
                    }
                }
                auto portList = [&](const char* key, const char* label) {
                    ImGui::SeparatorText(label);
                    Json& list = n->params[key];
                    if (!list.is_array()) list = Json::array();
                    int remove = -1;
                    for (size_t i = 0; i < list.size(); ++i) {
                        ImGui::PushID((int)i + (key[0] == 'i' ? 0 : 100));
                        char nm[32];
                        std::snprintf(nm, sizeof(nm), "%s", list[i].value("name", std::string("Port")).c_str());
                        ImGui::SetNextItemWidth(110);
                        if (ImGui::InputText("##nm", nm, sizeof(nm))) { list[i]["name"] = nm; changed = true; }
                        ImGui::SameLine();
                        int d = list[i].value("dims", 1);
                        ImGui::SetNextItemWidth(70);
                        const char* dims[] = {"Float", "Vector2", "Vector3", "Vector4"};
                        int di = d - 1;
                        if (ImGui::Combo("##d", &di, dims, 4)) { list[i]["dims"] = di + 1; GraphCommit(); }
                        ImGui::SameLine();
                        if (ImGui::SmallButton("x")) remove = (int)i;
                        ImGui::PopID();
                    }
                    if (remove >= 0) { list.erase((size_t)remove); g.edges.clear(); GraphCommit(); }
                    if (ImGui::SmallButton((std::string("+ ") + label).c_str())) { list.push_back(Json::object({{"name", std::string(label).substr(0, 3) + std::to_string(list.size())}, {"dims", 1}})); GraphCommit(); }
                };
                if (n->type == "Custom Function") { portList("inputs", "Inputs"); portList("outputs", "Outputs"); }
                else portList("outputs", "Outputs");
            }
            auto outs = g.Outputs(*n);
            if (!outs.empty()) {
                if (ImGui::Button("Preview this node")) { graph_.previewNode = n->id; graph_.previewPort = 0; }
                if (graph_.previewNode == n->id && outs.size() > 1) {
                    ImGui::SameLine();
                    ImGui::SetNextItemWidth(90);
                    if (ImGui::BeginCombo("##port", outs[std::min<size_t>(graph_.previewPort, outs.size() - 1)].name.c_str())) {
                        for (size_t o = 0; o < outs.size(); ++o)
                            if (ImGui::Selectable(outs[o].name.c_str(), (int)o == graph_.previewPort)) graph_.previewPort = (int)o;
                        ImGui::EndCombo();
                    }
                }
            }
        } else {
            ImGui::TextDisabled("Select a node to edit it.");
        }
    }
    if (graphValueEdit_) { changed = true; graphValueEdit_ = false; }
    if (changed) { graph_.dirty = true; ++graph_.version; }
    if (changed || graph_.pendingCommit) {
        // Value edits become one undo step when the mouse is released.
        graph_.pendingCommit = true;
        if (!ImGui::IsMouseDown(ImGuiMouseButton_Left) && !io.WantTextInput) { graph_.pendingCommit = false; GraphCommit(); }
    }

    if (!uitk) {
        // Previews.
        float ps = std::min(rightW - 20, 240.0f);
        ImGui::SeparatorText("Main Preview");
        RenderGraphPreview(false, graph_.mainRT, (int)ps);
        ImVec2 at = ImGui::GetCursorScreenPos();
        ImGui::Image((ImTextureID)(intptr_t)graph_.mainRT->srv.Get(), ImVec2(ps, ps));
        ImGui::SetCursorScreenPos(at);
        ImGui::InvisibleButton("##orbit", ImVec2(ps, ps));
        if (ImGui::IsItemActive() && ImGui::IsMouseDragging(ImGuiMouseButton_Left)) {
            graph_.yaw += io.MouseDelta.x * 0.5f;
            graph_.pitch = std::clamp(graph_.pitch + io.MouseDelta.y * 0.5f, -80.0f, 80.0f);
        }
        if (graph_.previewNode >= 0 && g.Find(graph_.previewNode)) {
            ImGui::SeparatorText(("Node Preview: " + NodeTitle(g, *g.Find(graph_.previewNode))).c_str());
            float s2 = ps * 0.6f;
            RenderGraphPreview(true, graph_.nodeRT, (int)s2);
            ImGui::Image((ImTextureID)(intptr_t)graph_.nodeRT->srv.Get(), ImVec2(s2, s2));
            ImGui::SameLine();
            if (ImGui::SmallButton("Close##np")) graph_.previewNode = -1;
        }
        std::string rerr = renderer_.ShaderError(graph_.path + "#main");
        if (!graph_.errors.empty() || !rerr.empty()) {
            ImGui::SeparatorText("Errors");
            for (auto& e : graph_.errors) ImGui::TextColored(ImVec4(1, 0.45f, 0.4f, 1), "%s", e.c_str());
            if (!rerr.empty()) ImGui::TextColored(ImVec4(1, 0.45f, 0.4f, 1), "%s", rerr.c_str());
        }
        ImGui::EndChild();
    }
    ImGui::End();

    if (graph_.showCode) {
        ImGui::SetNextWindowSize(ImVec2(640, 560), ImGuiCond_FirstUseEver);
        if (DockBegin("Generated Shader Code", &graph_.showCode) &&
            !ToolkitWindow("Generated Shader Code", [this](UITKForm& f) { BuildShaderCodeUI(f); })) {
            if (ImGui::SmallButton("Copy")) ImGui::SetClipboardText(graph_.code.c_str());
            ImGui::BeginChild("##code", ImVec2(0, 0), ImGuiChildFlags_Borders, ImGuiWindowFlags_HorizontalScrollbar);
            ImGui::TextUnformatted(graph_.code.c_str());
            ImGui::EndChild();
        }
        ImGui::End();
    }
    if (!graph_.open && graph_.dirty) SaveShaderGraph();   // closing keeps the work
}

// ============================================================================
// Shader Graph on UI Toolkit: toolbar strip, blackboard (graph settings, properties, keywords), node inspector and
// the generated-code window. The node canvas and the 3D previews (render targets) stay immediate-mode.
// ============================================================================
namespace {
const char* kGraphUss = R"USS(
.sg-bar { flex-direction: row; align-items: center; flex-grow: 1; padding: 0 4px; background-color: #26262A; }
.sg-bar .unity-button { min-height: 20px; margin: 0 2px; padding: 0 8px; flex-shrink: 0; }
.sg-bar .unity-toggle { margin: 0 6px 0 4px; flex-grow: 0; flex-shrink: 0; }
.sg-bar .unity-toggle .unity-toggle__input { flex-grow: 0; }
.sg-path { color: #B8B8C0; padding: 0 8px 0 2px; flex-shrink: 1; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.sg-panel { flex-grow: 1; background-color: #1E1E21; border-width: 1px; border-color: #1A1A1C; }
.sg-panel .unity-base-field__label { width: 80px; min-width: 50px; }
.sg-title { -unity-font-style: bold; padding: 6px 4px 2px 4px; color: #C8C8D0; border-bottom-width: 1px; border-color: #34343A; margin-bottom: 3px; }
.sg-row { flex-direction: row; align-items: center; flex-shrink: 0; margin: 1px 0; }
.sg-row > .unity-base-field { flex-grow: 1; flex-shrink: 1; min-width: 30px; margin: 0 2px; }
.sg-row .unity-base-field__label { width: auto; min-width: 0; }
.sg-row .unity-toggle { flex-grow: 0; }
.sg-error { color: #FF7366; white-space: normal; padding: 2px 4px; }
.sg-body .unity-text-input { min-height: 110px; }
.sg-code { flex-grow: 1; background-color: #1E1E21; }
.sg-code__text { white-space: pre; padding: 4px; }
)USS";

void UseGraphStyles(UITKForm& f) {
    static std::shared_ptr<uitk::StyleSheet> sheet = uitk::StyleSheet::Parse(kGraphUss, "builtin:shadergraph.uss");
    f.Root()->AddStyleSheet(sheet);
}

const char* kSgTypes[] = {"Float", "Range", "Int", "Color", "Vector", "Texture"};
}  // namespace

void EditorApp::BuildShaderGraphToolbarUI(UITKForm& f) {
    using namespace uitk;
    UseGraphStyles(f);
    f.BeginBox("sg-bar");
    f.Dyn([this] { return graph_.path + (graph_.dirty ? " *" : ""); }, "sg-path");
    f.Btn("Save", [this] { SaveShaderGraph(); });
    f.EnableIf(f.Btn("Undo", [this] { graph_.wantUndo = true; }), [this] { return !graph_.undo.empty(); });
    f.EnableIf(f.Btn("Redo", [this] { graph_.wantRedo = true; }), [this] { return !graph_.redo.empty(); });
    f.BoolAt("", [this]() -> bool& { return graph_.showCode; })->SetText("Generated Code");
    f.End();
}

void EditorApp::BuildShaderGraphBlackboardUI(UITKForm& f) {
    using namespace uitk;
    UseGraphStyles(f);
    auto edit = [this] { graphValueEdit_ = true; };
    auto commit = [this] { GraphCommit(); };
    // Properties drag onto the canvas to create Property nodes.
    if (UITKWindow* w = uitkWindows_["Shader Graph Blackboard"].get())
        w->Host()->dragSource = [](VisualElement* pressed, UIToolkitHost::DragPayload& out) {
            for (VisualElement* e = pressed; e; e = e->Parent())
                if (e->userJson.is_object() && e->userJson.contains("sgProperty")) {
                    std::string name = e->userJson["sgProperty"].get<std::string>();
                    out.type = "SG_PROPERTY";
                    out.data.assign(name.begin(), name.end());
                    out.data.push_back(0);
                    out.label = name;
                    return true;
                }
            return false;
        };
    f.BeginScroll("sg-panel");
    f.Rebuilding([this] {
        ShaderGraph& g = graph_.graph;
        std::string k = std::to_string(g.subgraph) + "|" + std::to_string(g.properties.size()) + "|";
        for (auto& p : g.properties) k += p.name + std::to_string((int)p.type) + ",";
        k += "|";
        for (auto& kw : g.keywords) k += kw.name + ",";
        return k;
    }, [this, edit, commit](UITKForm& b) {
        ShaderGraph& g = graph_.graph;
        if (!g.subgraph) {
            b.Text("Graph", "sg-title");
            b.Choice("Target", [] { return std::vector<std::string>{"Lit", "Unlit"}; }, [this] { return graph_.graph.target == "Unlit" ? 1 : 0; },
                     [this, commit](int i) { graph_.graph.target = i == 1 ? "Unlit" : "Lit"; commit(); });
            b.ChoiceAt("Cull", {"Off", "Front", "Back"}, [this]() -> int& { return graph_.graph.cull; }, commit);
            b.BoolAt("Transparent", [this]() -> bool& { return graph_.graph.transparent; }, commit);
            b.BoolAt("Alpha Clip", [this]() -> bool& { return graph_.graph.alphaClip; }, commit);
            b.Note("Pipeline: built-in forward");
        }
        b.Text(g.subgraph ? "Inputs" : "Properties", "sg-title");
        for (size_t i = 0; i < g.properties.size(); ++i) {
            auto P = [this, i]() -> SGProperty& { return graph_.graph.properties[i]; };
            Foldout* fold = b.BeginSection(P().name + "  (" + kSgTypes[(int)P().type] + ")", false);
            fold->toggle->userJson["sgProperty"] = P().name;
            fold->toggle->tooltip = "Drag onto the canvas to create a Property node";
            b.TextIn("Name", [P] { return P().name; }, [this, P, commit](const std::string& v) {
                if (v.empty()) return;
                for (auto& n : graph_.graph.nodes)
                    if (n.type == "Property" && n.params.value("property", std::string()) == P().name) n.params["property"] = v;
                P().name = v;
                commit();
            });
            b.TextAt("Display", [P]() -> std::string& { return P().display; }, edit);
            b.Choice("Type", [this] {
                std::vector<std::string> t(kSgTypes, kSgTypes + (graph_.graph.subgraph ? 5 : 6));
                return t;
            }, [P] { return (int)P().type; }, [P, commit](int t) { P().type = (ShaderProperty::Type)t; commit(); });
            switch (P().type) {
                case ShaderProperty::Color: b.ColorAt("Default", [P] { return P().value; }, true, edit); break;
                case ShaderProperty::Vector: b.VectorAt("Default", 4, [P] { return P().value; }, edit); break;
                case ShaderProperty::Range:
                    b.VectorAt("Min / Max", 2, [P] { return &P().min; }, edit);
                    b.FloatAt("Default", [P]() -> float& { return P().value[0]; }, edit);
                    break;
                case ShaderProperty::Texture: {
                    static const std::vector<std::string> defs = {"white", "black", "gray", "bump"};
                    b.Choice("Default", [] { return defs; }, [P] {
                        auto it = std::find(defs.begin(), defs.end(), P().texture);
                        return it == defs.end() ? 0 : (int)(it - defs.begin());
                    }, [P, commit](int d) { P().texture = defs[(size_t)d]; commit(); });
                    break;
                }
                default: b.FloatAt("Default", [P]() -> float& { return P().value[0]; }, edit); break;
            }
            b.Btn("Remove", [this, i, commit] {
                auto& ps = graph_.graph.properties;
                if (i < ps.size()) { ps.erase(ps.begin() + (long)i); commit(); }
            }, "ed-mini");
            b.End();
        }
        Button* add = b.Btn("+ Property", nullptr);
        add->clicked = [this, add, commit] {
            std::vector<MenuItem> items;
            for (int t = 0; t < (graph_.graph.subgraph ? 5 : 6); ++t)
                items.push_back({kSgTypes[t], [this, t, commit] {
                    ShaderGraph& gg = graph_.graph;
                    SGProperty p;
                    std::string base = gg.subgraph ? "In" : std::string("_") + kSgTypes[t];
                    p.name = base;
                    for (int k = 1; std::any_of(gg.properties.begin(), gg.properties.end(), [&](auto& q) { return q.name == p.name; }); ++k) p.name = base + std::to_string(k);
                    p.display = p.name;
                    p.type = (ShaderProperty::Type)t;
                    if (t == ShaderProperty::Color) p.value[0] = p.value[1] = p.value[2] = p.value[3] = 1;
                    gg.properties.push_back(p);
                    commit();
                }});
            Rect wb = add->WorldBound();
            ShowMenu(*add->GetPanel(), {wb.x, wb.Bottom()}, items);
        };
        b.Text("Keywords", "sg-title");
        for (size_t i = 0; i < g.keywords.size(); ++i) {
            std::string name = g.keywords[i].name;
            b.BeginRow("sg-row");
            Toggle* on = b.Bool("", [this, name] {
                auto& pk = graph_.previewKeywords;
                return std::find(pk.begin(), pk.end(), name) != pk.end();
            }, [this, name](bool v) {
                auto& pk = graph_.previewKeywords;
                if (v) pk.push_back(name);
                else pk.erase(std::remove(pk.begin(), pk.end(), name), pk.end());
                ++graph_.version;
            });
            on->tooltip = "Enabled in the preview";
            b.Text(name, "ed-cell ed-cell--grow");
            b.Btn("x", [this, i, commit] {
                auto& kws = graph_.graph.keywords;
                if (i < kws.size()) { kws.erase(kws.begin() + (long)i); commit(); }
            }, "ed-mini");
            b.End();
        }
        TextField* kw = b.Add<TextField>();
        kw->input->placeholder = "NEW_KEYWORD";
        kw->input->onCommit = [this, kw, commit] {
            std::string v = kw->Value();
            for (auto& c : v) c = (char)std::toupper((unsigned char)c);
            if (v.empty()) return;
            graph_.graph.keywords.push_back({v, false});
            kw->SetValue("", false);
            commit();
        };
    });
    f.End();
}

void EditorApp::BuildShaderGraphInspectorUI(UITKForm& f) {
    using namespace uitk;
    UseGraphStyles(f);
    auto edit = [this] { graphValueEdit_ = true; };
    auto commit = [this] { GraphCommit(); };
    f.BeginScroll("sg-panel");
    f.Rebuilding([this] {
        ShaderGraph& g = graph_.graph;
        std::string k = std::to_string(graph_.selected) + "|" + std::to_string(graph_.previewNode) + "|";
        if (SGNode* n = g.Find(graph_.selected)) {
            k += n->type + "|" + n->params.value("mode", std::string()) + "|" + std::to_string(g.Outputs(*n).size());
            for (const char* key : {"inputs", "outputs"})
                if (n->params.contains(key) && n->params[key].is_array()) k += std::to_string(n->params[key].size());
        }
        for (auto& p : g.properties) k += "|" + p.name;
        for (auto& kw : g.keywords) k += "#" + kw.name;
        return k;
    }, [this, edit, commit](UITKForm& b) {
        ShaderGraph& g = graph_.graph;
        SGNode* node = g.Find(graph_.selected);
        if (!node) { b.Note("Select a node to edit it."); return; }
        int id = node->id;
        auto N = [this, id]() -> SGNode& {
            static SGNode none;
            SGNode* n = graph_.graph.Find(id);
            return n ? *n : none;
        };
        auto param = [N](const char* key) -> Json& { return N().params[key]; };
        b.Text(NodeTitle(g, *node), "sg-title");
        b.Note(node->type + " (node " + std::to_string(id) + ")");
        const std::string& type = node->type;
        auto vec = [&b, N, edit](const char* label, int dims, float d0) {
            auto buf = std::make_shared<std::array<float, 4>>();
            auto read = [N, buf, d0] {
                *buf = {d0, d0, d0, 1};
                Json& v = N().params["value"];
                if (v.is_array()) for (size_t i = 0; i < 4 && i < v.size(); ++i) (*buf)[i] = v[i].get<float>();
                return buf->data();
            };
            auto write = [N, buf, edit] {
                auto& v = *buf;
                N().params["value"] = Json::array({v[0], v[1], v[2], v[3]});
                edit();
            };
            if (dims == 4 && N().type == "Color") b.ColorAt(label, read, true, write);
            else b.VectorAt(label, dims, read, write);
        };
        if (type == "Float") {
            b.Number("Value", false, [N] { return N().params.value("value", 0.0); }, [N, edit](double v) { N().params["value"] = (float)v; edit(); });
        } else if (type == "Vector 2") vec("Value", 2, 0);
        else if (type == "Vector 3") vec("Value", 3, 0);
        else if (type == "Vector 4") vec("Value", 4, 0);
        else if (type == "Color") vec("Value", 4, 1);
        else if (type == "Position" || type == "Normal") {
            b.Choice("Space", [] { return std::vector<std::string>{"World", "Object"}; },
                     [N] { return N().params.value("space", std::string("World")) == "Object" ? 1 : 0; },
                     [N, commit](int s) { N().params["space"] = s ? "Object" : "World"; commit(); });
        } else if (type == "Swizzle") {
            b.TextIn("Mask", [N] { return N().params.value("mask", std::string("xyz")); }, [N, commit](const std::string& v) { N().params["mask"] = v; commit(); });
        } else if (type == "Property" || type == "Keyword") {
            bool prop = type == "Property";
            auto names = [this, prop] {
                std::vector<std::string> n;
                if (prop) for (auto& p : graph_.graph.properties) n.push_back(p.name);
                else for (auto& k : graph_.graph.keywords) n.push_back(k.name);
                return n;
            };
            std::string key = prop ? "property" : "keyword";
            b.Choice(prop ? "Property" : "Keyword", names, [N, names, key] {
                auto n = names();
                auto it = std::find(n.begin(), n.end(), N().params.value(key, std::string()));
                return it == n.end() ? -1 : (int)(it - n.begin());
            }, [N, names, key, commit](int i) {
                auto n = names();
                if (i >= 0 && i < (int)n.size()) { N().params[key] = n[(size_t)i]; commit(); }
            });
            if (!prop && g.keywords.empty()) b.Note("Add keywords on the left first.");
        } else if (type == "SubGraph") {
            auto subs = [this] {
                std::vector<std::pair<std::string, std::string>> out;
                for (auto& r : AssetDatabase::Get().All())
                    if (r.path.size() > 15 && r.path.compare(r.path.size() - 15, 15, ".shadersubgraph") == 0 && r.path != graph_.path)
                        out.push_back({r.path, r.guid.ToString()});
                return out;
            };
            b.Choice("Asset", [subs] {
                std::vector<std::string> n;
                for (auto& s : subs()) n.push_back(s.first);
                return n;
            }, [N, subs] {
                auto s = subs();
                for (size_t i = 0; i < s.size(); ++i) if (s[i].second == N().params.value("asset", std::string())) return (int)i;
                return -1;
            }, [N, subs, commit](int i) {
                auto s = subs();
                if (i >= 0 && i < (int)s.size()) { N().params["asset"] = s[(size_t)i].second; commit(); }
            });
        } else if (type == "SubgraphOutput" || type == "Custom Function") {
            if (type == "Custom Function") {
                b.TextIn("Name", [N] { return N().params.value("function", std::string("MyFunction")); },
                         [N, edit](const std::string& v) { N().params["function"] = v; edit(); });
                bool file = node->params.value("mode", std::string("String")) == "File";
                b.Choice("Mode", [] { return std::vector<std::string>{"String", "File"}; }, [N] { return N().params.value("mode", std::string("String")) == "File" ? 1 : 0; },
                         [N, commit](int m) { N().params["mode"] = m ? "File" : "String"; commit(); });
                if (file) {
                    b.TextIn("File", [N] { return N().params.value("file", std::string()); }, [N, edit](const std::string& v) { N().params["file"] = v; edit(); })
                        ->input->placeholder = "Assets/Shaders/My.hlsl";
                    b.Dyn([N] { return "The file defines: void " + N().params.value("function", std::string("MyFunction")) + "(inputs..., out outputs...)"; }, "ed-note");
                } else {
                    TextField* body = b.TextIn("", [N] { return N().params.value("body", std::string()); },
                                               [N, edit](const std::string& v) { N().params["body"] = v; edit(); });
                    body->input->multiline = true;
                    body->AddClass("unity-text-field--multiline");
                    body->AddClass("sg-body");
                }
            }
            auto ports = [&b, N, edit, commit](const char* key, const char* label) {
                b.Text(label, "sg-title");
                Json& list = N().params[key];
                if (!list.is_array()) list = Json::array();
                std::string k = key;
                for (size_t i = 0; i < list.size(); ++i) {
                    b.BeginRow("sg-row");
                    b.TextIn("", [N, k, i] { return N().params[k][i].value("name", std::string("Port")); },
                             [N, k, i, edit](const std::string& v) { N().params[k][i]["name"] = v; edit(); });
                    b.Choice("", [] { return std::vector<std::string>{"Float", "Vector2", "Vector3", "Vector4"}; },
                             [N, k, i] { return N().params[k][i].value("dims", 1) - 1; },
                             [N, k, i, commit](int d) { N().params[k][i]["dims"] = d + 1; commit(); });
                    b.Btn("x", [N, k, i, commit] {
                        Json& l = N().params[k];
                        if (i < l.size()) l.erase(i);
                        commit();
                    }, "ed-mini");
                    b.End();
                }
                std::string lab = label;
                b.Btn("+ " + lab, [N, k, lab, commit] {
                    Json& l = N().params[k];
                    l.push_back(Json::object({{"name", lab.substr(0, 3) + std::to_string(l.size())}, {"dims", 1}}));
                    commit();
                }, "ed-mini");
            };
            if (type == "Custom Function") { ports("inputs", "Inputs"); ports("outputs", "Outputs"); }
            else ports("outputs", "Outputs");
        }
        // Defaults of unconnected inputs (also edited by dragging the fields on the node).
        auto ins = g.Inputs(*node);
        bool header = false;
        for (size_t i = 0; i < ins.size(); ++i) {
            if (ins[i].dims <= 0 || !ins[i].special.empty()) continue;
            if (!header) { b.Text("Input Defaults", "sg-title"); header = true; }
            std::string key = "in." + ins[i].name;
            int dims = ins[i].dims;
            std::array<float, 4> def;
            std::memcpy(def.data(), ins[i].def, sizeof(float) * 4);
            auto buf = std::make_shared<std::array<float, 4>>();
            auto read = [N, buf, key, def] {
                *buf = def;
                Json& v = N().params[key];
                if (v.is_array()) for (size_t c = 0; c < 4 && c < v.size(); ++c) (*buf)[c] = v[c].get<float>();
                return buf->data();
            };
            auto write = [N, buf, key, dims, edit] {
                Json arr = Json::array();
                for (int c = 0; c < dims; ++c) arr.push_back((*buf)[(size_t)c]);
                N().params[key] = arr;
                edit();
            };
            VisualElement* field = dims == 1 ? (VisualElement*)b.FloatAt(ins[i].name, [read]() -> float& { return read()[0]; }, write)
                                             : (VisualElement*)b.VectorAt(ins[i].name, dims, read, write);
            int port = (int)i;
            b.ShowIf(field, [this, id, port] { return graph_.graph.InputEdge(id, port) == nullptr; });
        }
        auto outs = g.Outputs(*node);
        if (!outs.empty()) {
            b.BeginRow("sg-row");
            b.Btn("Preview this node", [this, id] { graph_.previewNode = id; graph_.previewPort = 0; });
            if (graph_.previewNode == id && outs.size() > 1) {
                std::vector<std::string> names;
                for (auto& o : outs) names.push_back(o.name);
                b.Choice("", [names] { return names; }, [this, names] { return std::min(graph_.previewPort, (int)names.size() - 1); },
                         [this](int p) { graph_.previewPort = p; });
            }
            b.End();
        }
    });
    // Previews (render targets) and errors.
    f.Imgui([this] { DrawShaderGraphPreviews(); });
    f.Rebuilding([this] {
        std::string k;
        for (auto& e : graph_.errors) k += e + "\n";
        return k + renderer_.ShaderError(graph_.path + "#main");
    }, [this](UITKForm& b) {
        std::string rerr = renderer_.ShaderError(graph_.path + "#main");
        if (graph_.errors.empty() && rerr.empty()) return;
        b.Text("Errors", "sg-title");
        for (auto& e : graph_.errors) b.Text(e, "sg-error");
        if (!rerr.empty()) b.Text(rerr, "sg-error");
    });
    f.End();
}

void EditorApp::BuildShaderCodeUI(UITKForm& f) {
    using namespace uitk;
    UseGraphStyles(f);
    f.BeginToolbar();
    f.Btn("Copy", [this] { ImGui::SetClipboardText(graph_.code.c_str()); });
    f.End();
    f.BeginScroll("sg-code");
    f.Dyn([this] { return graph_.code; }, "sg-code__text");
    f.End();
}

// The main and node previews of the side panel (render targets; drag the main preview to orbit).
void EditorApp::DrawShaderGraphPreviews() {
    ShaderGraph& g = graph_.graph;
    ImGuiIO& io = ImGui::GetIO();
    float ps = std::min(ImGui::GetContentRegionAvail().x - 8, 240.0f);
    if (ps < 16) return;
    ImGui::SeparatorText("Main Preview");
    RenderGraphPreview(false, graph_.mainRT, (int)ps);
    ImVec2 at = ImGui::GetCursorScreenPos();
    ImGui::Image((ImTextureID)(intptr_t)graph_.mainRT->srv.Get(), ImVec2(ps, ps));
    ImGui::SetCursorScreenPos(at);
    ImGui::InvisibleButton("##orbit", ImVec2(ps, ps));
    if (ImGui::IsItemActive() && ImGui::IsMouseDragging(ImGuiMouseButton_Left)) {
        graph_.yaw += io.MouseDelta.x * 0.5f;
        graph_.pitch = std::clamp(graph_.pitch + io.MouseDelta.y * 0.5f, -80.0f, 80.0f);
    }
    if (graph_.previewNode >= 0 && g.Find(graph_.previewNode)) {
        ImGui::SeparatorText(("Node Preview: " + NodeTitle(g, *g.Find(graph_.previewNode))).c_str());
        float s2 = ps * 0.6f;
        RenderGraphPreview(true, graph_.nodeRT, (int)s2);
        ImGui::Image((ImTextureID)(intptr_t)graph_.nodeRT->srv.Get(), ImVec2(s2, s2));
        ImGui::SameLine();
        if (ImGui::SmallButton("Close##np")) graph_.previewNode = -1;
    }
}

}  // namespace prism::editor
