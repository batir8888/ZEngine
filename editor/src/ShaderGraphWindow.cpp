// Shader Graph editor (FR-GFX-06): node canvas (pan, connect, move, delete), blackboard (graph settings,
// properties, keywords), node inspector, main / node previews, undo, generated code. Opens .shadergraph and
// .shadersubgraph assets.
#include "EditorApp.h"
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

void EditorApp::DrawShaderGraphWindow() {
    ImGui::SetNextWindowSize(ImVec2(1200, 720), ImGuiCond_FirstUseEver);
    std::string title = "Shader Graph###ShaderGraph";
    if (!ImGui::Begin(title.c_str(), &graph_.open, ImGuiWindowFlags_MenuBar | (graph_.dirty ? ImGuiWindowFlags_UnsavedDocument : 0))) {
        ImGui::End();
        return;
    }
    ShaderGraph& g = graph_.graph;
    if (graph_.lastState.is_null()) graph_.lastState = g.ToJson();
    bool focused = ImGui::IsWindowFocused(ImGuiFocusedFlags_RootAndChildWindows);
    ImGuiIO& io = ImGui::GetIO();

    // ---- menu bar ----
    if (ImGui::BeginMenuBar()) {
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
    if (ImGui::Button("+ Property")) ImGui::OpenPopup("##addprop");
    if (ImGui::BeginPopup("##addprop")) {
        for (int t = 0; t < (g.subgraph ? 5 : 6); ++t)
            if (ImGui::MenuItem(kTypes[t])) {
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
        ImGui::EndPopup();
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

    // ---- canvas ----
    float rightW = 290;
    ImVec2 avail = ImGui::GetContentRegionAvail();
    ImGui::BeginChild("##canvas", ImVec2(avail.x - rightW - 8, 0), ImGuiChildFlags_Borders, ImGuiWindowFlags_NoScrollbar | ImGuiWindowFlags_NoMove);
    ImDrawList* dl = ImGui::GetWindowDrawList();
    ImVec2 c0 = ImGui::GetCursorScreenPos(), csize = ImGui::GetContentRegionAvail();
    ImVec2 origin(c0.x + graph_.pan.x, c0.y + graph_.pan.y);
    dl->AddRectFilled(c0, ImVec2(c0.x + csize.x, c0.y + csize.y), IM_COL32(28, 29, 33, 255));
    for (float x = std::fmod(graph_.pan.x, 32.0f); x < csize.x; x += 32) dl->AddLine(ImVec2(c0.x + x, c0.y), ImVec2(c0.x + x, c0.y + csize.y), IM_COL32(40, 42, 47, 255));
    for (float y = std::fmod(graph_.pan.y, 32.0f); y < csize.y; y += 32) dl->AddLine(ImVec2(c0.x, c0.y + y), ImVec2(c0.x + csize.x, c0.y + y), IM_COL32(40, 42, 47, 255));
    ImGui::InvisibleButton("##bg", csize, ImGuiButtonFlags_MouseButtonLeft | ImGuiButtonFlags_MouseButtonRight | ImGuiButtonFlags_MouseButtonMiddle);
    bool canvasHovered = ImGui::IsItemHovered();
    if (ImGui::BeginDragDropTarget()) {
        if (const ImGuiPayload* pl = ImGui::AcceptDragDropPayload("SG_PROPERTY")) {
            int id = g.AddNode("Property", io.MousePos.x - origin.x, io.MousePos.y - origin.y);
            g.Find(id)->params["property"] = (const char*)pl->Data;
            GraphCommit();
        }
        ImGui::EndDragDropTarget();
    }
    if (canvasHovered && (ImGui::IsMouseDragging(ImGuiMouseButton_Middle) || (ImGui::IsMouseDragging(ImGuiMouseButton_Right) && graph_.dragFromNode < 0))) {
        graph_.pan.x += io.MouseDelta.x;
        graph_.pan.y += io.MouseDelta.y;
        graph_.panned = true;
    }
    if (canvasHovered && ImGui::IsMouseClicked(ImGuiMouseButton_Left)) graph_.selected = -1;
    if (canvasHovered && ImGui::IsMouseReleased(ImGuiMouseButton_Right) && !graph_.panned) {
        graph_.addAt = ImVec2(io.MousePos.x - origin.x, io.MousePos.y - origin.y);
        graph_.search[0] = 0;
        ImGui::OpenPopup("##addnode");
    }
    if (ImGui::IsMouseReleased(ImGuiMouseButton_Right)) graph_.panned = false;

    auto portPos = [&](const SGNode& n, int port, bool output) {
        return ImVec2(origin.x + n.x + (output ? kNodeWidth : 0), origin.y + n.y + kTitleH + port * kRowH + kRowH * 0.5f + 3);
    };
    // Links.
    for (const SGEdge& e : g.edges) {
        const SGNode* a = g.Find(e.fromNode);
        const SGNode* b = g.Find(e.toNode);
        if (!a || !b) continue;
        ImVec2 p0 = portPos(*a, e.fromPort, true), p1 = portPos(*b, e.toPort, false);
        auto outs = g.Outputs(*a);
        ImU32 col = e.fromPort < (int)outs.size() ? PortColor(outs[e.fromPort].dims) : IM_COL32(200, 200, 200, 255);
        float dx = std::max(40.0f, std::fabs(p1.x - p0.x) * 0.5f);
        dl->AddBezierCubic(p0, ImVec2(p0.x + dx, p0.y), ImVec2(p1.x - dx, p1.y), p1, col, 2.5f);
    }
    // Nodes.
    int hoveredOutNode = -1, hoveredOutPort = -1, hoveredInNode = -1, hoveredInPort = -1;
    int deleteNode = -1;
    for (size_t ni = 0; ni < g.nodes.size(); ++ni) {
        SGNode& n = g.nodes[ni];
        ImGui::PushID(n.id);
        auto ins = g.Inputs(n);
        auto outs = g.Outputs(n);
        float h = NodeHeight(g, n);
        ImVec2 a(origin.x + n.x, origin.y + n.y), b(a.x + kNodeWidth, a.y + h);
        bool sel = graph_.selected == n.id;
        dl->AddRectFilled(a, b, IM_COL32(48, 50, 56, 245), 6);
        dl->AddRectFilled(a, ImVec2(b.x, a.y + kTitleH), CategoryColor(n.type), 6, ImDrawFlags_RoundCornersTop);
        dl->AddRect(a, b, sel ? IM_COL32(255, 200, 80, 255) : IM_COL32(20, 20, 24, 255), 6, 0, sel ? 2.0f : 1.0f);
        std::string title = NodeTitle(g, n);
        dl->AddText(ImVec2(a.x + 8, a.y + 4), IM_COL32(240, 240, 245, 255), title.c_str());
        if (graph_.previewNode == n.id) dl->AddText(ImVec2(b.x - 18, a.y + 4), IM_COL32(255, 220, 120, 255), "P");
        // Title bar: select and move.
        ImGui::SetCursorScreenPos(a);
        ImGui::InvisibleButton("##title", ImVec2(kNodeWidth, kTitleH));
        if (ImGui::IsItemActivated()) graph_.selected = n.id;
        if (ImGui::IsItemActive() && ImGui::IsMouseDragging(ImGuiMouseButton_Left)) { n.x += io.MouseDelta.x; n.y += io.MouseDelta.y; graph_.moved = true; }
        if (ImGui::IsItemDeactivated() && graph_.moved) { graph_.moved = false; GraphCommit(); }
        if (ImGui::BeginPopupContextItem("##nodectx")) {
            graph_.selected = n.id;
            if (!outs.empty() && ImGui::MenuItem("Preview this node")) { graph_.previewNode = n.id; graph_.previewPort = 0; }
            if (n.type != "Master" && n.type != "SubgraphOutput" && ImGui::MenuItem("Delete", "Del")) deleteNode = n.id;
            if (n.type != "Master" && n.type != "SubgraphOutput" && ImGui::MenuItem("Duplicate")) {
                int id = g.AddNode(n.type, n.x + 30, n.y + 30);
                g.Find(id)->params = g.nodes[ni].params;
                GraphCommit();
                ImGui::EndPopup();
                ImGui::PopID();
                break;   // nodes moved in memory
            }
            ImGui::EndPopup();
        }
        // Inputs (with inline defaults when not connected).
        for (size_t i = 0; i < ins.size(); ++i) {
            ImVec2 pp = portPos(n, (int)i, false);
            bool connected = g.InputEdge(n.id, (int)i) != nullptr;
            ImU32 pc = PortColor(ins[i].dims);
            if (connected) dl->AddCircleFilled(pp, 5, pc);
            else dl->AddCircle(pp, 5, pc, 12, 1.5f);
            dl->AddText(ImVec2(pp.x + 9, pp.y - 7), IM_COL32(210, 210, 215, 255), ins[i].name.c_str());
            ImGui::SetCursorScreenPos(ImVec2(pp.x - 7, pp.y - 7));
            ImGui::InvisibleButton(("##in" + std::to_string(i)).c_str(), ImVec2(14, 14));
            if (ImGui::IsItemHovered()) { hoveredInNode = n.id; hoveredInPort = (int)i; }
            if (ImGui::IsItemActivated() && connected) {
                // Pick an existing link up from its input end.
                const SGEdge* e = g.InputEdge(n.id, (int)i);
                graph_.dragFromNode = e->fromNode;
                graph_.dragFromPort = e->fromPort;
                g.edges.erase(std::remove_if(g.edges.begin(), g.edges.end(), [&](const SGEdge& x) { return x.toNode == n.id && x.toPort == (int)i; }), g.edges.end());
                GraphCommit();
            }
            if (!connected && ins[i].dims > 0 && ins[i].special.empty()) {
                std::string key = "in." + ins[i].name;
                int d = ins[i].dims < 0 ? 1 : ins[i].dims;
                float v[4];
                std::memcpy(v, ins[i].def, sizeof(v));
                if (n.params.contains(key) && n.params[key].is_array())
                    for (size_t c = 0; c < 4 && c < n.params[key].size(); ++c) v[c] = n.params[key][c].get<float>();
                float tw = ImGui::CalcTextSize(ins[i].name.c_str()).x;
                // The field fills the row up to the node's edge (or up to the middle when an output shares the row).
                float start = pp.x + 14 + tw, end = origin.x + n.x + (i < outs.size() ? kNodeWidth * 0.5f : kNodeWidth - 6);
                if (end - start < 24) continue;
                ImGui::SetCursorScreenPos(ImVec2(start, pp.y - 8));
                ImGui::SetNextItemWidth(end - start);
                ImGui::PushStyleVar(ImGuiStyleVar_FramePadding, ImVec2(2, 0));
                bool edited = d == 1 ? ImGui::DragFloat("##def", v, 0.01f, 0, 0, "%.2f") : d == 2 ? ImGui::DragFloat2("##def", v, 0.01f, 0, 0, "%.1f")
                            : d == 3 ? ImGui::DragFloat3("##def", v, 0.01f, 0, 0, "%.1f") : ImGui::DragFloat4("##def", v, 0.01f, 0, 0, "%.1f");
                ImGui::PopStyleVar();
                if (edited) {
                    Json arr = Json::array();
                    for (int c = 0; c < d; ++c) arr.push_back(v[c]);
                    n.params[key] = arr;
                    changed = true;
                }
            }
        }
        // Outputs.
        for (size_t o = 0; o < outs.size(); ++o) {
            ImVec2 pp = portPos(n, (int)o, true);
            dl->AddCircleFilled(pp, 5, PortColor(outs[o].dims));
            ImVec2 ts = ImGui::CalcTextSize(outs[o].name.c_str());
            dl->AddText(ImVec2(pp.x - 9 - ts.x, pp.y - 7), IM_COL32(210, 210, 215, 255), outs[o].name.c_str());
            ImGui::SetCursorScreenPos(ImVec2(pp.x - 7, pp.y - 7));
            ImGui::InvisibleButton(("##out" + std::to_string(o)).c_str(), ImVec2(14, 14));
            if (ImGui::IsItemHovered()) { hoveredOutNode = n.id; hoveredOutPort = (int)o; }
            if (ImGui::IsItemActivated()) { graph_.dragFromNode = n.id; graph_.dragFromPort = (int)o; }
        }
        ImGui::PopID();
    }
    // Link being dragged.
    if (graph_.dragFromNode >= 0) {
        if (const SGNode* a = g.Find(graph_.dragFromNode)) {
            ImVec2 p0 = portPos(*a, graph_.dragFromPort, true), p1 = io.MousePos;
            float dx = std::max(40.0f, std::fabs(p1.x - p0.x) * 0.5f);
            dl->AddBezierCubic(p0, ImVec2(p0.x + dx, p0.y), ImVec2(p1.x - dx, p1.y), p1, IM_COL32(255, 255, 255, 200), 2.0f);
        }
        if (ImGui::IsMouseReleased(ImGuiMouseButton_Left)) {
            if (hoveredInNode >= 0) {
                if (g.Connect(graph_.dragFromNode, graph_.dragFromPort, hoveredInNode, hoveredInPort)) GraphCommit();
                else SetStatus("Cannot connect these ports (type mismatch or cycle)");
            } else if (canvasHovered || hoveredOutNode < 0) {
                // Dropped on empty space: offer to create a node connected to this output.
                graph_.addAt = ImVec2(io.MousePos.x - origin.x, io.MousePos.y - origin.y);
                graph_.connectFromNode = graph_.dragFromNode;
                graph_.connectFromPort = graph_.dragFromPort;
                graph_.search[0] = 0;
                ImGui::OpenPopup("##addnode");
            }
            graph_.dragFromNode = -1;
        }
    }
    if (focused && graph_.selected >= 0 && ImGui::IsKeyPressed(ImGuiKey_Delete, false) && !io.WantTextInput) deleteNode = graph_.selected;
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
            ImGui::CloseCurrentPopup();
        }
        ImGui::EndPopup();
    } else {
        graph_.connectFromNode = -1;
    }
    dl->AddText(ImVec2(c0.x + 8, c0.y + csize.y - 20), IM_COL32(120, 120, 130, 255),
                "Right-click: add node   Drag output -> input: connect   Middle/right drag: pan   Del: delete");
    ImGui::EndChild();
    ImGui::SameLine();

    // ---- inspector and previews ----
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
    if (changed) { graph_.dirty = true; ++graph_.version; }
    if (changed || graph_.pendingCommit) {
        // Value edits become one undo step when the mouse is released.
        graph_.pendingCommit = true;
        if (!ImGui::IsMouseDown(ImGuiMouseButton_Left) && !io.WantTextInput) { graph_.pendingCommit = false; GraphCommit(); }
    }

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
    ImGui::End();

    if (graph_.showCode) {
        ImGui::SetNextWindowSize(ImVec2(640, 560), ImGuiCond_FirstUseEver);
        if (ImGui::Begin("Generated Shader Code", &graph_.showCode)) {
            if (ImGui::SmallButton("Copy")) ImGui::SetClipboardText(graph_.code.c_str());
            ImGui::BeginChild("##code", ImVec2(0, 0), ImGuiChildFlags_Borders, ImGuiWindowFlags_HorizontalScrollbar);
            ImGui::TextUnformatted(graph_.code.c_str());
            ImGui::EndChild();
        }
        ImGui::End();
    }
    if (!graph_.open && graph_.dirty) SaveShaderGraph();   // closing keeps the work
}

}  // namespace prism::editor
