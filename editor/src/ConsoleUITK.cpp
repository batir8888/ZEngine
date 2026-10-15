// Prism Engine editor — the Console built with UI Toolkit: toolbar (clear, collapse, play/build options, search,
// level filters with counts), a virtualised log list with collapsed duplicates, double-click to open script
// locations, a context menu, and a detail pane with clickable call-stack lines.
#include <sstream>

#include "EditorApp.h"
#include "EditorIcons.h"
#include "UIToolkitHost.h"

namespace prism::editor {

namespace {
using namespace uitk;

const char* kConsoleUss = R"USS(
.con-toolbar { flex-direction: row; align-items: center; padding: 1px 3px; border-bottom-width: 1px; border-color: #232323; flex-shrink: 0; flex-wrap: wrap; background-color: #3C3C3C; }
.con-toolbar .unity-button { min-height: 19px; margin: 0 2px; background-color: rgba(0, 0, 0, 0); border-width: 0; }
.con-toolbar .unity-button:hover { background-color: #464646; }
.con-toolbar .unity-toggle { margin: 0 6px 0 2px; }
.con-toolbar .unity-toggle .unity-toggle__input { flex-grow: 0; }
.con-search { flex-grow: 1; min-width: 80px; margin: 1px 6px; }
.con-toolbar .con-filter { margin: 0 1px; padding-left: 19px; border-radius: 2px; min-height: 18px; }
.con-filter .unity-toggle__checkmark { width: 0; height: 0; border-width: 0; margin: 0; }
.con-filter .unity-toggle__text { padding: 0 6px 0 1px; }
.con-filter:hover { background-color: #464646; }
.con-filter:checked { background-color: #505050; }
.con-list { flex-grow: 1; }
.con-empty { position: absolute; left: 0; right: 0; top: 46px; -unity-text-align: upper-center; color: #7F7F7F; }
.con-row { flex-direction: row; align-items: center; height: 20px; padding-right: 6px; }
.con-icon { width: 14px; height: 14px; margin: 0 5px 0 2px; flex-shrink: 0; }
.con-row__text { flex-grow: 1; flex-shrink: 1; padding: 0; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.con-row--warn .con-row__text { color: #F4BC02; }
.con-row--error .con-row__text { color: #FF7B76; }
.con-row--exception .con-row__text { color: #FF7AA2; }
.con-badge { padding: 0 6px; border-radius: 8px; background-color: #585858; color: #EEEEEE; font-size: 10.5px; margin-left: 4px; }
.con-detail { height: 38%; max-height: 180px; min-height: 48px; flex-shrink: 0; border-top-width: 1px; border-color: #232323; background-color: #282828; }
.con-detail-content { padding: 4px 6px; }
.con-line { padding: 0; white-space: nowrap; }
.con-line--link { color: #8CC2FF; cursor: link; }
.con-line--link:hover { color: #B5D8FF; }
)USS";

struct ConsoleRow { size_t index; int count; };
struct ConsoleState {
    std::vector<ConsoleRow> rows;
    std::unordered_map<std::string, size_t> groups;   // collapse: level|message -> row
    size_t scanned = 0;                               // log entries already filtered into rows
    std::string filterKey;
    uint64_t version = ~0ull;
    int detailFor = -2;
    size_t lastCount = 0;
};
ConsoleState g_con;
}  // namespace

void EditorApp::DrawUITKConsole() {
    if (!uitkConsole_) {
        uitkConsole_ = std::make_unique<UIToolkitHost>(renderer_, "Console");
        uitkConsole_->Panel().AddThemeSheet(StyleSheet::Parse(kConsoleUss, "builtin:console.uss"));
        VisualElement* root = uitkConsole_->Root();
        auto* bar = root->AddNew<VisualElement>();
        bar->AddClass("con-toolbar");
        bar->AddNew<Button>("Clear", [this] { Log::Clear(); logVersion_ = ~0ull; selectedLog_ = -1; });
        auto pref = [&](const char* label, bool& value, const char* tip) {
            auto* t = bar->AddNew<Toggle>();
            t->SetText(label);
            t->SetValue(value, false);
            if (tip) t->tooltip = tip;
            t->RegisterCallback(EventType::Change, [this, t, &value](Event& e) {
                if (e.target != t) return;
                value = t->Value();
                SavePreferences();
            });
        };
        pref("Collapse", prefs_.consoleCollapse, nullptr);
        pref("Clear on Play", prefs_.consoleClearOnPlay, nullptr);
        pref("Clear on Build", prefs_.consoleClearOnBuild, nullptr);
        pref("Error Pause", prefs_.consoleErrorPause, "Pause Play mode when an error or exception is logged");
        auto* search = bar->AddNew<TextField>();
        search->name = "search";
        search->AddClass("con-search");
        search->input->placeholder = "Search...";
        search->SetValue(consoleSearch_, false);
        search->RegisterCallback(EventType::Change, [this, search](Event& e) { if (e.target == search) consoleSearch_ = search->Value(); });
        // Level filters: toggle buttons with the level's icon and its count (like Unity's).
        auto filter = [&](const char* name, icons::Id icon, const char* tip, bool& value) {
            auto* t = bar->AddNew<Toggle>();
            t->name = name;
            t->tooltip = tip;
            t->AddClass("con-filter");
            t->SetValue(value, false);
            t->generateVisualContent = [t, icon](Painter& p, const Rect& r) {
                icons::Draw(p, {4, (r.h - 13) * 0.5f, 13, 13}, icon, {1, 1, 1, t->Value() ? 1.0f : 0.45f});
            };
            t->RegisterCallback(EventType::Change, [t, &value](Event& e) {
                if (e.target != t) return;
                value = t->Value();
                t->MarkDirtyRepaint();
            });
        };
        filter("f-info", icons::Id::Info, "Show messages", showInfo_);
        filter("f-warn", icons::Id::Warning, "Show warnings", showWarn_);
        filter("f-error", icons::Id::Error, "Show errors", showError_);

        auto* list = root->AddNew<ListView>();
        list->name = "list";
        list->AddClass("con-list");
        auto* empty = root->AddNew<Label>();
        empty->name = "empty";
        empty->AddClass("con-empty");
        empty->pickingMode = PickingMode::Ignore;
        list->fixedItemHeight = 20;
        list->makeItem = [] {
            auto row = std::make_unique<VisualElement>();
            row->AddClass("con-row");
            auto* icon = row->AddNew<VisualElement>();
            icon->AddClass("con-icon");
            VisualElement* rowRaw = row.get();
            icon->generateVisualContent = [rowRaw](Painter& p, const Rect& r) {
                bool err = rowRaw->HasClass("con-row--error") || rowRaw->HasClass("con-row--exception");
                icons::Draw(p, r, err ? icons::Id::Error : rowRaw->HasClass("con-row--warn") ? icons::Id::Warning : icons::Id::Info);
            };
            row->AddNew<Label>()->AddClass("con-row__text");
            row->AddNew<Label>()->AddClass("con-badge");
            return row;
        };
        list->bindItem = [this](VisualElement* row, int i) {
            if (i >= (int)g_con.rows.size()) return;
            const ConsoleRow& r = g_con.rows[(size_t)i];
            const LogEntry& e = logCache_[r.index];
            row->EnableClass("con-row--warn", e.level == LogLevel::Warning);
            row->EnableClass("con-row--error", e.level == LogLevel::Error);
            row->EnableClass("con-row--exception", e.level == LogLevel::Exception);
            row->ChildAt(0)->MarkDirtyRepaint();
            size_t nl = e.message.find('\n');
            char ts[32];
            std::snprintf(ts, sizeof(ts), "[%7.2f] ", e.timestamp);
            static_cast<Label*>(row->ChildAt(1))->SetText(ts + (nl == std::string::npos ? e.message : e.message.substr(0, nl)));
            auto* badge = static_cast<Label*>(row->ChildAt(2));
            badge->SetText(std::to_string(r.count));
            badge->SetStyle("display", r.count > 1 ? "" : "none");
            row->userJson["log"] = r.index;
        };
        list->onSelectionChanged = [this](const std::vector<int>& sel) {
            selectedLog_ = sel.empty() || sel[0] >= (int)g_con.rows.size() ? -1 : (int)g_con.rows[(size_t)sel[0]].index;
        };
        list->onItemsChosen = [this](const std::vector<int>& sel) {
            if (sel.empty() || sel[0] >= (int)g_con.rows.size()) return;
            const LogEntry& e = logCache_[g_con.rows[(size_t)sel[0]].index];
            std::string path;
            int line = 0;
            if (ScriptLocationIn(e.message, path, line)) OpenScript(projectRoot_ / fs::path(Widen(path)), line);
        };
        list->RegisterCallback(EventType::ContextClick, [this, list](Event& ev) {
            VisualElement* rowEl = ev.target;
            while (rowEl && !rowEl->HasClass("con-row")) rowEl = rowEl->Parent();
            if (!rowEl || !rowEl->userJson.contains("log")) return;
            size_t idx = rowEl->userJson["log"].get<size_t>();
            if (idx >= logCache_.size()) return;
            std::string msg = logCache_[idx].message;
            ShowMenu(*list->GetPanel(), ev.position, {{"Copy", [msg] { gui::SetClipboardText(msg.c_str()); }}});
        });
        auto* detail = root->AddNew<ScrollView>(ScrollView::VerticalAndHorizontal);
        detail->name = "detail";
        detail->AddClass("con-detail");
        detail->content->AddClass("con-detail-content");
    }
    VisualElement* root = uitkConsole_->Root();
    auto* list = root->Q<ListView>("list");
    auto* detail = root->Q<ScrollView>("detail");

    // The log copy is brought up to date incrementally: only new messages are copied and filtered.
    long long dropped = Log::Sync(logCache_, logVersion_);
    if (dropped != 0 && selectedLog_ >= 0) selectedLog_ = dropped < 0 || selectedLog_ < dropped ? -1 : selectedLog_ - (int)dropped;
    Log::Counts counts = Log::CountByLevel();
    auto count = [](size_t n) { return n > 999 ? std::string("999+") : std::to_string(n); };
    root->Q<Toggle>("f-info")->SetText(count(counts.info));
    root->Q<Toggle>("f-warn")->SetText(count(counts.warnings));
    root->Q<Toggle>("f-error")->SetText(count(counts.errors));

    // Rows: refiltered from the start when the filters change or the log was cleared, otherwise new messages are
    // appended (messages that fell off the front of the log drop their rows). Collapsed rows group identical
    // level + message.
    std::string key = consoleSearch_ + "|" + (showInfo_ ? "i" : "") + (showWarn_ ? "w" : "") + (showError_ ? "e" : "") + (prefs_.consoleCollapse ? "c" : "");
    bool refilter = key != g_con.filterKey || dropped < 0 || (dropped > 0 && prefs_.consoleCollapse);
    if (!refilter && dropped > 0) {
        size_t d = (size_t)dropped, gone = 0;
        while (gone < g_con.rows.size() && g_con.rows[gone].index < d) ++gone;
        g_con.rows.erase(g_con.rows.begin(), g_con.rows.begin() + (std::ptrdiff_t)gone);
        for (ConsoleRow& r : g_con.rows) r.index -= d;
        g_con.scanned -= std::min(g_con.scanned, d);
        g_con.lastCount -= std::min(g_con.lastCount, gone);
    }
    if (refilter) {
        g_con.filterKey = key;
        g_con.rows.clear();
        g_con.groups.clear();
        g_con.scanned = 0;
    }
    if (refilter || dropped != 0 || g_con.scanned != logCache_.size()) {
        std::string needle = consoleSearch_;
        std::transform(needle.begin(), needle.end(), needle.begin(), [](unsigned char c) { return (char)std::tolower(c); });
        auto& groups = g_con.groups;
        for (size_t i = g_con.scanned; i < logCache_.size(); ++i) {
            const LogEntry& e = logCache_[i];
            if (e.level == LogLevel::Info && !showInfo_) continue;
            if (e.level == LogLevel::Warning && !showWarn_) continue;
            if ((e.level == LogLevel::Error || e.level == LogLevel::Exception) && !showError_) continue;
            if (!needle.empty()) {
                std::string lower = e.message;
                std::transform(lower.begin(), lower.end(), lower.begin(), [](unsigned char c) { return (char)std::tolower(c); });
                if (lower.find(needle) == std::string::npos) continue;
            }
            if (prefs_.consoleCollapse) {
                auto [it, fresh] = groups.emplace(std::to_string((int)e.level) + "|" + e.message, g_con.rows.size());
                if (!fresh) { g_con.rows[it->second].count++; g_con.rows[it->second].index = i; continue; }
            }
            g_con.rows.push_back({i, 1});
        }
        g_con.scanned = logCache_.size();
        // Follow new messages while the list is scrolled to the bottom.
        bool atBottom = list->scrollView->ScrollOffset().y >= list->scrollView->MaxOffset().y - 30;
        list->SetItemCount((int)g_con.rows.size());
        list->RefreshItems();
        if (autoScroll_ && atBottom && g_con.rows.size() > g_con.lastCount && !g_con.rows.empty()) list->ScrollToItem((int)g_con.rows.size() - 1);
        g_con.lastCount = g_con.rows.size();
        auto* empty = root->Q<Label>("empty");
        empty->SetText(logCache_.empty() ? "No messages" : "No messages match the search and level filters");
        empty->SetStyle("display", g_con.rows.empty() ? "" : "none");
        int sel = -1;
        for (size_t i = 0; i < g_con.rows.size(); ++i) if ((int)g_con.rows[i].index == selectedLog_) sel = (int)i;
        list->SetSelection(sel >= 0 ? std::vector<int>{sel} : std::vector<int>{}, false);
        if (refilter || dropped != 0) g_con.detailFor = -2;   // the selected entry may have moved
    }

    // Detail pane: the full message; script locations open the file at the line.
    bool showDetail = selectedLog_ >= 0 && selectedLog_ < (int)logCache_.size();
    if (detail->Style().displayNone == showDetail) detail->SetStyle("display", showDetail ? "" : "none");
    if (showDetail && g_con.detailFor != selectedLog_) {
        g_con.detailFor = selectedLog_;
        detail->Clear();
        std::stringstream ss(logCache_[(size_t)selectedLog_].message);
        for (std::string line; std::getline(ss, line);) {
            auto* l = detail->AddNew<Label>(line);
            l->AddClass("con-line");
            std::string path;
            int ln = 0;
            if (ScriptLocationIn(line, path, ln)) {
                l->AddClass("con-line--link");
                l->tooltip = "Open " + path + ":" + std::to_string(ln);
                l->RegisterCallback(EventType::Click, [this, path, ln](Event&) { OpenScript(projectRoot_ / fs::path(Widen(path)), ln); });
            }
        }
        detail->SetScrollOffset({0, 0});
    }
    uitkConsole_->Draw("console");
}

}  // namespace prism::editor
