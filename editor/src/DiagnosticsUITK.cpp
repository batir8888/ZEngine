// Prism Engine editor — diagnostics windows built with UI Toolkit: Profiler (frame-time graph, scope table),
// Frame Debugger (pass / event tree, event details, replay up to an event) and Background Tasks.
#include <map>

#include "EditorApp.h"
#include "UIToolkitHost.h"
#include "prism/Profiler.h"

namespace prism::editor {

using namespace uitk;

namespace {
const char* kDiagnosticsUss = R"USS(
.prof-graph { height: 96px; margin: 4px; background-color: #282828; border-width: 1px; border-color: #232323; border-radius: 3px; flex-shrink: 0; }
.prof-graph__title { position: absolute; left: 6px; top: 2px; color: #A8A8A8; font-size: 11.5px; }
.prof-bar { width: 140px; height: 10px; margin: 0 6px; flex-shrink: 0; background-color: #2A2A2A; border-radius: 3px; }
.fd-split { flex-direction: row; flex-grow: 1; }
.fd-events { width: 45%; flex-shrink: 0; border-right-width: 1px; border-color: #232323; }
.fd-details { flex-grow: 1; }
.fd-past { color: #7F7F7F; }
.fd-pass { -unity-font-style: bold; }
.task { padding: 4px 4px 6px 4px; border-bottom-width: 1px; border-color: #232323; flex-shrink: 0; }
.task .unity-progress-bar { margin: 2px 0 0 0; }
)USS";

std::string Fmt(const char* fmt, double v) {
    char b[64];
    std::snprintf(b, sizeof(b), fmt, v);
    return b;
}
}  // namespace

void UseDiagnosticsStyles(UITKForm& f) {
    static std::shared_ptr<StyleSheet> sheet = StyleSheet::Parse(kDiagnosticsUss, "builtin:diagnostics.uss");
    f.Root()->AddStyleSheet(sheet);
}

// ------------------------------------------------------------------ Profiler
void EditorApp::BuildProfilerUI(UITKForm& f) {
    UseDiagnosticsStyles(f);
    f.BeginToolbar();
    f.Btn("Reset", [] { Profiler::Get().Reset(); });
    f.Bool("", profilerPaused_)->SetText("Pause");
    f.Flex();
    f.Dyn([this] { return Fmt("%.1f FPS", fpsSmooth_) + Fmt("  (%.2f ms)", 1000.0 / std::max(fpsSmooth_, 1.0f)) + Fmt("   Memory: %.0f MB", ProcessMemoryMB()); });
    f.End();
    f.Dyn([this] {
        Engine& e = Engine::Get();
        const RendererStats& rs = renderer_.Stats();
        char b[256];
        std::snprintf(b, sizeof(b), "Draw calls: %d   Triangles: %d   Lights: %d   Scene objects: %zu   Physics: %s   State: %s", rs.drawCalls,
                      rs.triangles, rs.lights, e.GetScene().Objects().size(), e.Physics().Active() ? "active" : "idle",
                      e.State() == PlayState::Edit ? "Edit" : e.State() == PlayState::Playing ? "Playing" : "Paused");
        return std::string(b);
    }, "ed-note");

    // Frame-time graph (oldest sample on the left).
    auto* graph = f.Add<VisualElement>();
    graph->AddClass("prof-graph");
    auto* title = graph->AddNew<Label>("");
    title->AddClass("prof-graph__title");
    graph->liveContent = true;   // profiler history
    graph->generateVisualContent = [](Painter& p, const Rect& r) {
        Profiler& prof = Profiler::Get();
        const Profiler::Track* frame = nullptr;
        for (const Profiler::Track* t : prof.Tracks()) if (t->name == "Frame") frame = t;
        if (!frame || frame->history.empty()) return;
        int n = Profiler::kHistory, w = prof.WriteIndex();
        float peak = 1.0f;
        for (float v : frame->history) peak = std::max(peak, v);
        float top = peak * 1.2f;
        // 16.7 ms (60 FPS) guide.
        if (16.7f < top) {
            float y = r.h - (16.7f / top) * (r.h - 4);
            p.FillRect({0, y, r.w, 1}, {0.35f, 0.55f, 0.35f, 0.6f});
        }
        p.BeginPath();
        for (int i = 0; i < n; ++i) {
            float v = frame->history[(size_t)((w + i) % n)];
            Vec2 pt{r.w * i / (float)(n - 1), r.h - 2 - (v / top) * (r.h - 6)};
            if (i == 0) p.MoveTo(pt); else p.LineTo(pt);
        }
        p.Stroke({0.45f, 0.75f, 1.0f, 1}, 1.5f);
    };
    f.OnSync([this, graph, title] {
        if (!profilerPaused_) graph->MarkDirtyRepaint();
        float peak = 0;
        for (const Profiler::Track* t : Profiler::Get().Tracks())
            if (t->name == "Frame") for (float v : t->history) peak = std::max(peak, v);
        std::string s = Fmt("Frame time (peak %.1f ms)", peak);
        if (s != title->Text()) title->SetText(s);
    });

    // Scope table.
    f.BeginRow("ed-table-header");
    f.Text("Scope", "ed-cell ed-cell--grow");
    f.Text("Last", "ed-cell ed-cell--right")->SetInlineStyle("width: 64px");
    f.Text("Average", "ed-cell ed-cell--right")->SetInlineStyle("width: 74px");
    f.Text("Peak", "ed-cell ed-cell--right")->SetInlineStyle("width: 64px");
    f.Text("", "ed-cell")->SetInlineStyle("width: 152px");
    f.End();
    auto* list = f.Add<ListView>();
    list->AddClass("ed-list");
    list->selectionType = ListView::None;
    list->showAlternatingRowBackgrounds = true;
    list->makeItem = [] {
        auto row = std::make_unique<VisualElement>();
        row->AddClass("ed-list-row");
        row->AddNew<Label>()->AddClass("ed-cell");
        row->ChildAt(0)->AddClass("ed-cell--grow");
        for (float w : {64.0f, 74.0f, 64.0f}) {
            auto* l = row->AddNew<Label>();
            l->AddClass("ed-cell");
            l->AddClass("ed-cell--right");
            l->SetStyle("width", Fmt("%gpx", w));
        }
        auto* bar = row->AddNew<VisualElement>();
        bar->AddClass("prof-bar");
        bar->liveContent = true;
        bar->generateVisualContent = [bar](Painter& p, const Rect& r) {
            float v = bar->userJson.value("v", 0.0f);
            float rad[4] = {3, 3, 3, 3};
            if (v > 0) p.FillRect({0, 0, r.w * std::clamp(v, 0.0f, 1.0f), r.h}, {0.3f, 0.55f, 0.95f, 1}, rad);
        };
        return row;
    };
    list->bindItem = [](VisualElement* row, int i) {
        Profiler& prof = Profiler::Get();
        auto tracks = prof.Tracks();
        if (i >= (int)tracks.size()) return;
        const Profiler::Track* t = tracks[(size_t)i];
        float frameAvg = 16.0f;
        for (const Profiler::Track* x : tracks) if (x->name == "Frame") frameAvg = std::max(x->average, 0.01f);
        static_cast<Label*>(row->ChildAt(0))->SetText(t->name);
        static_cast<Label*>(row->ChildAt(1))->SetText(Fmt("%.2f", t->last));
        static_cast<Label*>(row->ChildAt(2))->SetText(Fmt("%.2f", t->average));
        static_cast<Label*>(row->ChildAt(3))->SetText(Fmt("%.2f", t->peak));
        row->ChildAt(4)->userJson["v"] = t->average / frameAvg;
        row->ChildAt(4)->MarkDirtyRepaint();
    };
    f.OnSync([this, list] {
        int n = (int)Profiler::Get().Tracks().size();
        if (list->itemCount != n) list->SetItemCount(n);
        else if (!profilerPaused_) list->RefreshItems();
    });
}

// ------------------------------------------------------------------ Frame Debugger
void EditorApp::BuildFrameDebuggerUI(UITKForm& f) {
    UseDiagnosticsStyles(f);
    auto enabled = [this] { return frameDebugEnabled_; };
    auto total = [this] { return (int)renderer_.FrameEvents().size(); };
    auto current = [this, total] { return frameDebugSelected_ < 0 ? total() - 1 : frameDebugSelected_; };

    f.BeginToolbar();
    f.ShowIf(f.Btn("Enable", [this] {
        frameDebugEnabled_ = true;
        frameDebugSelected_ = -1;
        showGame_ = true;
        pendingFocusWindow_ = "Game";
        if (Engine::Get().State() == PlayState::Playing) Engine::Get().SetPaused(true);   // inspect a still frame
    }), [enabled] { return !enabled(); });
    f.ShowIf(f.Btn("Disable", [this] { frameDebugEnabled_ = false; renderer_.SetFrameCapture(false); }), enabled);
    Slider* slider = f.Range("", 1, 2, [this, total] {
        int t = total();
        return (float)(frameDebugSelected_ < 0 ? t : frameDebugSelected_ + 1);
    }, [this, total](float v) {
        int t = total(), i = (int)std::lround(v);
        frameDebugSelected_ = i >= t ? -1 : i - 1;
    }, true);
    slider->SetInlineStyle("width: 220px; flex-grow: 0");
    Button* prev = f.Btn("<", [this, total] {
        int shown = frameDebugSelected_ < 0 ? total() : frameDebugSelected_ + 1;
        frameDebugSelected_ = std::max(0, shown - 2);
    });
    Button* next = f.Btn(">", [this, total] {
        int t = total(), shown = frameDebugSelected_ < 0 ? t : frameDebugSelected_ + 1;
        frameDebugSelected_ = shown >= t - 1 ? -1 : shown;
    });
    Label* count = f.Dyn([this, total] {
        int t = total();
        return std::to_string(frameDebugSelected_ < 0 ? t : frameDebugSelected_ + 1) + " of " + std::to_string(t) + " events";
    }, "ed-cell");
    for (VisualElement* e : {(VisualElement*)slider, (VisualElement*)prev, (VisualElement*)next, (VisualElement*)count})
        f.ShowIf(e, [enabled, total] { return enabled() && total() > 0; });
    f.OnSync([slider, total] {
        float hi = (float)std::max(1, total());
        if (slider->highValue != hi) { slider->highValue = hi; slider->SetValue(slider->Value(), false); }
    });
    f.ShowIf(f.Text("Captures the Game view. PIX / RenderDoc captures show the same passes as event markers.", "ed-note"),
             [enabled] { return !enabled(); });
    f.End();

    VisualElement* body = f.BeginBox("");
    body->SetInlineStyle("flex-grow: 1");
    f.ShowIf(body, enabled);
    f.Dyn([this] {
        std::map<std::string, int> perPass;
        for (auto& ev : renderer_.FrameEvents()) perPass[ev.pass]++;
        std::string s;
        for (auto& [p, c] : perPass) s += p + " " + std::to_string(c) + "   ";
        return s;
    }, "ed-note");
    f.BeginBox("fd-split");
    // Event tree: pass nodes (ids from 1 << 32) with their events (index + 1).
    f.BeginBox("fd-events");
    auto* tree = f.Add<TreeView>();
    auto passes = std::make_shared<std::vector<std::pair<std::string, std::vector<int>>>>();
    const uint64_t kPassBase = 1ull << 32;
    tree->children = [passes, kPassBase](uint64_t id) {
        std::vector<uint64_t> out;
        if (id == 0) for (size_t i = 0; i < passes->size(); ++i) out.push_back(kPassBase + i);
        else if (id >= kPassBase && id - kPassBase < passes->size())
            for (int e : (*passes)[(size_t)(id - kPassBase)].second) out.push_back((uint64_t)e + 1);
        return out;
    };
    tree->parentOf = [passes, kPassBase](uint64_t id) -> uint64_t {
        if (id >= kPassBase) return 0;
        for (size_t p = 0; p < passes->size(); ++p)
            for (int e : (*passes)[p].second) if ((uint64_t)e + 1 == id) return kPassBase + p;
        return 0;
    };
    tree->bindItem = [this, passes, kPassBase](VisualElement* e, uint64_t id, int) {
        auto* l = static_cast<Label*>(e);
        const auto& events = renderer_.FrameEvents();
        if (id >= kPassBase) {
            auto& p = (*passes)[(size_t)(id - kPassBase)];
            l->SetText(p.first + "  (" + std::to_string(p.second.size()) + ")");
            l->AddClass("fd-pass");
            l->RemoveClass("fd-past");
            return;
        }
        int i = (int)id - 1;
        l->RemoveClass("fd-pass");
        l->SetText(i < (int)events.size() ? std::to_string(i + 1) + "  " + events[(size_t)i].name : std::string());
        l->EnableClass("fd-past", frameDebugSelected_ >= 0 && i > frameDebugSelected_);
    };
    tree->onSelectionChanged = [this, total, kPassBase](const std::vector<uint64_t>& ids) {
        if (ids.empty() || ids[0] >= kPassBase) return;
        int i = (int)ids[0] - 1;
        frameDebugSelected_ = i >= total() - 1 ? -1 : i;
    };
    auto sig = std::make_shared<std::string>();
    auto lastSel = std::make_shared<int>(-2);
    f.OnSync([this, tree, passes, sig, lastSel, current] {
        const auto& events = renderer_.FrameEvents();
        std::string s = std::to_string(events.size());
        for (auto& ev : events) s += ev.pass.size() > 0 ? ev.pass.substr(0, 1) : "";
        if (s != *sig) {
            *sig = s;
            passes->clear();
            for (size_t i = 0; i < events.size(); ++i) {
                if (passes->empty() || passes->back().first != events[i].pass) passes->push_back({events[i].pass, {}});
                passes->back().second.push_back((int)i);
            }
            tree->Rebuild();
            *lastSel = -2;
        }
        int cur = current();
        if (cur != *lastSel) {
            *lastSel = cur;
            if (cur >= 0) {
                tree->SetSelectedIds({(uint64_t)cur + 1}, false);
                tree->ScrollToId((uint64_t)cur + 1);
            }
            tree->RefreshItems();
        }
    });
    f.ShowIf(f.Note("No events yet (is the Game view visible?)"), [total] { return total() == 0; });
    f.End();
    // Details of the selected event.
    f.BeginScroll("fd-details");
    auto ev = [this, current]() -> const FrameEvent* {
        int c = current();
        const auto& events = renderer_.FrameEvents();
        return c >= 0 && c < (int)events.size() ? &events[(size_t)c] : nullptr;
    };
    f.Dyn([ev, current] { const FrameEvent* e = ev(); return e ? "Event " + std::to_string(current() + 1) + ": " + e->name : std::string(); }, "ed-header");
    auto field = [&f, ev](const char* label, std::function<std::string(const FrameEvent&)> get) {
        f.Info(label, [ev, get] {
            const FrameEvent* e = ev();
            std::string v = e ? get(*e) : std::string();
            return v.empty() ? std::string("-") : v;
        });
    };
    field("Pass", [](const FrameEvent& e) { return e.pass; });
    field("Mesh", [](const FrameEvent& e) { return e.mesh; });
    field("Material", [](const FrameEvent& e) { return e.material; });
    field("Shader", [](const FrameEvent& e) { return e.shader; });
    field("Blend", [](const FrameEvent& e) { return e.blend; });
    field("Depth", [](const FrameEvent& e) { return e.depth; });
    field("Raster", [](const FrameEvent& e) { return e.raster; });
    field("Triangles", [](const FrameEvent& e) { return std::to_string(e.triangles); });
    field("Vertices", [](const FrameEvent& e) { return std::to_string(e.vertices); });
    f.End();
    f.End();
    f.End();
}

// ------------------------------------------------------------------ Background Tasks
void EditorApp::BuildBackgroundTasksUI(UITKForm& f) {
    UseDiagnosticsStyles(f);
    f.BeginScroll();
    f.ShowIf(f.Note("No background tasks."), [this] { return tasks_.empty(); });
    f.Rebuilding([this] {
        std::string k;
        for (auto& t : tasks_) k += std::to_string(t.id) + ",";
        return k;
    }, [this](UITKForm& b) {
        for (auto& task : tasks_) {
            int id = task.id;
            auto find = [this, id]() -> const BackgroundTask* {
                for (auto& t : tasks_) if (t.id == id) return &t;
                return nullptr;
            };
            b.BeginBox("task");
            b.BeginRow();
            b.Text(task.name, "ed-cell");
            b.Dyn([find] {
                static const char* names[] = {"Running", "Succeeded", "Failed", "Canceled", "Paused"};
                const BackgroundTask* t = find();
                return t ? std::string(names[std::clamp(t->status, 0, 4)]) + Fmt("  %.1f s", t->elapsed) : std::string();
            }, "ed-cell ed-cell--dim ed-cell--grow");
            Button* cancel = b.Btn("Cancel", [id] { Engine::Get().Scripts().Call(Json::object({{"cmd", "progressCancel"}, {"id", id}})); }, "ed-mini");
            b.ShowIf(cancel, [find] { const BackgroundTask* t = find(); return t && t->cancellable && t->status == 0; });
            b.End();
            b.Progress([find] {
                const BackgroundTask* t = find();
                if (!t) return 0.0f;
                if (t->progress >= 0) return t->progress;
                return t->status != 0 ? 1.0f : std::fmod((float)gui::GetTime() * 0.6f, 1.0f);
            }, [find] {
                const BackgroundTask* t = find();
                if (!t) return std::string();
                std::string s = t->progress >= 0 ? std::to_string((int)std::lround(t->progress * 100)) + "%" : std::string();
                if (!t->description.empty()) s = s.empty() ? t->description : s + "  " + t->description;
                return s;
            });
            b.End();
        }
    });
    f.End();
}

}  // namespace prism::editor
