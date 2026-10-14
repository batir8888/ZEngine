// Timeline editor (FR-ANM-05): tracks with bindings, clips (move, trim, ease, assets, custom fields), markers,
// time ruler and scrubbing with edit-mode preview (the scene is restored when the preview ends).
#include "EditorApp.h"
#include "DockUITK.h"
#include "MenuAdapter.h"
#include "CanvasUITK.h"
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

ImU32 EditorApp::TrackColorOf(const std::string& type) const { return TrackColor(type, timeline_.customTypes); }
std::string EditorApp::TrackBindingComponent(const std::string& type) const { return BindingComponent(type, timeline_.customTypes); }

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
    if (wantRef.empty()) {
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
    ToolkitWindow("Timeline Toolbar", [this](UITKForm& f) { BuildTimelineToolbarUI(f); }, nullptr, 30);
    if (timeline_.playing && timeline_.preview) {
        timeline_.time += io.DeltaTime;
        if (timeline_.time > TimelineDuration()) timeline_.time = 0;
        TimelinePreviewAt(timeline_.time, false);
    }

    // ---- tracks and lanes: the track headers (a UI Toolkit panel) beside the lanes (a UI Toolkit canvas) ----
    const float bottomH = 176;
    const ImVec2 areaAt = ImGui::GetCursorScreenPos(), areaAvail = ImGui::GetContentRegionAvail();
    const float areaH = std::max(60.0f, areaAvail.y - bottomH);
    const float contentH = kRulerH + tracks.size() * kTrackH + 40;
    timeline_.scrollY = std::clamp(timeline_.scrollY, 0.0f, std::max(0.0f, contentH - areaH));
    ToolkitPanel("Timeline Tracks", [this](UITKForm& f) { BuildTimelineTracksUI(f); }, nullptr, areaH, kHeaderW);
    ImGui::SetCursorScreenPos(ImVec2(areaAt.x + kHeaderW + 2, areaAt.y));
    static UITKCanvas* lanes = new UITKCanvas("Timeline Lanes");
    lanes->Draw(renderer_, "##tl", ImVec2(std::max(50.0f, areaAvail.x - kHeaderW - 2), areaH), [&](UITKCanvas& dl) {
        const ImVec2 o = dl.Origin(), o1 = dl.Max();
        const ImVec2 m = dl.mouse;
        float pps = timeline_.pixelsPerSecond;
        float laneX = o.x - timeline_.scrollX;
        auto timeToX = [&](double tt) { return laneX + (float)tt * pps; };
        auto xToTime = [&](float x) { return std::max(0.0, (double)(x - laneX) / pps); };
        auto trackY = [&](size_t ti) { return o.y + kRulerH + ti * kTrackH - timeline_.scrollY; };
        const bool snapOn = timeline_.snap && !dl.alt;

        // Wheel: scrolls the tracks; Shift scrolls in time, Ctrl zooms around the mouse. Middle drag pans.
        if (dl.hovered && dl.wheel != 0) {
            if (dl.ctrl) {
                double tUnder = xToTime(m.x);
                timeline_.pixelsPerSecond = std::clamp(pps * (dl.wheel > 0 ? 1.15f : 1.0f / 1.15f), 30.0f, 600.0f);
                pps = timeline_.pixelsPerSecond;
                timeline_.scrollX = std::max(0.0f, (float)tUnder * pps - (m.x - o.x));
            } else if (dl.shift) {
                timeline_.scrollX = std::max(0.0f, timeline_.scrollX - dl.wheel * 60.0f);
            } else {
                timeline_.scrollY = std::clamp(timeline_.scrollY - dl.wheel * 40.0f, 0.0f, std::max(0.0f, contentH - areaH));
            }
            laneX = o.x - timeline_.scrollX;
        }
        if (dl.Clicked(2)) timeline_.dragKind = TimelineState::DragPan;
        if (timeline_.dragKind == TimelineState::DragPan) {
            if (!dl.Down(2)) timeline_.dragKind = TimelineState::DragNone;
            else {
                timeline_.scrollX = std::max(0.0f, timeline_.scrollX - dl.mouseDelta.x);
                timeline_.scrollY = std::clamp(timeline_.scrollY - dl.mouseDelta.y, 0.0f, std::max(0.0f, contentH - areaH));
                laneX = o.x - timeline_.scrollX;
            }
        }

        // Hit testing: the marker, clip (body or trim edge) or lane under the mouse.
        int hitTrack = -1, hitClip = -1, hitMarker = -1, hitPart = 0;   // part: 1 body, 2 left edge, 3 right edge
        if (dl.hovered && m.y >= o.y + kRulerH) {
            for (size_t ti = 0; ti < tracks.size(); ++ti) {
                float y = trackY(ti);
                if (m.y < y || m.y >= y + kTrackH) continue;
                hitTrack = (int)ti;
                Json& tr = tracks[ti];
                const Json& markers = tr["markers"];
                for (size_t mi = 0; markers.is_array() && mi < markers.size(); ++mi) {
                    float x = timeToX(markers[mi].value("time", 0.0)), cy = y + kTrackH * 0.5f;
                    if (std::fabs(m.x - x) <= 8 && std::fabs(m.y - cy) <= 9) hitMarker = (int)mi;
                }
                const Json& clips = tr["clips"];
                for (size_t ci = 0; hitMarker < 0 && clips.is_array() && ci < clips.size(); ++ci) {
                    double cs = clips[ci].value("start", 0.0), cd = clips[ci].value("duration", 1.0);
                    float x0 = timeToX(cs), x1 = timeToX(cs + cd);
                    if (m.x < x0 || m.x > x1 || m.y < y + 3 || m.y > y + kTrackH - 5) continue;
                    float edge = std::min(6.0f, (x1 - x0) * 0.25f);
                    hitClip = (int)ci;
                    hitPart = m.x < x0 + edge ? 2 : m.x > x1 - edge ? 3 : 1;
                }
                break;
            }
        }

        // ---- drawing
        dl.AddRectFilled(o, o1, IM_COL32(28, 29, 32, 255));
        dl.PushClipRect(ImVec2(o.x, o.y + kRulerH), o1);
        for (size_t ti = 0; ti < tracks.size(); ++ti) {
            Json& tr = tracks[ti];
            float y = trackY(ti);
            if (y > o1.y) break;
            if (y + kTrackH < o.y + kRulerH) continue;
            std::string type = tr.value("type", std::string("Animation"));
            ImU32 col = TrackColor(type, timeline_.customTypes);
            bool muted = tr.value("muted", false);
            dl.AddRectFilled(ImVec2(o.x, y), ImVec2(o1.x, y + kTrackH - 2), muted ? IM_COL32(30, 30, 33, 255) : IM_COL32(34, 36, 41, 255));
            if (timeline_.selTrack == (int)ti && timeline_.selClip < 0 && timeline_.selMarker < 0)
                dl.AddRect(ImVec2(o.x, y), ImVec2(o1.x, y + kTrackH - 2), IM_COL32(90, 120, 180, 255));
            const Json& clips = tr["clips"];
            for (size_t ci = 0; clips.is_array() && ci < clips.size(); ++ci) {
                const Json& c = clips[ci];
                double cs = c.value("start", 0.0), cd = c.value("duration", 1.0);
                float x0 = timeToX(cs), x1 = timeToX(cs + cd);
                if (x1 < o.x || x0 > o1.x) continue;
                bool sel = timeline_.selTrack == (int)ti && timeline_.selClip == (int)ci;
                bool hot = hitTrack == (int)ti && hitClip == (int)ci;
                ImU32 fill = sel ? IM_COL32(120, 160, 230, 255) : (col & 0x00FFFFFF) | (hot ? 0xE0000000 : 0xC0000000);
                dl.AddRectFilled(ImVec2(x0, y + 3), ImVec2(x1, y + kTrackH - 5), fill, 4);
                // Ease in / out ramps.
                double ei = c.value("easeIn", 0.0), eo = c.value("easeOut", 0.0);
                if (ei > 0) dl.AddTriangleFilled(ImVec2(x0, y + 3), ImVec2(timeToX(cs + ei), y + 3), ImVec2(x0, y + kTrackH - 5), IM_COL32(0, 0, 0, 70));
                if (eo > 0) dl.AddTriangleFilled(ImVec2(x1, y + 3), ImVec2(timeToX(cs + cd - eo), y + 3), ImVec2(x1, y + kTrackH - 5), IM_COL32(0, 0, 0, 70));
                dl.PushClipRect(ImVec2(std::max(x0, o.x), std::max(y, o.y + kRulerH)), ImVec2(std::min(x1, o1.x), std::min(y + kTrackH, o1.y)));
                dl.AddText(ImVec2(x0 + 5, y + 9), IM_COL32(245, 245, 250, 255), c.value("name", std::string("Clip")));
                dl.PopClipRect();
            }
            const Json& markers = tr["markers"];
            for (size_t mi = 0; markers.is_array() && mi < markers.size(); ++mi) {
                const Json& mk = markers[mi];
                float x = timeToX(mk.value("time", 0.0)), cy = y + kTrackH * 0.5f;
                bool sel = timeline_.selTrack == (int)ti && timeline_.selMarker == (int)mi;
                dl.AddQuadFilled(ImVec2(x, cy - 8), ImVec2(x + 7, cy), ImVec2(x, cy + 8), ImVec2(x - 7, cy), sel ? IM_COL32(255, 220, 120, 255) : IM_COL32(230, 110, 110, 255));
                dl.AddText(ImVec2(x + 9, cy - 7), IM_COL32(220, 220, 225, 255), mk.value("name", std::string()));
            }
        }
        dl.PopClipRect();
        // Ruler.
        dl.AddRectFilled(o, ImVec2(o1.x, o.y + kRulerH), IM_COL32(40, 42, 48, 255));
        double step = pps > 200 ? 0.1 : pps > 80 ? 0.5 : 1.0;
        for (double tt = std::floor(timeline_.scrollX / pps / step) * step; timeToX(tt) < o1.x; tt += step) {
            float x = timeToX(tt);
            bool major = std::fabs(std::fmod(tt + 1e-6, 1.0)) < 1e-3;
            dl.AddLine(ImVec2(x, o.y + (major ? 6 : 14)), ImVec2(x, o.y + kRulerH), IM_COL32(120, 120, 130, 255));
            if (major) {
                char b[16];
                std::snprintf(b, sizeof(b), "%gs", std::round(tt));
                dl.AddText(ImVec2(x + 3, o.y + 2), IM_COL32(170, 170, 180, 255), b);
            }
        }
        // Timeline end and playhead.
        float ex = timeToX(TimelineDuration());
        dl.AddLine(ImVec2(ex, o.y + kRulerH), ImVec2(ex, o1.y), IM_COL32(220, 160, 60, 90));
        float px = timeToX(timeline_.time);
        dl.AddLine(ImVec2(px, o.y), ImVec2(px, o1.y), IM_COL32(255, 80, 80, 255), 1.5f);
        dl.AddTriangleFilled(ImVec2(px - 6, o.y), ImVec2(px + 6, o.y), ImVec2(px, o.y + 8), IM_COL32(255, 80, 80, 255));

        // ---- interaction
        if (hitPart == 2 || hitPart == 3 || timeline_.dragKind == TimelineState::DragTrimL || timeline_.dragKind == TimelineState::DragTrimR)
            dl.SetCursor(uitk::Cursor::ResizeHorizontal);
        if (hitClip >= 0) {
            const Json& c = tracks[(size_t)hitTrack]["clips"][(size_t)hitClip];
            CanvasTooltip(dl, "%s  (%.2f s - %.2f s)", c.value("name", std::string("Clip")).c_str(), c.value("start", 0.0), c.value("start", 0.0) + c.value("duration", 1.0));
        }
        if (dl.Clicked(0)) {
            if (m.y < o.y + kRulerH) {
                timeline_.dragKind = TimelineState::DragScrub;
            } else if (hitTrack >= 0) {
                timeline_.selTrack = hitTrack;
                timeline_.selClip = hitClip;
                timeline_.selMarker = hitMarker;
                timeline_.dragItem = hitMarker >= 0 ? hitMarker : hitClip;
                timeline_.dragTrack = hitTrack;
                timeline_.dragMouse = m.x;
                if (hitMarker >= 0) timeline_.dragKind = TimelineState::DragMarker;
                else if (hitClip >= 0) {
                    timeline_.dragStart = tracks[(size_t)hitTrack]["clips"][(size_t)hitClip].value("start", 0.0);
                    timeline_.dragKind = hitPart == 2 ? TimelineState::DragTrimL : hitPart == 3 ? TimelineState::DragTrimR : TimelineState::DragMove;
                }
            } else {
                timeline_.selTrack = timeline_.selClip = timeline_.selMarker = -1;
            }
        }
        if (dl.Clicked(1) && hitTrack >= 0) {
            timeline_.ctxTrack = hitTrack;
            timeline_.addTime = SnapTime(xToTime(m.x), fps, timeline_.snap);
            menu::OpenPopup("##lanectx");
        }
        if (timeline_.dragKind != TimelineState::DragNone && timeline_.dragKind != TimelineState::DragPan) {
            bool valid = timeline_.dragKind == TimelineState::DragScrub ||
                         (timeline_.dragTrack >= 0 && timeline_.dragTrack < (int)tracks.size());
            if (!dl.Down(0) || !valid) {
                timeline_.dragKind = TimelineState::DragNone;
            } else if (timeline_.dragKind == TimelineState::DragScrub) {
                timeline_.time = SnapTime(xToTime(m.x), fps, snapOn);
                if (dir && editMode) TimelinePreviewAt(timeline_.time, false);   // scrubbing previews
            } else if (dl.Dragging(0, 1)) {
                Json& tr = tracks[(size_t)timeline_.dragTrack];
                Json& list = tr[timeline_.dragKind == TimelineState::DragMarker ? "markers" : "clips"];
                if (list.is_array() && timeline_.dragItem >= 0 && timeline_.dragItem < (int)list.size()) {
                    Json& c = list[(size_t)timeline_.dragItem];
                    double cs = c.value("start", 0.0), cd = c.value("duration", 1.0);
                    switch (timeline_.dragKind) {
                        case TimelineState::DragMarker: c["time"] = SnapTime(xToTime(m.x), fps, snapOn); break;
                        case TimelineState::DragMove:
                            if (!tr.value("locked", false)) c["start"] = SnapTime(timeline_.dragStart + (m.x - timeline_.dragMouse) / pps, fps, snapOn);
                            break;
                        case TimelineState::DragTrimL: {
                            double ns = std::min(SnapTime(xToTime(m.x), fps, snapOn), cs + cd - 1.0 / fps);
                            c["clipIn"] = std::max(0.0, c.value("clipIn", 0.0) + (ns - cs) * c.value("speed", 1.0));
                            c["duration"] = cd + (cs - ns);
                            c["start"] = ns;
                            break;
                        }
                        case TimelineState::DragTrimR: c["duration"] = std::max(1.0 / fps, SnapTime(xToTime(m.x), fps, snapOn) - cs); break;
                        default: break;
                    }
                    timeline_.dragging = true;
                }
            }
        }
        // Assets dropped on a lane become clips (Animation and Audio tracks).
        const Json& drop = dl.Dropped();
        if (drop.is_object() && drop.value("type", std::string()) == "asset" && hitTrack >= 0) {
            Json& tr = tracks[(size_t)hitTrack];
            std::string type = tr.value("type", std::string("Animation"));
            std::string path = drop.value("path", std::string());
            if (const AssetRecord* r = db.FindByPath(path)) {
                double start = SnapTime(xToTime(m.x), fps, timeline_.snap);
                if ((type == "Animation" && r->type == AssetType::Animation) || (type == "Audio" && r->type == AssetType::Audio)) {
                    double len = 1;
                    if (r->type == AssetType::Animation) if (auto c = db.LoadAnimationClip(r->guid.ToString())) len = std::max(0.1f, c->length);
                    tr["clips"].push_back(Json::object({{"start", start}, {"duration", len}, {"asset", r->guid.ToString()},
                                                        {"name", Narrow(fs::path(Widen(path)).stem().wstring())}}));
                    changed = true;
                }
            }
        }
        if (dl.focused && editMode && dl.KeyPressed(uitk::Key::Delete) && timeline_.selTrack >= 0 && timeline_.selTrack < (int)tracks.size()) {
            Json& tr = tracks[(size_t)timeline_.selTrack];
            if (timeline_.selClip >= 0 && timeline_.selClip < (int)tr["clips"].size()) { tr["clips"].erase((size_t)timeline_.selClip); timeline_.selClip = -1; changed = true; }
            else if (timeline_.selMarker >= 0 && timeline_.selMarker < (int)tr["markers"].size()) { tr["markers"].erase((size_t)timeline_.selMarker); timeline_.selMarker = -1; changed = true; }
        }
        // Lane context menu.
        if (menu::BeginPopup("##lanectx")) {
            if (timeline_.ctxTrack >= 0 && timeline_.ctxTrack < (int)tracks.size()) {
                Json& tr = tracks[(size_t)timeline_.ctxTrack];
                std::string type = tr.value("type", std::string("Animation"));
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
            }
            menu::EndPopup();
        }
        if (timeline_.dragging && !dl.Down(0)) { timeline_.dragging = false; changed = true; }
    });
    ImGui::SetCursorScreenPos(ImVec2(areaAt.x, areaAt.y + areaH + ImGui::GetStyle().ItemSpacing.y));

    // ---- inspector for the selected clip / marker ----
    bool edited = false;
    {
        ImVec2 avail = ImGui::GetContentRegionAvail();
        ToolkitWindow("Timeline Inspector", [this](UITKForm& f) { BuildTimelineInspectorUI(f); }, nullptr, avail.y, avail.x);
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
