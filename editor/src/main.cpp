#include "EditorPlatform.h"

#include "EditorApp.h"
#include "prism/Os.h"

#ifdef _WIN32
int WINAPI wWinMain(HINSTANCE, HINSTANCE, PWSTR, int) {
    int argc = 0;
    wchar_t** argv = CommandLineToArgvW(GetCommandLineW(), &argc);
    std::vector<std::wstring> args;
    for (int i = 1; i < argc; ++i) args.push_back(argv[i]);
    LocalFree(argv);

    prism::editor::EditorApp app;
    return app.Run(args);
}
#else
int main(int argc, char** argv) {
    prism::os::InitLocale();
    std::vector<std::wstring> args;
    for (int i = 1; i < argc; ++i) args.push_back(prism::Widen(argv[i]));
    prism::editor::EditorApp app;
    return app.Run(args);
}
#endif
