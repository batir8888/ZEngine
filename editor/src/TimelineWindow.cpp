// Timeline editor (FR-ANM-05): tracks with bindings, clips (move, trim, ease, assets, custom fields), markers,
// time ruler and scrubbing with edit-mode preview (the scene is restored when the preview ends).
#include "EditorApp.h"
#include "DockUITK.h"
#include "MenuAdapter.h"
#include "EditorUtil.h"
#include "imgui.h"

#include <cmath>

namespace prism::editor {

namespace {
constexpr float kHeaderW = 230.0f, kTrackH = 46.0f, kRulerH = 24.0f;

ImU32 TrackColor(const std::string& type, const Json& custom) {
    if (type == "Animation") return IM_COL32(70, 120, 200, 255);
    if (type == "Audio") return IM_COL32(220, 150, 50, 255);
    if (type == "Activation") return IM_COL32(80, 170, 90, 255);
    if (type == "Control") return IM_COL32(150, 90, 190, 255);
    if (type == "Signal") return IM_COL32(200, 80, 80, 255);
    if (custom.is_array())
        for (auto& t : custom)
            if (t.value("name", std::string()) == type && t.contains("color"))
                return IM_COL32((int)(t["color"][0].get<float>() * 255), (int)(t["color"][1].get<float>() * 255), (int)(t["color"][2].get<float>() * 255), 255);
    return IM_COL32(120, 120, 140, 255);
}

// The component a track binds to (empty: any GameObject).
std::string BindingComponent(const std::string& type, const Json& custom) {
    if (type == "Animation") return "Animator";
    if (type == "Audio") return "AudioSource";
    if (type == "Activation" || type == "Signal" || type == "Control") return "";
    if (custom.is_array())
        for (auto& t : custom)
            if (t.value("name", std::string()) == type) {
                std::string b = t.value("binding", std::string());
                return b == "GameObject" || b == "Transform" ? std::string() : b;
            }
    return "";
}

double SnapTime(double t, double fps, bool snap) {
    if (!snap || fps <= 0) return std::max(0.0, t);
    return std::max(0.0, std::round(t * fps) / fps);
}
}  // namespace

PlayableDirector* EditorApp::TimelineDirector() {
    Scene& scene = Engine::Get().GetScene();
    if (GameObject* go = scene.Find(timeline_.directorObject))
        if (auto* d = go->GetComponent<PlayableDirector>()) return d;
    return nullptr;
}

void EditorApp::TimelineLoad() {
    auto& db = AssetDatabase::Get();
    std::string text;
    timeline_.doc = Json();
    timeline_.loadedRef = timeline_.assetRef;
    if (timeline_.assetRef.empty()) return;
    if (ReadTextFile(db.AbsolutePath(db.PathFromRef(timeline_.assetRef)), text)) timeline_.doc = Json::parse(text, nullptr, false);
    if (!timeline_.doc.is_object()) timeline_.doc = Json::object({{"format", "prism.timeline"}, {"version", 1}, {"frameRate", 60}, {"tracks", Json::array()}});
    if (!timeline_.doc.contains("tracks")) timeline_.doc["tracks"] = Json::array();
}

void EditorApp::TimelineSave() {
    auto& db = AssetDatabase::Get();
    if (timeline_.assetRef.empty() || !timeline_.doc.is_object()) return;
    WriteTextFile(db.AbsolutePath(db.PathFromRef(timeline_.assetRef)), timeline_.doc.dump(2) + "\n");
    timeline_.dirtyDoc = false;
    if (timeline_.preview) TimelinePreviewAt(timeline_.time, true);
}

double EditorApp::TimelineDuration() const {
    double d = timeline_.doc.is_object() ? timeline_.doc.value("duration", 0.0) : 0.0;
    if (d > 0) return d;
    if (timeline_.doc.is_object() && timeline_.doc.contains("tracks"))
        for (auto& t : timeline_.doc["tracks"]) {
            if (t.contains("clips")) for (auto& c : t["clips"]) d = std::max(d, c.value("start", 0.0) + c.value("duration", 1.0));
            if (t.contains("markers")) for (auto& m : t["markers"]) d = std::max(d, m.value("time", 0.0));
        }
    return d;
}

// Preview: the first evaluation remembers every object's state; StopTimelinePreview puts it back.
void EditorApp::TimelinePreviewAt(double time, bool rebuild) {
    Engine& e = Engine::Get();
    PlayableDirector* d = TimelineDirector();
    if (!d || e.State() != PlayState::Edit || !e.Scripts().Ready()) return;
    Scene& scene = e.GetScene();
    if (!timeline_.preview) {
        timeline_.snapshot.clear();
        for (GameObject* go : scene.Objects()) {
            TimelineState::Snap s;
            s.active = go->active;
            for (auto& c : go->Components()) {
                Json j = Json::object();
                JsonWriter w(j);
                c->Describe(w);
                s.props[c->id] = j;
            }
            timeline_.snapshot[go->id] = std::move(s);
        }
        timeline_.preview = true;
        timeline_.wasDirty = e.SceneDirty();
    }
    if (rebuild) e.Scripts().Call(Json::object({{"cmd", "timelinePreviewStop"}, {"director", d->id}}));
    e.Scripts().Call(Json::object({{"cmd", "timelinePreview"}, {"director", d->id}, {"time", time}}));
}

void EditorApp::StopTimelinePreview() {
    if (!timeline_.preview) return;
    Engine& e = Engine::Get();
    if (e.Scripts().Ready()) e.Scripts().Call(Json::object({{"cmd", "timelinePreviewStop"}}));
    Scene& scene = e.GetScene();
    for (auto& [id, snap] : timeline_.snapshot) {
        GameObject* go = scene.Find(id);
        if (!go) continue;
        go->active = snap.active;
        for (auto& [cid, props] : snap.props) {
            Component* c = scene.FindComponent(cid);
            if (!c) continue;
            JsonReader r(props);
            c->Describe(r);
        }
        go->transform->MarkDirty();
    }
    timeline_.snapshot.clear();
    timeline_.preview = false;
    timeline_.playing = false;
    if (!timeline_.wasDirty) e.ClearSceneDirty();
}

void EditorApp::DrawTimelineWindow() {
    ImGui::SetNextWindowSize(ImVec2(1100, 420), ImGuiCond_FirstUseEver);
    if (!DockBegin("Timeline", &showTimeline_)) {
        ImGui::End();
        if (!showTimeline_) StopTimelinePreview();
        return;
    }
    Engine& e = Engine::Get();
    Scene& scene = e.GetScene();
    auto& db = AssetDatabase::Get();
    ImGuiIO& io = ImGui::GetIO();

    // Follow the selection: a GameObject with a PlayableDirector, or a .timeline asset.
    if (GameObject* sel = scene.Find(selected_); sel && sel->GetComponent<PlayableDirector>() && sel->id != timeline_.directorObject && !timeline_.locked) {
        StopTimelinePreview();
        timeline_.directorObject = sel->id;
    }
    PlayableDirector* dir = TimelineDirector();
    std::string wantRef = dir ? dir->timeline : std::string();
    if (!dir && !selectedAsset_.empty())
        if (const AssetRecord* r = db.FindByPath(selectedAsset_); r && r->type == AssetType::Timeline) wantRef = r->guid.ToString();
    const bool uitk = uitkWindowsEnabled_;
    if (uitk && wantRef.empty()) {
        ToolkitWindow("Timeline Start", [this](UITKForm& f) { BuildTimelineEmptyUI(f); });
        ImGui::End();
        return;
    }
    if (wantRef.empty() && !dir) {
        ImGui::TextDisabled("Select a GameObject with a PlayableDirector (or a .timeline asset).");
        if (GameObject* sel = scene.Find(selected_)) {
            if (ImGui::Button(("Create Director and Timeline for '" + sel->name + "'").c_str())) {
                std::string path = db.UniquePath(currentFolder_, sel->name + " Timeline", ".timeline");
                WriteTextFile(db.AbsolutePath(path), "{\n  \"format\": \"prism.timeline\",\n  \"version\": 1,\n  \"frameRate\": 60,\n  \"tracks\": []\n}\n");
                db.Refresh();
                auto* d = static_cast<PlayableDirector*>(sel->AddComponent("PlayableDirector"));
                d->timeline = db.RefFromPath(path);
                timeline_.directorObject = sel->id;
                MarkChanged("Create Timeline");
            }
        }
        ImGui::End();
        return;
    }
    if (dir && wantRef.empty()) {
        if (ImGui::Button("Create Timeline Asset")) {
            std::string path = db.UniquePath(currentFolder_, dir->gameObject->name + " Timeline", ".timeline");
            WriteTextFile(db.AbsolutePath(path), "{\n  \"format\": \"prism.timeline\",\n  \"version\": 1,\n  \"frameRate\": 60,\n  \"tracks\": []\n}\n");
            db.Refresh();
            dir->timeline = db.RefFromPath(path);
            MarkChanged("Create Timeline");
        }
        ImGui::End();
        return;
    }
    timeline_.assetRef = wantRef;
    if (timeline_.loadedRef != timeline_.assetRef) { StopTimelinePreview(); TimelineLoad(); }
    if (!timeline_.doc.is_object()) { ImGui::End(); return; }
    if (e.Scripts().Ready() && timeline_.typesGen != e.Scripts().CodeGeneration()) {
        timeline_.typesGen = e.Scripts().CodeGeneration();
        timeline_.customTypes = e.Scripts().Call(Json::object({{"cmd", "timelineTypes"}}));
    }
    Json& doc = timeline_.doc;
    Json& tracks = doc["tracks"];
    double fps = doc.value("frameRate", 60.0);
    double duration = std::max(TimelineDuration(), 1.0);
    bool editMode = e.State() == PlayState::Edit;
    bool changed = false;

    // ---- toolbar (a UI Toolkit strip; below, the IMGUI version)
    if (uitk) ToolkitWindow("Timeline Toolbar", [this](UITKForm& f) { BuildTimelineToolbarUI(f); }, nullptr, 30);
    if (!uitk) {
        bool prev = timeline_.preview;
        ImGui::BeginDisabled(!dir || !editMode);
        if (ImGui::Checkbox("Preview", &prev)) {
            if (prev) TimelinePreviewAt(timeline_.time, false);
            else StopTimelinePreview();
        }
        ImGui::SameLine();
        if (ImGui::Button(timeline_.playing ? "Pause" : "Play")) {
            timeline_.playing = !timeline_.playing;
            if (timeline_.playing && !timeline_.preview) TimelinePreviewAt(timeline_.time, false);
        }
        ImGui::EndDisabled();
        ImGui::SameLine();
        if (ImGui::Button("|<")) { timeline_.time = 0; if (timeline_.preview) TimelinePreviewAt(0, false); }
        ImGui::SameLine();
        ImGui::SetNextItemWidth(90);
        double t = timeline_.time;
        if (ImGui::InputDouble("##time", &t, 0, 0, "%.3f s")) { timeline_.time = std::max(0.0, t); if (timeline_.preview) TimelinePreviewAt(timeline_.time, false); }
        ImGui::SameLine();
        ImGui::TextDisabled("frame %d / %.2f s", (int)std::round(timeline_.time * fps), TimelineDuration());
        ImGui::SameLine();
        ImGui::SetNextItemWidth(110);
        ImGui::SliderFloat("##zoom", &timeline_.pixelsPerSecond, 30, 600, "%.0f px/s", ImGuiSliderFlags_Logarithmic);
        ImGui::SameLine();
        ImGui::Checkbox("Snap", &timeline_.snap);
        ImGui::SameLine();
        ImGui::Checkbox("Lock", &timeline_.locked);
        if (ImGui::IsItemHovered()) ImGui::SetTooltip("Keep showing this director when the selection changes");
        ImGui::SameLine();
        if (ImGui::Button("+ Track")) menu::OpenPopup("##addtrack");
        if (menu::BeginPopup("##addtrack")) {
            std::vector<std::string> types = {"Animation", "Audio", "Activation", "Control", "Signal"};
            if (timeline_.customTypes.is_array()) for (auto& c : timeline_.customTypes) types.push_back(c.value("name", std::string()));
            for (auto& tt : types) {
                if (tt.empty() || !menu::MenuItem(tt.c_str())) continue;
                int id = 1;
                for (auto& tr : tracks) id = std::max(id, tr.value("id", 0) + 1);
                tracks.push_back(Json::object({{"id", id}, {"type", tt}, {"name", tt + " Track"}, {"clips", Json::array()}, {"markers", Json::array()}}));
                changed = true;
            }
            menu::EndPopup();
        }
        ImGui::SameLine();
        ImGui::TextDisabled("%s%s", db.PathFromRef(timeline_.assetRef).c_str(), dir ? ("  ->  " + dir->gameObject->name).c_str() : "  (no director: bindings unavailable)");
    }
    if (timeline_.playing && timeline_.preview) {
        timeline_.time += io.DeltaTime;
        if (timeline_.time > TimelineDuration()) timeline_.time = 0;
        TimelinePreviewAt(timeline_.time, false);
    }

    // ---- tracks and lanes ----
    float bottomH = 176;
    ImGui::BeginChild("##tl", ImVec2(0, -bottomH), ImGuiChildFlags_Borders, ImGuiWindowFlags_HorizontalScrollbar);
    ImDrawList* dl = ImGui::GetWindowDrawList();
    ImVec2 o = ImGui::GetCursorScreenPos();
    float pps = timeline_.pixelsPerSecond;
    float laneX = o.x + kHeaderW;
    float width = std::max(ImGui::GetContentRegionAvail().x, kHeaderW + (float)(duration + 2) * pps);
    float height = kRulerH + tracks.size() * kTrackH + 40;
    ImGui::Dummy(ImVec2(width, height));
    auto timeToX = [&](double tt) { return laneX + (float)tt * pps; };
    auto xToTime = [&](float x) { return std::max(0.0, (double)(x - laneX) / pps); };
    // Ruler.
    dl->AddRectFilled(ImVec2(laneX, o.y), ImVec2(o.x + width, o.y + kRulerH), IM_COL32(40, 42, 48, 255));
    double step = pps > 200 ? 0.1 : pps > 80 ? 0.5 : 1.0;
    for (double tt = 0; tt <= duration + 2; tt += step) {
        float x = timeToX(tt);
        bool major = std::fabs(std::fmod(tt + 1e-6, 1.0)) < 1e-3;
        dl->AddLine(ImVec2(x, o.y + (major ? 6 : 14)), ImVec2(x, o.y + kRulerH), IM_COL32(120, 120, 130, 255));
        if (major) {
            char b[16];
            std::snprintf(b, sizeof(b), "%gs", tt);
            dl->AddText(ImVec2(x + 3, o.y + 2), IM_COL32(170, 170, 180, 255), b);
        }
    }
    ImGui::SetCursorScreenPos(ImVec2(laneX, o.y));
    ImGui::InvisibleButton("##ruler", ImVec2(width - kHeaderW, kRulerH));
    if (ImGui::IsItemActive()) {
        timeline_.time = SnapTime(xToTime(io.MousePos.x), fps, timeline_.snap && !io.KeyAlt);
        if (dir && editMode) TimelinePreviewAt(timeline_.time, false);   // scrubbing previews
    }
    int removeTrack = -1;
    for (size_t ti = 0; ti < tracks.size(); ++ti) {
        Json& tr = tracks[ti];
        ImGui::PushID((int)ti);
        std::string type = tr.value("type", std::string("Animation"));
        float y = o.y + kRulerH + ti * kTrackH;
        ImU32 col = TrackColor(type, timeline_.customTypes);
        bool muted = tr.value("muted", false);
        // Header.
        dl->AddRectFilled(ImVec2(o.x, y), ImVec2(laneX - 2, y + kTrackH - 2), IM_COL32(45, 47, 53, 255));
        dl->AddRectFilled(ImVec2(o.x, y), ImVec2(o.x + 4, y + kTrackH - 2), col);
        ImGui::SetCursorScreenPos(ImVec2(o.x + 8, y + 2));
        ImGui::SetNextItemWidth(90);
        char nb[64];
        std::snprintf(nb, sizeof(nb), "%s", tr.value("name", type).c_str());
        if (ImGui::InputText("##name", nb, sizeof(nb), ImGuiInputTextFlags_EnterReturnsTrue)) { tr["name"] = nb; changed = true; }
        ImGui::SameLine();
        // Binding.
        std::string want = BindingComponent(type, timeline_.customTypes);
        std::string key = std::to_string(tr.value("id", 0));
        ObjectId bound = 0;
        if (dir && dir->bindings.contains(key) && dir->bindings[key].contains("$ref")) bound = dir->bindings[key]["$ref"].get<ObjectId>();
        GameObject* bgo = scene.Find(bound);
        ImGui::SetNextItemWidth(92);
        ImGui::BeginDisabled(!dir);
        if (ImGui::BeginCombo("##bind", bgo ? bgo->name.c_str() : "(none)")) {
            if (ImGui::Selectable("(none)", !bgo) && dir) { dir->bindings.erase(key); StopTimelinePreview(); MarkChanged("Timeline Binding"); }
            for (GameObject* go : scene.Objects()) {
                if (!want.empty() && !go->FindComponent(want)) continue;
                ImGui::PushID((int)go->id);
                if (ImGui::Selectable(go->name.c_str(), go == bgo) && dir) {
                    dir->bindings[key] = Json::object({{"$ref", go->id}});
                    StopTimelinePreview();
                    MarkChanged("Timeline Binding");
                }
                ImGui::PopID();
            }
            ImGui::EndCombo();
        }
        if (dir && ImGui::BeginDragDropTarget()) {   // drop an object from the Hierarchy to bind it
            if (const ImGuiPayload* pl = ImGui::AcceptDragDropPayload("PRISM_GO")) {
                ObjectId id = *(const ObjectId*)pl->Data;
                GameObject* go = scene.Find(id);
                if (go && (want.empty() || go->FindComponent(want))) {
                    dir->bindings[key] = Json::object({{"$ref", id}});
                    StopTimelinePreview();
                    MarkChanged("Timeline Binding");
                }
            }
            ImGui::EndDragDropTarget();
        }
        ImGui::EndDisabled();
        if (ImGui::IsItemHovered()) ImGui::SetTooltip("%s track bound to %s", type.c_str(), want.empty() ? "a GameObject" : want.c_str());
        ImGui::SetCursorScreenPos(ImVec2(o.x + 8, y + 24));
        if (ImGui::SmallButton(muted ? "M##m" : "m##m")) { tr["muted"] = !muted; changed = true; }
        if (ImGui::IsItemHovered()) ImGui::SetTooltip(muted ? "Muted (click to unmute)" : "Mute");
        ImGui::SameLine();
        if (ImGui::SmallButton("x##del")) removeTrack = (int)ti;
        ImGui::SameLine();
        ImGui::TextDisabled("%s", type.c_str());
        // Lane.
        dl->AddRectFilled(ImVec2(laneX, y), ImVec2(o.x + width, y + kTrackH - 2), muted ? IM_COL32(30, 30, 33, 255) : IM_COL32(34, 36, 41, 255));
        ImGui::SetCursorScreenPos(ImVec2(laneX, y));
        ImGui::InvisibleButton("##lane", ImVec2(width - kHeaderW, kTrackH - 2), ImGuiButtonFlags_MouseButtonRight);
        if (ImGui::IsItemClicked(ImGuiMouseButton_Right)) { timeline_.addTime = SnapTime(xToTime(io.MousePos.x), fps, timeline_.snap); menu::OpenPopup("##lanectx"); }
        if (ImGui::BeginDragDropTarget()) {
            if (const ImGuiPayload* pl = ImGui::AcceptDragDropPayload("PRISM_ASSET")) {
                std::string path((const char*)pl->Data);
                if (const AssetRecord* r = db.FindByPath(path)) {
                    double start = SnapTime(xToTime(io.MousePos.x), fps, timeline_.snap);
                    if ((type == "Animation" && r->type == AssetType::Animation) || (type == "Audio" && r->type == AssetType::Audio)) {
                        double len = 1;
                        if (r->type == AssetType::Animation) if (auto c = db.LoadAnimationClip(r->guid.ToString())) len = std::max(0.1f, c->length);
                        tr["clips"].push_back(Json::object({{"start", start}, {"duration", len}, {"asset", r->guid.ToString()},
                                                            {"name", Narrow(fs::path(Widen(path)).stem().wstring())}}));
                        changed = true;
                    }
                }
            }
            ImGui::EndDragDropTarget();
        }
        if (menu::BeginPopup("##lanectx")) {
            double at = timeline_.addTime;
            if (type == "Signal") {
                if (menu::MenuItem("Add Marker")) { tr["markers"].push_back(Json::object({{"time", at}, {"name", "Signal"}, {"method", ""}})); changed = true; }
            } else if (type == "Animation" || type == "Audio") {
                AssetType want2 = type == "Animation" ? AssetType::Animation : AssetType::Audio;
                menu::Caption("Add clip:");
                for (auto& r : db.All()) {
                    if (r.type != want2) continue;
                    if (menu::MenuItem(r.path.c_str())) {
                        double len = 1;
                        if (want2 == AssetType::Animation) if (auto c = db.LoadAnimationClip(r.guid.ToString())) len = std::max(0.1f, c->length);
                        tr["clips"].push_back(Json::object({{"start", at}, {"duration", len}, {"asset", r.guid.ToString()},
                                                            {"name", Narrow(fs::path(Widen(r.path)).stem().wstring())}}));
                        changed = true;
                    }
                }
            } else {
                if (menu::MenuItem("Add Clip")) {
                    tr["clips"].push_back(Json::object({{"start", at}, {"duration", 1.0}, {"name", type == "Activation" ? "Active" : type}, {"data", Json::object()}}));
                    changed = true;
                }
            }
            menu::EndPopup();
        }
        // Clips.
        Json& clips = tr["clips"];
        for (size_t ci = 0; clips.is_array() && ci < clips.size(); ++ci) {
            Json& c = clips[ci];
            ImGui::PushID((int)ci);
            double cs = c.value("start", 0.0), cd = c.value("duration", 1.0);
            float x0 = timeToX(cs), x1 = timeToX(cs + cd);
            bool sel = timeline_.selTrack == (int)ti && timeline_.selClip == (int)ci;
            ImU32 fill = sel ? IM_COL32(120, 160, 230, 255) : (col & 0x00FFFFFF) | 0xC0000000;
            dl->AddRectFilled(ImVec2(x0, y + 3), ImVec2(x1, y + kTrackH - 5), fill, 4);
            // Ease in / out ramps.
            double ei = c.value("easeIn", 0.0), eo = c.value("easeOut", 0.0);
            if (ei > 0) dl->AddTriangleFilled(ImVec2(x0, y + 3), ImVec2(timeToX(cs + ei), y + 3), ImVec2(x0, y + kTrackH - 5), IM_COL32(0, 0, 0, 70));
            if (eo > 0) dl->AddTriangleFilled(ImVec2(x1, y + 3), ImVec2(timeToX(cs + cd - eo), y + 3), ImVec2(x1, y + kTrackH - 5), IM_COL32(0, 0, 0, 70));
            dl->PushClipRect(ImVec2(x0, y), ImVec2(x1, y + kTrackH), true);
            dl->AddText(ImVec2(x0 + 5, y + 9), IM_COL32(245, 245, 250, 255), c.value("name", std::string("Clip")).c_str());
            dl->PopClipRect();
            // Body: move. Edges: trim.
            float edge = std::min(6.0f, (x1 - x0) * 0.25f);
            ImGui::SetCursorScreenPos(ImVec2(x0 + edge, y + 3));
            ImGui::InvisibleButton("##body", ImVec2(std::max(1.0f, x1 - x0 - edge * 2), kTrackH - 8));
            if (ImGui::IsItemActivated()) { timeline_.selTrack = (int)ti; timeline_.selClip = (int)ci; timeline_.selMarker = -1; timeline_.dragStart = cs; timeline_.dragMouse = io.MousePos.x; }
            if (ImGui::IsItemActive() && ImGui::IsMouseDragging(0, 1) && !tr.value("locked", false)) {
                c["start"] = SnapTime(timeline_.dragStart + (io.MousePos.x - timeline_.dragMouse) / pps, fps, timeline_.snap && !io.KeyAlt);
                timeline_.dragging = true;
            }
            ImGui::SetCursorScreenPos(ImVec2(x0, y + 3));
            ImGui::InvisibleButton("##l", ImVec2(edge, kTrackH - 8));
            if (ImGui::IsItemHovered() || ImGui::IsItemActive()) ImGui::SetMouseCursor(ImGuiMouseCursor_ResizeEW);
            if (ImGui::IsItemActive() && ImGui::IsMouseDragging(0, 1)) {
                double ns = std::min(SnapTime(xToTime(io.MousePos.x), fps, timeline_.snap && !io.KeyAlt), cs + cd - 1.0 / fps);
                c["clipIn"] = std::max(0.0, c.value("clipIn", 0.0) + (ns - cs) * c.value("speed", 1.0));
                c["duration"] = cd + (cs - ns);
                c["start"] = ns;
                timeline_.dragging = true;
            }
            ImGui::SetCursorScreenPos(ImVec2(x1 - edge, y + 3));
            ImGui::InvisibleButton("##r", ImVec2(edge, kTrackH - 8));
            if (ImGui::IsItemHovered() || ImGui::IsItemActive()) ImGui::SetMouseCursor(ImGuiMouseCursor_ResizeEW);
            if (ImGui::IsItemActive() && ImGui::IsMouseDragging(0, 1)) {
                c["duration"] = std::max(1.0 / fps, SnapTime(xToTime(io.MousePos.x), fps, timeline_.snap && !io.KeyAlt) - cs);
                timeline_.dragging = true;
            }
            ImGui::PopID();
        }
        // Markers.
        Json& markers = tr["markers"];
        for (size_t mi = 0; markers.is_array() && mi < markers.size(); ++mi) {
            Json& m = markers[mi];
            ImGui::PushID((int)mi + 10000);
            float x = timeToX(m.value("time", 0.0));
            float cy = y + kTrackH * 0.5f;
            bool sel = timeline_.selTrack == (int)ti && timeline_.selMarker == (int)mi;
            dl->AddQuadFilled(ImVec2(x, cy - 8), ImVec2(x + 7, cy), ImVec2(x, cy + 8), ImVec2(x - 7, cy), sel ? IM_COL32(255, 220, 120, 255) : IM_COL32(230, 110, 110, 255));
            dl->AddText(ImVec2(x + 9, cy - 7), IM_COL32(220, 220, 225, 255), m.value("name", std::string()).c_str());
            ImGui::SetCursorScreenPos(ImVec2(x - 8, cy - 9));
            ImGui::InvisibleButton("##mk", ImVec2(16, 18));
            if (ImGui::IsItemActivated()) { timeline_.selTrack = (int)ti; timeline_.selMarker = (int)mi; timeline_.selClip = -1; }
            if (ImGui::IsItemActive() && ImGui::IsMouseDragging(0, 1)) { m["time"] = SnapTime(xToTime(io.MousePos.x), fps, timeline_.snap && !io.KeyAlt); timeline_.dragging = true; }
            ImGui::PopID();
        }
        ImGui::PopID();
    }
    if (removeTrack >= 0) {
        if (dir) dir->bindings.erase(std::to_string(tracks[(size_t)removeTrack].value("id", 0)));
        tracks.erase((size_t)removeTrack);
        timeline_.selTrack = timeline_.selClip = timeline_.selMarker = -1;
        changed = true;
    }
    // Playhead.
    float px = timeToX(timeline_.time);
    dl->AddLine(ImVec2(px, o.y), ImVec2(px, o.y + height), IM_COL32(255, 80, 80, 255), 1.5f);
    dl->AddTriangleFilled(ImVec2(px - 6, o.y), ImVec2(px + 6, o.y), ImVec2(px, o.y + 8), IM_COL32(255, 80, 80, 255));
    if (timeline_.dragging && !ImGui::IsMouseDown(0)) { timeline_.dragging = false; changed = true; }
    ImGui::EndChild();

    // ---- inspector for the selected clip / marker ----
    bool edited = false;
    if (uitk) {
        ImVec2 avail = ImGui::GetContentRegionAvail();
        ToolkitWindow("Timeline Inspector", [this](UITKForm& f) { BuildTimelineInspectorUI(f); }, nullptr, avail.y, avail.x);
    } else {
        ImGui::BeginChild("##tlinspector", ImVec2(0, 0), ImGuiChildFlags_Borders);
        if (timeline_.selTrack >= 0 && timeline_.selTrack < (int)tracks.size()) {
            Json& tr = tracks[(size_t)timeline_.selTrack];
            std::string type = tr.value("type", std::string());
            if (timeline_.selClip >= 0 && timeline_.selClip < (int)tr["clips"].size()) {
                Json& c = tr["clips"][(size_t)timeline_.selClip];
                auto num = [&](const char* label, const char* key, double def, double minV) {
                    double v = c.value(key, def);
                    ImGui::AlignTextToFramePadding();
                    ImGui::TextUnformatted(label);
                    ImGui::SameLine();
                    ImGui::SetNextItemWidth(80);
                    if (ImGui::InputDouble((std::string("##") + key).c_str(), &v, 0, 0, "%.3f")) { c[key] = std::max(minV, v); edited = true; }
                };
                ImGui::Text("Clip");
                ImGui::SameLine();
                char nb[64];
                std::snprintf(nb, sizeof(nb), "%s", c.value("name", std::string()).c_str());
                ImGui::SetNextItemWidth(160);
                if (ImGui::InputText("##cname", nb, sizeof(nb))) { c["name"] = nb; edited = true; }
                ImGui::SameLine();
                if (ImGui::SmallButton("Delete Clip")) { tr["clips"].erase((size_t)timeline_.selClip); timeline_.selClip = -1; changed = true; }
                if (timeline_.selClip >= 0) {
                    num("Start", "start", 0, 0); ImGui::SameLine(); num("Duration", "duration", 1, 1.0 / fps); ImGui::SameLine();
                    num("Clip In", "clipIn", 0, 0); ImGui::SameLine(); num("Speed", "speed", 1, 0.01);
                    num("Ease In", "easeIn", 0, 0); ImGui::SameLine(); num("Ease Out", "easeOut", 0, 0);
                    if (type == "Animation" || type == "Audio") {
                        std::string cur = db.PathFromRef(c.value("asset", std::string()));
                        ImGui::SetNextItemWidth(320);
                        if (ImGui::BeginCombo("Asset", cur.empty() ? "(none)" : cur.c_str())) {
                            for (auto& r : db.All())
                                if (r.type == (type == "Animation" ? AssetType::Animation : AssetType::Audio) && ImGui::Selectable(r.path.c_str(), r.path == cur)) {
                                    c["asset"] = r.guid.ToString();
                                    edited = true;
                                }
                            ImGui::EndCombo();
                        }
                    } else if (type == "Control") {
                        GameObject* target = scene.Find(c.value("target", 0u));
                        ImGui::SetNextItemWidth(220);
                        if (ImGui::BeginCombo("Source Object", target ? target->name.c_str() : "(none)")) {
                            for (GameObject* go : scene.Objects()) {
                                ImGui::PushID((int)go->id);
                                if (ImGui::Selectable(go->name.c_str(), go == target)) { c["target"] = go->id; edited = true; }
                                ImGui::PopID();
                            }
                            ImGui::EndCombo();
                        }
                    } else if (timeline_.customTypes.is_array()) {
                        for (auto& ct : timeline_.customTypes) {
                            if (ct.value("name", std::string()) != type || !ct.contains("fields")) continue;
                            if (!c.contains("data") || !c["data"].is_object()) c["data"] = Json::object();
                            Json& data = c["data"];
                            for (auto& f : ct["fields"]) {
                                std::string fn = f.value("name", std::string()), ft = f.value("type", std::string());
                                ImGui::PushID(fn.c_str());
                                ImGui::SetNextItemWidth(160);
                                if (ft == "Single" || ft == "Double" || ft == "Int32") {
                                    float v = data.contains(fn) && data[fn].is_number() ? data[fn].get<float>() : 0.0f;
                                    if (ImGui::DragFloat(fn.c_str(), &v, 0.01f)) { data[fn] = ft == "Int32" ? Json((int)v) : Json(v); edited = true; }
                                } else if (ft == "Boolean") {
                                    bool v = data.value(fn, false);
                                    if (ImGui::Checkbox(fn.c_str(), &v)) { data[fn] = v; edited = true; }
                                } else if (ft == "Vector3" || ft == "Color") {
                                    float v[4] = {0, 0, 0, 1};
                                    if (data.contains(fn) && data[fn].is_array()) for (size_t k = 0; k < 4 && k < data[fn].size(); ++k) v[k] = data[fn][k].get<float>();
                                    bool ch = ft == "Color" ? ImGui::ColorEdit4(fn.c_str(), v) : ImGui::DragFloat3(fn.c_str(), v, 0.01f);
                                    if (ch) { data[fn] = ft == "Color" ? Json::array({v[0], v[1], v[2], v[3]}) : Json::array({v[0], v[1], v[2]}); edited = true; }
                                } else if (ft == "String") {
                                    char sb[128];
                                    std::snprintf(sb, sizeof(sb), "%s", data.value(fn, std::string()).c_str());
                                    if (ImGui::InputText(fn.c_str(), sb, sizeof(sb))) { data[fn] = sb; edited = true; }
                                } else {
                                    ImGui::TextDisabled("%s (%s): edit in the .timeline file", fn.c_str(), ft.c_str());
                                }
                                ImGui::PopID();
                            }
                        }
                    }
                }
            } else if (timeline_.selMarker >= 0 && timeline_.selMarker < (int)tr["markers"].size()) {
                Json& m = tr["markers"][(size_t)timeline_.selMarker];
                char b1[64], b2[64], b3[128];
                std::snprintf(b1, sizeof(b1), "%s", m.value("name", std::string()).c_str());
                std::snprintf(b2, sizeof(b2), "%s", m.value("method", std::string()).c_str());
                std::snprintf(b3, sizeof(b3), "%s", m.value("parameter", std::string()).c_str());
                ImGui::Text("Marker");
                ImGui::SetNextItemWidth(160);
                if (ImGui::InputText("Name", b1, sizeof(b1))) { m["name"] = b1; edited = true; }
                ImGui::SameLine();
                ImGui::SetNextItemWidth(160);
                if (ImGui::InputTextWithHint("Method", "(name)", b2, sizeof(b2))) { m["method"] = b2; edited = true; }
                ImGui::SameLine();
                ImGui::SetNextItemWidth(160);
                if (ImGui::InputText("Parameter", b3, sizeof(b3))) { m["parameter"] = b3; edited = true; }
                double t = m.value("time", 0.0);
                ImGui::SetNextItemWidth(100);
                if (ImGui::InputDouble("Time", &t, 0, 0, "%.3f")) { m["time"] = std::max(0.0, t); edited = true; }
                ImGui::SameLine();
                if (ImGui::SmallButton("Delete Marker")) { tr["markers"].erase((size_t)timeline_.selMarker); timeline_.selMarker = -1; changed = true; }
                ImGui::TextDisabled("The bound object receives SendMessage(method or name, parameter) when playback passes the marker.");
            } else if (type == "Activation") {
                std::string pp = tr.value("postPlayback", std::string("Revert"));
                const char* opts[] = {"Active", "Inactive", "Revert", "LeaveAsIs"};
                int cur = 2;
                for (int k = 0; k < 4; ++k) if (pp == opts[k]) cur = k;
                ImGui::SetNextItemWidth(140);
                if (ImGui::Combo("Post-playback state", &cur, opts, 4)) { tr["postPlayback"] = opts[cur]; changed = true; }
            } else {
                ImGui::TextDisabled("Right-click a track lane to add clips (or drop .anim / audio assets on it). Drag clips to move them, their edges to trim.");
            }
        } else {
            ImGui::TextDisabled("Select a clip or marker to edit it.");
        }
        if (dir) {
            ImGui::Separator();
            const char* wraps[] = {"Hold", "Loop", "None"};
            ImGui::SetNextItemWidth(90);
            if (ImGui::Combo("Wrap Mode", &dir->wrapMode, wraps, 3)) MarkChanged("Timeline Wrap");
            ImGui::SameLine();
            if (ImGui::Checkbox("Play On Awake", &dir->playOnAwake)) MarkChanged("Timeline Play On Awake");
        }
        ImGui::EndChild();
    }
    if (timelineChanged_) { changed = true; timelineChanged_ = false; }
    if (timelineEdited_) { edited = true; timelineEdited_ = false; }
    if (edited) { timeline_.dirtyDoc = true; timeline_.editPending = true; }
    if (timeline_.editPending && !ImGui::IsMouseDown(0) && !io.WantTextInput) { timeline_.editPending = false; changed = true; }
    if (changed) TimelineSave();
    else if (edited && timeline_.preview) TimelinePreviewAt(timeline_.time, true);
    ImGui::End();
    if (!showTimeline_) StopTimelinePreview();
}

}  // namespace prism::editor
