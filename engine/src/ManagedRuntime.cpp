#include "prism/ManagedRuntime.h"

#include <windows.h>

#include <coreclr_delegates.h>
#include <hostfxr.h>

namespace prism {

namespace {
using InitFn = int(CORECLR_DELEGATE_CALLTYPE*)(const NativeApi*, ManagedApi*);

// Parses "10.0.12" style directory names for ordering.
bool ParseVersion(const std::wstring& s, int out[3]) {
    out[0] = out[1] = out[2] = 0;
    int idx = 0;
    size_t i = 0;
    while (i < s.size() && idx < 3) {
        if (!iswdigit(s[i])) return false;
        int v = 0;
        while (i < s.size() && iswdigit(s[i])) v = v * 10 + (s[i++] - L'0');
        out[idx++] = v;
        if (i < s.size()) {
            if (s[i] == L'.') ++i;
            else break;  // pre-release suffix etc.
        }
    }
    return idx > 0;
}

// Finds hostfxr.dll of the newest installed .NET host. Mirrors the standard nethost lookup:
// DOTNET_ROOT, then the registered install location, then %ProgramFiles%\dotnet.
fs::path FindHostfxr() {
    std::vector<fs::path> roots;
    wchar_t env[1024];
    DWORD n = GetEnvironmentVariableW(L"DOTNET_ROOT", env, (DWORD)std::size(env));
    if (n > 0 && n < std::size(env)) roots.emplace_back(env);

    HKEY key;
    if (RegOpenKeyExW(HKEY_LOCAL_MACHINE, L"SOFTWARE\\dotnet\\Setup\\InstalledVersions\\x64", 0, KEY_READ | KEY_WOW64_32KEY, &key) == ERROR_SUCCESS) {
        wchar_t loc[1024];
        DWORD size = sizeof(loc), type = 0;
        if (RegQueryValueExW(key, L"InstallLocation", nullptr, &type, (LPBYTE)loc, &size) == ERROR_SUCCESS && type == REG_SZ) roots.emplace_back(loc);
        RegCloseKey(key);
    }
    n = GetEnvironmentVariableW(L"ProgramFiles", env, (DWORD)std::size(env));
    if (n > 0 && n < std::size(env)) roots.emplace_back(fs::path(env) / L"dotnet");

    for (const fs::path& root : roots) {
        std::error_code ec;
        fs::path fxrDir = root / L"host" / L"fxr";
        if (!fs::is_directory(fxrDir, ec)) continue;
        fs::path best;
        int bestV[3] = {-1, -1, -1};
        for (auto& e : fs::directory_iterator(fxrDir, ec)) {
            if (!e.is_directory(ec)) continue;
            int v[3];
            if (!ParseVersion(e.path().filename().wstring(), v)) continue;
            if (!fs::exists(e.path() / L"hostfxr.dll", ec)) continue;
            if (std::lexicographical_compare(bestV, bestV + 3, v, v + 3)) {
                std::copy(v, v + 3, bestV);
                best = e.path() / L"hostfxr.dll";
            }
        }
        if (!best.empty()) return best;
    }
    return {};
}
}  // namespace

bool ManagedRuntime::Start(const fs::path& managedDir, const NativeApi& nativeApi) {
    if (running_) return true;
    dir_ = managedDir;

    fs::path assembly = managedDir / "PrismEngine.dll";
    fs::path runtimeConfig = managedDir / "PrismEngine.runtimeconfig.json";
    if (!fs::exists(assembly) || !fs::exists(runtimeConfig)) {
        Log::Error("Managed runtime files not found in '{}'", Narrow(managedDir.wstring()));
        return false;
    }

    // Locate hostfxr for the installed .NET runtime.
    fs::path hostfxrPath = FindHostfxr();
    if (hostfxrPath.empty()) {
        Log::Error("hostfxr.dll not found. Is the .NET 10 runtime installed?");
        return false;
    }
    int rc = 0;
    HMODULE lib = LoadLibraryW(hostfxrPath.c_str());
    if (!lib) { Log::Error("Failed to load hostfxr"); return false; }

    auto initFn = (hostfxr_initialize_for_runtime_config_fn)GetProcAddress(lib, "hostfxr_initialize_for_runtime_config");
    auto getDelegate = (hostfxr_get_runtime_delegate_fn)GetProcAddress(lib, "hostfxr_get_runtime_delegate");
    auto closeFn = (hostfxr_close_fn)GetProcAddress(lib, "hostfxr_close");
    if (!initFn || !getDelegate || !closeFn) { Log::Error("hostfxr exports missing"); return false; }

    hostfxr_handle ctx = nullptr;
    rc = initFn(runtimeConfig.c_str(), nullptr, &ctx);
    if (rc < 0 || !ctx) {
        Log::Error("hostfxr_initialize_for_runtime_config failed (0x{:08X})", (unsigned)rc);
        if (ctx) closeFn(ctx);
        return false;
    }

    load_assembly_and_get_function_pointer_fn load = nullptr;
    rc = getDelegate(ctx, hdt_load_assembly_and_get_function_pointer, (void**)&load);
    closeFn(ctx);
    if (rc != 0 || !load) {
        Log::Error("Failed to obtain load_assembly_and_get_function_pointer (0x{:08X})", (unsigned)rc);
        return false;
    }

    InitFn init = nullptr;
    rc = load(assembly.c_str(), L"PrismEngine.Interop.NativeEntry, PrismEngine", L"Initialize", UNMANAGEDCALLERSONLY_METHOD,
              nullptr, (void**)&init);
    if (rc != 0 || !init) {
        Log::Error("Failed to bind managed entry point (0x{:08X})", (unsigned)rc);
        return false;
    }

    api_ = {};
    api_.size = sizeof(ManagedApi);
    int ok = init(&nativeApi, &api_);
    if (ok == 0) {
        Log::Error("Managed initialization failed (interop version mismatch?)");
        return false;
    }
    running_ = true;
    Log::Info("CoreCLR started (.NET managed layer loaded from '{}')", Narrow(managedDir.wstring()));
    return true;
}

void ManagedRuntime::Shutdown() {
    if (!running_) return;
    if (api_.Shutdown) api_.Shutdown();
    api_ = {};
    running_ = false;
    // The CLR cannot be unloaded from a process; it stays resident until exit.
}

}  // namespace prism
