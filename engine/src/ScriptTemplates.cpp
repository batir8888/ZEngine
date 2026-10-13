#include "prism/ScriptTemplates.h"

#include "prism/Assets.h"

namespace prism {

namespace {

std::string Identifier(const std::string& name) {
    std::string id;
    for (char c : name) id += (std::isalnum((unsigned char)c) || c == '_' || (unsigned char)c >= 0x80) ? c : '_';
    if (id.empty() || std::isdigit((unsigned char)id[0])) id = "_" + id;
    return id;
}

void ReplaceAll(std::string& s, const std::string& from, const std::string& to) {
    for (size_t p = 0; (p = s.find(from, p)) != std::string::npos; p += to.size()) s.replace(p, from.size(), to);
}

const std::vector<ScriptTemplate>& Builtins() {
    static const std::vector<ScriptTemplate> t = {
        {"MonoBehaviour Script", "NewBehaviour", ".cs",
         "using PrismEngine;\n\npublic class #SCRIPTNAME# : MonoBehaviour\n{\n    void Start()\n    {\n    }\n\n"
         "    void Update()\n    {\n    }\n}\n"},
        {"Empty C# Script", "NewScript", ".cs", "public class #SCRIPTNAME#\n{\n}\n"},
        {"C# Interface", "INewInterface", ".cs", "public interface #SCRIPTNAME#\n{\n}\n"},
        {"Edit Mode Test Script", "NewEditModeTests", ".cs",
         "using PrismEngine;\nusing PrismEngine.Testing;\n\npublic class #SCRIPTNAME#\n{\n    [Test]\n    public void Passes()\n    {\n"
         "        Assert.AreEqual(2, 1 + 1);\n    }\n}\n"},
        {"Play Mode Test Script", "NewPlayModeTests", ".cs",
         "using System.Collections;\nusing PrismEngine;\nusing PrismEngine.Testing;\n\npublic class #SCRIPTNAME#\n{\n    [PrismTest]\n"
         "    public IEnumerator RunsOverFrames()\n    {\n        var go = new GameObject(\"Probe\");\n        yield return null;\n"
         "        Assert.IsNotNull(go);\n    }\n}\n"},
        {"Assembly Definition", "NewAssembly", ".asmdef", "{\n    \"name\": \"#SCRIPTNAME#\",\n    \"references\": []\n}\n"},
        {"Assembly Definition Reference", "NewAssemblyReference", ".asmref", "{\n    \"reference\": \"\"\n}\n"},
        {"Test Assembly", "Tests", ".asmdef",
         "{\n    \"name\": \"#SCRIPTNAME#\",\n    \"references\": [],\n    \"includePlatforms\": [\"Editor\"],\n"
         "    \"defineConstraints\": [\"PRISM_INCLUDE_TESTS\"]\n}\n"},
    };
    return t;
}

}  // namespace

std::vector<ScriptTemplate> ScriptTemplates(const fs::path& projectRoot) {
    std::vector<ScriptTemplate> out = Builtins();
    std::error_code ec;
    fs::path dir = projectRoot / "Assets" / "ScriptTemplates";
    std::vector<std::pair<int, ScriptTemplate>> custom;
    for (auto& e : fs::directory_iterator(dir, ec)) {
        if (!e.is_regular_file(ec) || e.path().extension() != ".txt") continue;
        // "<order>-<Menu>-<DefaultName>.<ext>.txt"
        std::string stem = Narrow(e.path().stem().wstring());   // "<order>-<Menu>-<DefaultName>.<ext>"
        size_t a = stem.find('-'), b = stem.rfind('-'), dot = stem.rfind('.');
        if (a == std::string::npos || b == a || dot == std::string::npos || dot < b) continue;
        ScriptTemplate t;
        t.menu = stem.substr(a + 1, b - a - 1);
        t.defaultName = stem.substr(b + 1, dot - b - 1);
        t.extension = stem.substr(dot);
        t.custom = true;
        if (!ReadTextFile(e.path(), t.body) || t.menu.empty() || t.defaultName.empty()) continue;
        custom.emplace_back(std::atoi(stem.c_str()), std::move(t));
    }
    std::stable_sort(custom.begin(), custom.end(), [](auto& x, auto& y) { return x.first < y.first; });
    for (auto& [order, t] : custom) out.push_back(std::move(t));
    return out;
}

std::string ExpandScriptTemplate(const ScriptTemplate& t, const std::string& name) {
    std::string s = t.body;
    std::string id = t.extension == ".cs" ? Identifier(name) : name;
    std::string lower = id;
    std::transform(lower.begin(), lower.end(), lower.begin(), [](unsigned char c) { return (char)std::tolower(c); });
    ReplaceAll(s, "#SCRIPTNAME_LOWER#", lower);
    ReplaceAll(s, "#SCRIPTNAME#", id);
    ReplaceAll(s, "#ROOTNAMESPACE#", "");
    ReplaceAll(s, "#NOTRIM#", "");
    ReplaceAll(s, "\r\n", "\n");
    return s;
}

std::string CreateFromTemplate(const ScriptTemplate& t, const std::string& folder, const std::string& name) {
    AssetDatabase& db = AssetDatabase::Get();
    std::string rel = db.UniquePath(folder, name.empty() ? t.defaultName : name, t.extension);
    std::string fileName = fs::path(rel).stem().string();
    WriteTextFile(db.AbsolutePath(rel), ExpandScriptTemplate(t, fileName));
    db.Refresh();
    return rel;
}

}  // namespace prism
