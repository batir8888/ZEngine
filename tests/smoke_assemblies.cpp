// Assembly definitions smoke test: asmdef/asmref layout, references, defines, platforms, incremental builds,
// player compilation and IDE projects (FR-SCR-03).
#include <windows.h>

#include <cstdio>

#include "prism/Engine.h"
#include "prism/ScriptSolution.h"

using namespace prism;

static int g_failures = 0;
#define CHECK(cond)                                                                                \
    do {                                                                                           \
        if (!(cond)) { std::printf("FAIL %s:%d  %s\n", __FILE__, __LINE__, #cond); ++g_failures; } \
    } while (0)

static fs::path ExeDir() {
    wchar_t buf[MAX_PATH];
    GetModuleFileNameW(nullptr, buf, MAX_PATH);
    return fs::path(buf).parent_path();
}

static bool Contains(const fs::path& file, const std::string& needle) {
    std::string text;
    return ReadTextFile(file, text) && text.find(needle) != std::string::npos;
}

int main() {
    fs::path root = ExeDir() / "asm_smoke_project";
    std::error_code ec;
    fs::remove_all(root, ec);
    CHECK(CreateProjectOnDisk(root, "AsmSmoke"));
    fs::path assets = root / "Assets";

    // Game.Core: an asmdef folder plus a subfolder joined through an .asmref (same assembly: internals are visible).
    WriteTextFile(assets / "Core" / "Game.Core.asmdef", R"({ "name": "Game.Core" })");
    WriteTextFile(assets / "Core" / "Health.cs", R"(using PrismEngine;
namespace Game {
    public static class Health { public static int Max => 100; internal static int Secret => 5; }
    public class HealthComp : MonoBehaviour { public int hp = Health.Max; }
}
)");
    WriteTextFile(assets / "Core" / "Extra" / "Extra.asmref", R"({ "reference": "Game.Core" })");
    WriteTextFile(assets / "Core" / "Extra" / "Bonus.cs", R"(namespace Game {
    public static class Bonus { public static int Value => Health.Max + Health.Secret; }
}
)");
    // Game.Play references Game.Core; a version define on the engine and the project define MY_DEFINE.
    WriteTextFile(assets / "Gameplay" / "Game.Play.asmdef", R"J({
    "name": "Game.Play",
    "references": ["Game.Core"],
    "versionDefines": [ { "name": "PrismEngine", "expression": "[0.1,99.0)", "define": "HAS_PRISM" },
                        { "name": "PrismEngine", "expression": "99.0", "define": "FUTURE_PRISM" } ]
})J");
    WriteTextFile(assets / "Gameplay" / "PlayerComp.cs", R"(using PrismEngine;
namespace Game {
    public class PlayerComp : MonoBehaviour {
        public int score;
        void Start() {
            score = Bonus.Value;
#if HAS_PRISM && MY_DEFINE && !FUTURE_PRISM && PRISM_EDITOR
            score += 1000;
#endif
        }
    }
}
)");
    // Editor-only and constrained assemblies.
    WriteTextFile(assets / "EditorTools" / "Game.EditorTools.asmdef", R"({ "name": "Game.EditorTools", "includePlatforms": ["Editor"] })");
    WriteTextFile(assets / "EditorTools" / "ToolBehaviour.cs", "using PrismEngine;\npublic class ToolBehaviour : MonoBehaviour {}\n");
    WriteTextFile(assets / "Optional" / "Game.Optional.asmdef", R"({ "name": "Game.Optional", "defineConstraints": ["FEATURE_X"] })");
    WriteTextFile(assets / "Optional" / "Broken.cs", "this does not compile, which is fine while FEATURE_X is undefined\n");
    // Loose scripts land in Assembly-CSharp, which sees auto-referenced assemblies.
    WriteTextFile(assets / "Scripts" / "UsesCore.cs", "using PrismEngine;\npublic class UsesCore : MonoBehaviour { public int v = Game.Bonus.Value; }\n");

    Engine::Config cfg;
    cfg.projectRoot = root;
    cfg.managedDir = ExeDir() / "managed";
    Engine& engine = Engine::Get();
    CHECK(engine.Initialize(cfg));
    engine.MutableSettings().scriptingDefines = "MY_DEFINE; OTHER";
    CHECK(engine.ScriptSourcesChanged());   // defines are part of the script signature
    CHECK(engine.RebuildScripts());
    if (!engine.ScriptsOk()) std::printf("%s\n", engine.ScriptDiagnostics().c_str());
    for (const char* t : {"Game.HealthComp", "Game.PlayerComp", "UsesCore", "ToolBehaviour", "Spinner"})
        CHECK(engine.Scripts().HasType(t));

    fs::path out = root / "Library" / "ScriptAssemblies";
    CHECK(fs::exists(out / "Game.Core.dll") && fs::exists(out / "Game.Play.dll") && fs::exists(out / "Assembly-CSharp.dll"));
    CHECK(!fs::exists(out / "Game.Optional.dll"));
    {
        std::string text;
        ReadTextFile(out / "Assemblies.json", text);
        Json m = Json::parse(text, nullptr, false);
        std::vector<std::string> order;
        bool optionalExcluded = false;
        for (auto& a : m["assemblies"]) {
            order.push_back(a["name"].get<std::string>());
            if (a["name"] == "Game.Optional") optionalExcluded = a["compiled"] == false && a["excludedReason"] == "defineConstraints";
        }
        auto pos = [&](const std::string& n) { return std::find(order.begin(), order.end(), n) - order.begin(); };
        CHECK(pos("Game.Core") < pos("Game.Play") && pos("Game.Play") < pos("Assembly-CSharp"));
        CHECK(order.back() == "Assembly-CSharp");
        CHECK(optionalExcluded);
    }

    // Play mode: types from several assemblies cooperate.
    Scene& scene = engine.GetScene();
    scene.Clear();
    GameObject* go = scene.Create("Player");
    auto* sc = static_cast<ScriptComponent*>(go->AddComponent("Script"));
    sc->scriptType = "Game.PlayerComp";
    CHECK(engine.EnterPlay());
    engine.Tick(1.0f / 60.0f);
    int score = engine.Scripts().LiveFields(*sc).value("score", 0);
    std::printf("score: %d\n", score);
    CHECK(score == 1105);
    engine.ExitPlay();

    // Incremental: touching a loose script rebuilds Assembly-CSharp only.
    auto coreStamp = fs::last_write_time(out / "Game.Core.dll");
    auto mainStamp = fs::last_write_time(out / "Assembly-CSharp.dll");
    Sleep(20);
    WriteTextFile(assets / "Scripts" / "UsesCore.cs", "using PrismEngine;\npublic class UsesCore : MonoBehaviour { public int v = Game.Bonus.Value + 1; }\n");
    CHECK(engine.RebuildScripts());
    CHECK(fs::last_write_time(out / "Game.Core.dll") == coreStamp);
    CHECK(fs::last_write_time(out / "Assembly-CSharp.dll") != mainStamp);

    // Errors: reference cycles and unknown references are reported against the .asmdef.
    WriteTextFile(assets / "Core" / "Game.Core.asmdef", R"({ "name": "Game.Core", "references": ["Game.Play"] })");
    CHECK(!engine.RebuildScripts());
    CHECK(engine.ScriptDiagnostics().find("PRISM0007") != std::string::npos);
    WriteTextFile(assets / "Core" / "Game.Core.asmdef", R"({ "name": "Game.Core", "references": ["Nope"] })");
    CHECK(!engine.RebuildScripts());
    CHECK(engine.ScriptDiagnostics().find("Assets/Core/Game.Core.asmdef: error PRISM0005") != std::string::npos);
    WriteTextFile(assets / "Core" / "Game.Core.asmdef", R"({ "name": "Game.Core" })");
    // A failing assembly blocks its dependents with a clear message.
    WriteTextFile(assets / "Core" / "Oops.cs", "namespace Game { class Oops { int x = \"s\"; } }\n");
    CHECK(!engine.RebuildScripts());
    CHECK(engine.ScriptDiagnostics().find("CS0029") != std::string::npos);
    CHECK(engine.ScriptDiagnostics().find("'Game.Play' was not compiled because 'Game.Core' has errors") != std::string::npos);
    fs::remove(assets / "Core" / "Oops.cs");
    CHECK(engine.RebuildScripts());

    // Player compilation: no editor-only assembly, no PRISM_EDITOR.
    {
        fs::path playerOut = root / "Temp" / "PlayerScripts";
        std::string diag;
        CHECK(engine.Scripts().CompileProject(root, playerOut, "WindowsStandalone64", {}, diag));
        CHECK(fs::exists(playerOut / "Game.Play.dll") && fs::exists(playerOut / "Assembly-CSharp.dll"));
        CHECK(!fs::exists(playerOut / "Game.EditorTools.dll"));
        CHECK(Contains(playerOut / "Assemblies.json", "\"WindowsStandalone64\""));
        CHECK(!Contains(playerOut / "Assemblies.json", "PRISM_EDITOR"));
    }

    // IDE: one project per assembly, references between them, folders removed from Assembly-CSharp.
    {
        bool ok = false;
        ScriptSolutionFiles f = WriteScriptSolution(root, ExeDir() / "managed", &ok);
        CHECK(ok);
        CHECK(Contains(root / "Game.Core.csproj", "<Compile Include=\"Assets\\Core\\**\\*.cs\" />"));
        CHECK(!Contains(root / "Game.Core.csproj", "Assets\\Core\\Extra\\**\\*.cs"));   // covered by the parent folder
        CHECK(Contains(root / "Game.Play.csproj", "<ProjectReference Include=\"Game.Core.csproj\" />"));
        CHECK(Contains(root / "Game.Play.csproj", "HAS_PRISM"));
        CHECK(Contains(root / "Assembly-CSharp.csproj", "<Compile Remove=\"Assets\\Gameplay\\**\" />"));
        CHECK(Contains(f.slnx, "Game.Play.csproj") && Contains(f.sln, "\"Game.Core\""));
    }

    engine.Shutdown();
    if (g_failures == 0) std::printf("ALL OK\n");
    else std::printf("%d FAILURE(S)\n", g_failures);
    return g_failures == 0 ? 0 : 1;
}
