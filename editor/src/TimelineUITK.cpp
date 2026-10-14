// Prism Engine editor — the Timeline window's toolbar, empty states and clip / marker inspector on UI Toolkit;
// the track headers and lanes stay an immediate-mode canvas.
#include <format>

#include "EditorApp.h"
#include "EditorUtil.h"
#include "UIToolkitHost.h"

namespace prism::editor {

using namespace uitk;

namespace {
const char* kTimelineUss = R"USS(
.tl { flex-direction: row; align-items: center; flex-grow: 1; padding: 0 4px; background-color: #26262A; }
.tl .unity-button { min-height: 20px; margin: 0 2px; padding: 0 8px; flex-shrink: 0; }
.tl .unity-toggle { margin: 0 6px 0 2px; flex-shrink: 0; flex-grow: 0; }
.tl .unity-toggle .unity-toggle__input { flex-grow: 0; }
.tl > .unity-base-field { flex-grow: 0; flex-shrink: 0; margin: 0 3px; }
.tl .unity-base-field > .unity-base-field__label { width: auto; min-width: 0; max-width: none; padding-right: 3px; flex-shrink: 0; }
.tl-dim { color: #8A8A94; padding: 0 4px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; flex-shrink: 1; }
.tl-insp { flex-grow: 1; background-color: #1E1E21; border-width: 1px; border-color: #1A1A1C; }
.tl-insp .unity-base-field__label { width: 120px; min-width: 60px; }
.tl-grid { flex-direction: row; flex-wrap: wrap; flex-shrink: 0; }
.tl-grid > .unity-base-field { width: 210px; flex-grow: 0; }
.tl-grid .unity-base-field__label { width: 80px; }
)USS";

void UseStyles(UITKForm& f) {
    static std::shared_ptr<StyleSheet> sheet = StyleSheet::Parse(kTimelineUss, "builtin:timeline.uss");
    f.Root()->AddStyleSheet(sheet);
}

const char* kTimelineTemplate = "{\n  \"format\": \"prism.timeline\",\n  \"version\": 1,\n  \"frameRate\": 60,\n  \"tracks\": []\n}\n";
}  // namespace

// Shown instead of the timeline when there is no director or no timeline asset.
void EditorApp::BuildTimelineEmptyUI(UITKForm& f) {
    UseStyles(f);
    auto& db = AssetDatabase::Get();
    f.BeginScroll();
    f.ShowIf(f.Note("Select a GameObject with a PlayableDirector (or a .timeline asset)."), [this] { return !TimelineDirector(); });
    Button* create = f.Btn("", [this, &db] {
        GameObject* sel = Engine::Get().GetScene().Find(selected_);
        if (!sel) return;
        std::string path = db.UniquePath(currentFolder_, sel->name + " Timeline", ".timeline");
        WriteTextFile(db.AbsolutePath(path), kTimelineTemplate);
        db.Refresh();
        auto* d = static_cast<PlayableDirector*>(sel->AddComponent("PlayableDirector"));
        d->timeline = db.RefFromPath(path);
        timeline_.directorObject = sel->id;
        MarkChanged("Create Timeline");
    });
    f.OnSync([this, create] {
        GameObject* sel = Engine::Get().GetScene().Find(selected_);
        create->SetText(sel ? "Create Director and Timeline for '" + sel->name + "'" : std::string());
    });
    create->SetStyle("align-self", "flex-start");
    f.ShowIf(create, [this] { return !TimelineDirector() && Engine::Get().GetScene().Find(selected_); });
    f.ShowIf(f.Btn("Create Timeline Asset", [this, &db] {
        PlayableDirector* dir = TimelineDirector();
        if (!dir) return;
        std::string path = db.UniquePath(currentFolder_, dir->gameObject->name + " Timeline", ".timeline");
        WriteTextFile(db.AbsolutePath(path), kTimelineTemplate);
        db.Refresh();
        dir->timeline = db.RefFromPath(path);
        MarkChanged("Create Timeline");
    }), [this] { return TimelineDirector() != nullptr; });
    f.Last()->SetStyle("align-self", "flex-start");
    f.End();
}

void EditorApp::BuildTimelineToolbarUI(UITKForm& f) {
    UseStyles(f);
    auto& db = AssetDatabase::Get();
    auto canPreview = [this] { return TimelineDirector() && Engine::Get().State() == PlayState::Edit; };
    f.BeginBox("tl");
    Toggle* preview = f.Bool("", [this] { return timeline_.preview; }, [this](bool on) {
        if (on) TimelinePreviewAt(timeline_.time, false);
        else StopTimelinePreview();
    });
    preview->SetText("Preview");
    f.EnableIf(preview, canPreview);
    Button* play = f.Btn("Play", [this] {
        timeline_.playing = !timeline_.playing;
        if (timeline_.playing && !timeline_.preview) TimelinePreviewAt(timeline_.time, false);
    });
    f.EnableIf(play, canPreview);
    f.OnSync([this, play] { play->SetText(timeline_.playing ? "Pause" : "Play"); });
    f.Btn("|<", [this] { timeline_.time = 0; if (timeline_.preview) TimelinePreviewAt(0, false); });
    NumericField* time = f.Number("", false, [this] { return timeline_.time; }, [this](double t) {
        timeline_.time = std::max(0.0, t);
        if (timeline_.preview) TimelinePreviewAt(timeline_.time, false);
    });
    time->format = "%.3f s";
    time->SetStyle("width", "96px");
    f.Dyn([this] {
        double fps = timeline_.doc.is_object() ? timeline_.doc.value("frameRate", 60.0) : 60.0;
        return std::format("frame {} / {:.2f} s", (int)std::round(timeline_.time * fps), TimelineDuration());
    }, "tl-dim");
    Slider* zoom = f.RangeAt("", [this]() -> float& { return timeline_.pixelsPerSecond; }, 30, 600);
    zoom->SetStyle("width", "120px");
    zoom->tooltip = "Zoom (pixels per second)";
    f.BoolAt("", [this]() -> bool& { return timeline_.snap; })->SetText("Snap");
    Toggle* lock = f.BoolAt("", [this]() -> bool& { return timeline_.locked; });
    lock->SetText("Lock");
    lock->tooltip = "Keep showing this director when the selection changes";
    Button* add = f.Btn("+ Track", nullptr);
    add->clicked = [this, add] {
        std::vector<std::string> types = {"Animation", "Audio", "Activation", "Control", "Signal"};
        if (timeline_.customTypes.is_array()) for (auto& c : timeline_.customTypes) types.push_back(c.value("name", std::string()));
        std::vector<MenuItem> items;
        for (auto& tt : types) {
            if (tt.empty()) continue;
            items.push_back({tt, [this, tt] {
                Json& tracks = timeline_.doc["tracks"];
                int id = 1;
                for (auto& tr : tracks) id = std::max(id, tr.value("id", 0) + 1);
                tracks.push_back(Json::object({{"id", id}, {"type", tt}, {"name", tt + " Track"}, {"clips", Json::array()}, {"markers", Json::array()}}));
                timelineChanged_ = true;
            }});
        }
        Rect wb = add->WorldBound();
        ShowMenu(*add->GetPanel(), {wb.x, wb.Bottom()}, items);
    };
    f.Dyn([this, &db] {
        PlayableDirector* dir = TimelineDirector();
        return db.PathFromRef(timeline_.assetRef) + (dir ? "  ->  " + dir->gameObject->name : std::string("  (no director: bindings unavailable)"));
    }, "tl-dim");
    f.End();
}

void EditorApp::BuildTimelineInspectorUI(UITKForm& f) {
    UseStyles(f);
    f.BeginScroll("tl-insp");
    f.Rebuilding([this] {
        const Json& tracks = timeline_.doc["tracks"];
        std::string k = std::format("{}|{}|{}|{}", timeline_.selTrack, timeline_.selClip, timeline_.selMarker, tracks.size());
        if (timeline_.selTrack >= 0 && timeline_.selTrack < (int)tracks.size()) {
            const Json& tr = tracks[(size_t)timeline_.selTrack];
            k += "|" + tr.value("type", std::string()) + std::to_string(tr["clips"].size()) + "/" + std::to_string(tr["markers"].size());
        }
        return k + "|" + std::to_string(TimelineDirector() != nullptr) + std::to_string(timeline_.customTypes.size());
    }, [this](UITKForm& b) {
        auto& db = AssetDatabase::Get();
        Json& tracks = timeline_.doc["tracks"];
        auto edited = [this] { timelineEdited_ = true; };
        double fps = timeline_.doc.value("frameRate", 60.0);
        if (timeline_.selTrack < 0 || timeline_.selTrack >= (int)tracks.size()) {
            b.Note("Select a clip or marker to edit it.");
        } else {
            int ti = timeline_.selTrack;
            auto track = [this, ti]() -> Json& { return timeline_.doc["tracks"][(size_t)ti]; };
            std::string type = track().value("type", std::string());
            if (timeline_.selClip >= 0 && timeline_.selClip < (int)track()["clips"].size()) {
                int ci = timeline_.selClip;
                auto clip = [track, ci]() -> Json& { return track()["clips"][(size_t)ci]; };
                b.BeginRow();
                b.TextIn("Clip", [clip] { return clip().value("name", std::string()); }, [clip, edited](const std::string& v) { clip()["name"] = v; edited(); });
                b.Btn("Delete Clip", [this, track, ci] {
                    track()["clips"].erase((size_t)ci);
                    timeline_.selClip = -1;
                    timelineChanged_ = true;
                }, "ed-mini");
                b.End();
                b.BeginBox("tl-grid");
                auto num = [&b, clip, edited](const char* label, const char* key, double def, double minV) {
                    std::string k = key;
                    NumericField* n = b.Number(label, false, [clip, k, def] { return clip().value(k, def); },
                                               [clip, k, minV, edited](double v) { clip()[k] = std::max(minV, v); edited(); });
                    n->format = "%.3f";
                };
                num("Start", "start", 0, 0);
                num("Duration", "duration", 1, 1.0 / fps);
                num("Clip In", "clipIn", 0, 0);
                num("Speed", "speed", 1, 0.01);
                num("Ease In", "easeIn", 0, 0);
                num("Ease Out", "easeOut", 0, 0);
                b.End();
                if (type == "Animation" || type == "Audio") {
                    AssetField(b, "Asset", [clip] { return clip().value("asset", std::string()); },
                               [clip, edited](const std::string& v) { clip()["asset"] = v; edited(); }, type == "Animation" ? "AnimationClip" : "Audio");
                } else if (type == "Control") {
                    SceneObjectField(b, "Source Object", [clip] { return clip().value("target", 0u); },
                                     [clip, edited](ObjectId id) { clip()["target"] = id; edited(); });
                } else if (timeline_.customTypes.is_array()) {
                    for (auto& ct : timeline_.customTypes) {
                        if (ct.value("name", std::string()) != type || !ct.contains("fields")) continue;
                        auto data = [clip]() -> Json& {
                            if (!clip().contains("data") || !clip()["data"].is_object()) clip()["data"] = Json::object();
                            return clip()["data"];
                        };
                        for (auto& fd : ct["fields"]) {
                            std::string fn = fd.value("name", std::string()), ft = fd.value("type", std::string());
                            if (ft == "Single" || ft == "Double" || ft == "Int32") {
                                b.Number(fn, ft == "Int32", [data, fn] { return data().contains(fn) && data()[fn].is_number() ? data()[fn].get<double>() : 0.0; },
                                         [data, fn, ft, edited](double v) { data()[fn] = ft == "Int32" ? Json((int)std::lround(v)) : Json(v); edited(); });
                            } else if (ft == "Boolean") {
                                b.Bool(fn, [data, fn] { return data().value(fn, false); }, [data, fn, edited](bool v) { data()[fn] = v; edited(); });
                            } else if (ft == "Vector3" || ft == "Color") {
                                auto buf = std::make_shared<std::array<float, 4>>();
                                auto read = [data, fn, buf] {
                                    *buf = {0, 0, 0, 1};
                                    if (data().contains(fn) && data()[fn].is_array())
                                        for (size_t k = 0; k < 4 && k < data()[fn].size(); ++k) (*buf)[k] = data()[fn][k].get<float>();
                                    return buf->data();
                                };
                                auto write = [data, fn, ft, buf, edited] {
                                    auto& v = *buf;
                                    data()[fn] = ft == "Color" ? Json::array({v[0], v[1], v[2], v[3]}) : Json::array({v[0], v[1], v[2]});
                                    edited();
                                };
                                if (ft == "Color") b.ColorAt(fn, read, true, write);
                                else b.VectorAt(fn, 3, read, write);
                            } else if (ft == "String") {
                                b.TextIn(fn, [data, fn] { return data().value(fn, std::string()); }, [data, fn, edited](const std::string& v) { data()[fn] = v; edited(); });
                            } else {
                                b.Note(fn + " (" + ft + "): edit in the .timeline file");
                            }
                        }
                    }
                }
            } else if (timeline_.selMarker >= 0 && timeline_.selMarker < (int)track()["markers"].size()) {
                int mi = timeline_.selMarker;
                auto marker = [track, mi]() -> Json& { return track()["markers"][(size_t)mi]; };
                b.Header("Marker");
                for (const char* key : {"name", "method", "parameter"}) {
                    std::string k = key;
                    std::string label = k == "name" ? "Name" : k == "method" ? "Method" : "Parameter";
                    TextField* t = b.TextIn(label, [marker, k] { return marker().value(k, std::string()); }, [marker, k, edited](const std::string& v) { marker()[k] = v; edited(); });
                    if (k == "method") t->input->placeholder = "(name)";
                }
                b.Number("Time", false, [marker] { return marker().value("time", 0.0); }, [marker, edited](double v) { marker()["time"] = std::max(0.0, v); edited(); })->format = "%.3f";
                b.Btn("Delete Marker", [this, track, mi] {
                    track()["markers"].erase((size_t)mi);
                    timeline_.selMarker = -1;
                    timelineChanged_ = true;
                }, "ed-mini");
                b.Note("The bound object receives SendMessage(method or name, parameter) when playback passes the marker.");
            } else if (type == "Activation") {
                static const std::vector<std::string> opts = {"Active", "Inactive", "Revert", "LeaveAsIs"};
                b.Choice("Post-playback state", [] { return opts; }, [track] {
                    std::string pp = track().value("postPlayback", std::string("Revert"));
                    auto it = std::find(opts.begin(), opts.end(), pp);
                    return it == opts.end() ? 2 : (int)(it - opts.begin());
                }, [this, track](int k) { track()["postPlayback"] = opts[(size_t)k]; timelineChanged_ = true; });
            } else {
                b.Note("Right-click a track lane to add clips (or drop .anim / audio assets on it). Drag clips to move them, their edges to trim.");
            }
        }
        if (TimelineDirector()) {
            b.Space(4);
            b.BeginRow();
            b.Choice("Wrap Mode", [] { return std::vector<std::string>{"Hold", "Loop", "None"}; },
                     [this] { PlayableDirector* d = TimelineDirector(); return d ? d->wrapMode : 0; },
                     [this](int m) { if (PlayableDirector* d = TimelineDirector()) { d->wrapMode = m; MarkChanged("Timeline Wrap"); } })->SetInlineStyle("width: 260px; flex-grow: 0");
            b.Bool("", [this] { PlayableDirector* d = TimelineDirector(); return d && d->playOnAwake; },
                   [this](bool on) { if (PlayableDirector* d = TimelineDirector()) { d->playOnAwake = on; MarkChanged("Timeline Play On Awake"); } })->SetText("Play On Awake");
            b.End();
        }
    });
    f.End();
}

}  // namespace prism::editor
