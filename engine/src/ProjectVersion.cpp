#include "prism/ProjectVersion.h"

namespace prism {

namespace {

fs::path VersionFile(const fs::path& root) { return root / "ProjectSettings" / "ProjectVersion.json"; }

// One upgrade step per format number: steps[i] upgrades format i+1 to i+2.
struct Step {
    const char* description;
    bool (*run)(const fs::path& root);
};

bool Format1To2(const fs::path& root) {
    // Format 2 adds Temp/ (editor lock) to the project's ignore list; projects keep working without it.
    fs::path ignore = root / ".gitignore";
    std::string text;
    if (!ReadTextFile(ignore, text)) return true;
    if (text.find("/Temp/") != std::string::npos) return true;
    if (!text.empty() && text.back() != '\n') text += '\n';
    return WriteTextFile(ignore, text + "/Temp/\n");
}

const Step kSteps[] = {
    {"Format 1 -> 2: add Temp/ to .gitignore", Format1To2},
};
static_assert(sizeof(kSteps) / sizeof(kSteps[0]) == kProjectFormat - 1, "one upgrade step per format version");

}  // namespace

int CompareVersions(const std::string& a, const std::string& b) {
    auto parts = [](const std::string& s) {
        std::vector<long> v;
        long cur = 0;
        bool any = false;
        for (char c : s) {
            if (std::isdigit((unsigned char)c)) { cur = cur * 10 + (c - '0'); any = true; }
            else if (c == '.') { v.push_back(cur); cur = 0; any = false; }
            else break;   // suffixes like "f1" / "-beta" are ignored
        }
        if (any || !v.empty()) v.push_back(cur);
        return v;
    };
    std::vector<long> x = parts(a), y = parts(b);
    for (size_t i = 0; i < std::max(x.size(), y.size()); ++i) {
        long p = i < x.size() ? x[i] : 0, q = i < y.size() ? y[i] : 0;
        if (p != q) return p < q ? -1 : 1;
    }
    return 0;
}

ProjectVersionInfo ReadProjectVersion(const fs::path& root) {
    ProjectVersionInfo v;
    std::string text;
    if (!ReadTextFile(VersionFile(root), text)) return v;
    Json j = Json::parse(text, nullptr, false);
    if (!j.is_object()) return v;
    v.editorVersion = j.value("editorVersion", std::string());
    v.format = j.value("formatVersion", 1);
    return v;
}

bool WriteProjectVersion(const fs::path& root) {
    Json j = Json::object({{"editorVersion", kEditorVersion}, {"formatVersion", kProjectFormat}});
    return WriteTextFile(VersionFile(root), j.dump(2) + "\n");
}

VersionCheck CheckProjectVersion(const ProjectVersionInfo& v) {
    if (v.format > kProjectFormat) return VersionCheck::Newer;
    if (!v.editorVersion.empty() && CompareVersions(v.editorVersion, kEditorVersion) > 0) return VersionCheck::Newer;
    if (v.format < kProjectFormat || v.editorVersion.empty() || CompareVersions(v.editorVersion, kEditorVersion) < 0)
        return VersionCheck::Older;
    return VersionCheck::Same;
}

bool UpgradeProject(const fs::path& root, std::vector<std::string>& log) {
    ProjectVersionInfo v = ReadProjectVersion(root);
    for (int f = std::max(v.format, 1); f < kProjectFormat; ++f) {
        const Step& s = kSteps[f - 1];
        if (!s.run(root)) {
            log.push_back(std::string("FAILED: ") + s.description);
            return false;
        }
        log.push_back(s.description);
    }
    return WriteProjectVersion(root);
}

}  // namespace prism
