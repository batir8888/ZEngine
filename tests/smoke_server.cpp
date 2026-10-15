// Dedicated server smoke test (FR-NET-04): the player runs a project with --server — no window, graphics or audio —
// ticks the game, reports Application.isBatchMode and stops on Application.Quit.
#include "TestCompat.h"

#include <cstdio>

#include "prism/Core.h"
#include "prism/Vcs.h"

using namespace prism;

static int g_failures = 0;
#define CHECK(cond)                                                                   \
    do {                                                                              \
        if (!(cond)) { std::printf("FAIL %s:%d  %s\n", __FILE__, __LINE__, #cond); ++g_failures; } \
    } while (0)

int main() {
    fs::path bin = fs::current_path();
    fs::path project = bin / "server_smoke";
    std::error_code ec;
    fs::remove_all(project, ec);
    fs::create_directories(project / "Assets" / "Scenes", ec);
    fs::create_directories(project / "Assets" / "Scripts", ec);
    fs::create_directories(project / "ProjectSettings", ec);
    WriteTextFile(project / "ProjectSettings" / "ProjectSettings.json", R"({"startScene": "Assets/Scenes/Main.scene", "productName": "Server Smoke"})");
    WriteTextFile(project / "Assets" / "Scenes" / "Main.scene", R"({
  "format": "prism.scene", "version": 1, "name": "Main",
  "objects": [
    {"id": 1, "name": "Probe", "active": true, "parent": 0,
     "components": [{"type": "Transform", "props": {}}, {"type": "Script", "props": {"scriptType": "ServerProbe"}}]}
  ]
})");
    WriteTextFile(project / "Assets" / "Scripts" / "ServerProbe.cs", R"(using PrismEngine;

public class ServerProbe : MonoBehaviour
{
    int ticks;
    void Update()
    {
        ticks++;
        if (ticks == 10)
        {
            System.IO.File.WriteAllText(System.IO.Path.Combine(Application.dataPath, "..", "server-result.txt"),
                "batch=" + Application.isBatchMode + " ticks=" + ticks);
            Application.Quit();
        }
    }
}
)");
    VcsResult r = RunProcess(Narrow((bin / (std::wstring(L"prism_player") + PRISM_EXE_SUFFIX)).wstring()),
                             {"--server", "--compile", "--project", Narrow(project.wstring()), "--frames", "200"}, project, 180000);
    if (!r.ok) std::printf("%s\n", r.output.c_str());
    CHECK(r.ok);
    CHECK(r.output.find("Server running") != std::string::npos);
    std::string text;
    CHECK(ReadTextFile(project / "server-result.txt", text));
    CHECK(text == "batch=True ticks=10");
    CHECK(fs::exists(project / "Logs" / "server.log"));

    fs::remove_all(project, ec);
    if (g_failures == 0) std::printf("server smoke test: OK\n");
    else std::printf("server smoke test: %d failure(s)\n", g_failures);
    return g_failures == 0 ? 0 : 1;
}
