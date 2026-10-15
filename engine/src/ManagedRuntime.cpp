#include "prism/ManagedRuntime.h"

#include "prism/Os.h"
#include "prism/WinCompat.h"

#include <coreclr_delegates.h>
#include <hostfxr.h>

#ifdef _WIN32
#define PRISM_HOSTFXR_LIB "hostfxr.dll"
#define PRISM_STR_(s) L##s
#else
#define PRISM_HOSTFXR_LIB "libhostfxr.so"
#define PRISM_STR_(s) s
#endif
#define PRISM_STR(s) PRISM_STR_(s)   // a string literal of the host's char_t

namespace prism {

namespace {
using InitFn = int(CORECLR_DELEGATE_CALLTYPE*)(const NativeApi*, ManagedApi*);

// Parses "10.0.12" style directory names for ordering.
bool ParseVersion(const std::string& s, int out[3]) {
    out[0] = out[1] = out[2] = 0;
    int idx = 0;
    size_t i = 0;
    auto digit = [](char c) { return c >= '0' && c <= '9'; };
    while (i < s.size() && idx < 3) {
        if (!digit(s[i])) return false;
        int v = 0;
        while (i < s.size() && digit(s[i])) v = v * 10 + (s[i++] - '0');
        out[idx++] = v;
        if (i < s.size()) {
            if (s[i] == '.') ++i;
            else break;  // pre-release suffix etc.
        }
    }
    return idx > 0;
}

// Finds hostfxr of the newest installed .NET host. Mirrors the standard nethost lookup:
// DOTNET_ROOT, then the registered install location, then the default install folders.
fs::path FindHostfxr() {
    std::vector<fs::path> roots;
    std::string env = os::GetEnv("DOTNET_ROOT");
    if (!env.empty()) roots.emplace_back(Widen(env));

#ifdef _WIN32
    HKEY key;
    if (RegOpenKeyExW(HKEY_LOCAL_MACHINE, L"SOFTWARE\\dotnet\\Setup\\InstalledVersions\\x64", 0, KEY_READ | KEY_WOW64_32KEY, &key) == ERROR_SUCCESS) {
        wchar_t loc[1024];
        DWORD size = sizeof(loc), type = 0;
        if (RegQueryValueExW(key, L"InstallLocation", nullptr, &type, (LPBYTE)loc, &size) == ERROR_SUCCESS && type == REG_SZ) roots.emplace_back(loc);
        RegCloseKey(key);
    }
    env = os::GetEnv("ProgramFiles");
    if (!env.empty()) roots.emplace_back(fs::path(Widen(env)) / L"dotnet");
#else
    // The location `dotnet` registers on install (written by the installer packages and dotnet-install).
    for (const char* reg : {"/etc/dotnet/install_location_x64", "/etc/dotnet/install_location"}) {
        std::string text;
        if (ReadTextFile(reg, text)) {
            while (!text.empty() && (text.back() == '\n' || text.back() == '\r' || text.back() == ' ')) text.pop_back();
            if (!text.empty()) roots.emplace_back(text);
            break;
        }
    }
    for (const char* dir : {"/usr/share/dotnet", "/usr/lib/dotnet", "/usr/lib64/dotnet", "/opt/dotnet", "/usr/local/share/dotnet"})
        roots.emplace_back(dir);
    fs::path home = os::HomeDirectory();
    if (!home.empty()) roots.emplace_back(home / ".dotnet");
#endif

    for (const fs::path& root : roots) {
        std::error_code ec;
        fs::path fxrDir = root / "host" / "fxr";
        if (!fs::is_directory(fxrDir, ec)) continue;
        fs::path best;
        int bestV[3] = {-1, -1, -1};
        for (auto& e : fs::directory_iterator(fxrDir, ec)) {
            if (!e.is_directory(ec)) continue;
            int v[3];
            if (!ParseVersion(Narrow(e.path().filename().wstring()), v)) continue;
            if (!fs::exists(e.path() / PRISM_HOSTFXR_LIB, ec)) continue;
            if (std::lexicographical_compare(bestV, bestV + 3, v, v + 3)) {
                std::copy(v, v + 3, bestV);
                best = e.path() / PRISM_HOSTFXR_LIB;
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
        Log::Error("{} not found. Is the .NET 10 runtime installed?", PRISM_HOSTFXR_LIB);
        return false;
    }
    int rc = 0;
    void* lib = os::LoadSharedLibrary(hostfxrPath);
    if (!lib) { Log::Error("Failed to load hostfxr"); return false; }

    auto initFn = (hostfxr_initialize_for_runtime_config_fn)os::Symbol(lib, "hostfxr_initialize_for_runtime_config");
    auto getDelegate = (hostfxr_get_runtime_delegate_fn)os::Symbol(lib, "hostfxr_get_runtime_delegate");
    auto closeFn = (hostfxr_close_fn)os::Symbol(lib, "hostfxr_close");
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
    rc = load(assembly.c_str(), PRISM_STR("PrismEngine.Interop.NativeEntry, PrismEngine"), PRISM_STR("Initialize"), UNMANAGEDCALLERSONLY_METHOD,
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
