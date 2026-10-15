#include "ScriptIde.h"

#ifdef _WIN32
#include <windows.h>

#include <objbase.h>
#include <oleauto.h>
#include <shellapi.h>
#endif

#include <algorithm>
#include <cstdio>
#include <thread>

#include "EditorUtil.h"
#include "prism/Os.h"
#include "prism/ScriptSolution.h"

namespace prism::editor {

SolutionFormat ParseSolutionFormat(const std::string& s) {
    if (s == "sln") return SolutionFormat::Sln;
    if (s == "slnx") return SolutionFormat::Slnx;
    return SolutionFormat::Auto;
}

const char* SolutionFormatName(SolutionFormat f) {
    switch (f) {
        case SolutionFormat::Sln: return "sln";
        case SolutionFormat::Slnx: return "slnx";
        default: return "auto";
    }
}

#ifdef _WIN32

namespace {

// ------------------------------- IDE discovery ----------------------------------------
std::string Capture(const std::wstring& commandLine) {
    std::string out;
    FILE* p = _wpopen(commandLine.c_str(), L"rt");
    if (!p) return out;
    char buf[512];
    while (std::fgets(buf, sizeof(buf), p)) out += buf;
    _pclose(p);
    return out;
}

std::string FirstLine(std::string s) {
    size_t e = s.find_first_of("\r\n");
    if (e != std::string::npos) s.resize(e);
    return s;
}

std::wstring EnvVar(const wchar_t* name) {
    wchar_t buf[MAX_PATH * 2];
    DWORD n = GetEnvironmentVariableW(name, buf, (DWORD)std::size(buf));
    return n > 0 && n < std::size(buf) ? std::wstring(buf, n) : std::wstring();
}

struct VisualStudio {
    fs::path devenv;
    int major = 0, minor = 0;
    bool found = false;
    bool SupportsSlnx() const { return major > 17 || (major == 17 && minor >= 10); }
};

const VisualStudio& FindVisualStudio() {
    static VisualStudio vs = [] {
        VisualStudio v;
        std::wstring pf86 = EnvVar(L"ProgramFiles(x86)");
        if (pf86.empty()) return v;
        fs::path vswhere = fs::path(pf86) / L"Microsoft Visual Studio" / L"Installer" / L"vswhere.exe";
        std::error_code ec;
        if (!fs::exists(vswhere, ec)) return v;
        std::wstring base = L"\"" + vswhere.wstring() + L"\" -latest -prerelease -products * -format value -nologo -property ";
        std::string exe = FirstLine(Capture(L"\"" + base + L"productPath\"" ));
        std::string ver = FirstLine(Capture(L"\"" + base + L"installationVersion\""));
        if (exe.empty()) return v;
        v.devenv = fs::path(Widen(exe));
        if (!fs::exists(v.devenv, ec)) return v;
        std::sscanf(ver.c_str(), "%d.%d", &v.major, &v.minor);
        v.found = true;
        return v;
    }();
    return vs;
}

fs::path FindRider() {
    std::error_code ec;
    std::vector<fs::path> hits;
    auto scan = [&](const fs::path& dir, const std::wstring& prefix) {
        if (!fs::is_directory(dir, ec)) return;
        for (auto& e : fs::directory_iterator(dir, ec)) {
            std::wstring n = e.path().filename().wstring();
            if (n.rfind(prefix, 0) != 0) continue;
            fs::path exe = e.path() / L"bin" / L"rider64.exe";
            if (fs::exists(exe, ec)) hits.push_back(exe);
        }
    };
    if (auto pf = EnvVar(L"ProgramFiles"); !pf.empty()) scan(fs::path(pf) / L"JetBrains", L"JetBrains Rider");
    if (auto la = EnvVar(L"LOCALAPPDATA"); !la.empty()) {
        fs::path exe = fs::path(la) / L"Programs" / L"Rider" / L"bin" / L"rider64.exe";
        if (fs::exists(exe, ec)) hits.push_back(exe);
    }
    if (hits.empty()) return {};
    std::sort(hits.begin(), hits.end());
    return hits.back();
}

fs::path FindVsCode() {
    std::error_code ec;
    for (const wchar_t* var : {L"LOCALAPPDATA", L"ProgramFiles"}) {
        std::wstring base = EnvVar(var);
        if (base.empty()) continue;
        fs::path exe = fs::path(base) / (std::wstring(var) == L"LOCALAPPDATA" ? L"Programs" : L"") / L"Microsoft VS Code" / L"Code.exe";
        if (fs::exists(exe, ec)) return exe;
    }
    return {};
}

bool Launch(const std::wstring& exe, const std::wstring& args) {
    std::wstring cmd = L"\"" + exe + L"\" " + args;
    STARTUPINFOW si{};
    si.cb = sizeof(si);
    PROCESS_INFORMATION pi{};
    if (!CreateProcessW(nullptr, cmd.data(), nullptr, nullptr, FALSE, 0, nullptr, nullptr, &si, &pi)) return false;
    CloseHandle(pi.hThread);
    CloseHandle(pi.hProcess);
    return true;
}

// ------------------------- Visual Studio through its automation model --------------------
// Late-bound IDispatch helpers (no type library / ATL needed).
struct Disp {
    IDispatch* p = nullptr;
    Disp() = default;
    explicit Disp(IDispatch* d) : p(d) {}
    Disp(const Disp&) = delete;
    Disp& operator=(const Disp&) = delete;
    Disp(Disp&& o) noexcept : p(o.p) { o.p = nullptr; }
    Disp& operator=(Disp&& o) noexcept {
        if (this != &o) { reset(); p = o.p; o.p = nullptr; }
        return *this;
    }
    ~Disp() { reset(); }
    void reset() { if (p) { p->Release(); p = nullptr; } }
    explicit operator bool() const { return p != nullptr; }
};

HRESULT CallDispatch(IDispatch* d, const wchar_t* name, WORD flags, VARIANT* result, VARIANT* args = nullptr, int argc = 0) {
    if (!d) return E_POINTER;
    DISPID id;
    LPOLESTR n = const_cast<LPOLESTR>(name);
    HRESULT hr = d->GetIDsOfNames(IID_NULL, &n, 1, LOCALE_USER_DEFAULT, &id);
    if (FAILED(hr)) return hr;
    // IDispatch takes arguments in reverse order.
    std::vector<VARIANT> rev((size_t)argc);
    for (int i = 0; i < argc; ++i) rev[(size_t)i] = args[argc - 1 - i];
    DISPPARAMS dp{rev.empty() ? nullptr : rev.data(), nullptr, (UINT)argc, 0};
    if (flags == DISPATCH_PROPERTYPUT) {
        DISPID named = DISPID_PROPERTYPUT;
        dp.rgdispidNamedArgs = &named;
        dp.cNamedArgs = 1;
    }
    return d->Invoke(id, IID_NULL, LOCALE_USER_DEFAULT, flags, &dp, result, nullptr, nullptr);
}

Disp GetObjectProp(IDispatch* d, const wchar_t* name) {
    VARIANT v;
    VariantInit(&v);
    if (SUCCEEDED(CallDispatch(d, name, DISPATCH_PROPERTYGET, &v)) && v.vt == VT_DISPATCH && v.pdispVal) {
        IDispatch* r = v.pdispVal;
        r->AddRef();
        VariantClear(&v);
        return Disp(r);
    }
    VariantClear(&v);
    return {};
}

std::wstring GetStringProp(IDispatch* d, const wchar_t* name) {
    VARIANT v;
    VariantInit(&v);
    std::wstring s;
    if (SUCCEEDED(CallDispatch(d, name, DISPATCH_PROPERTYGET, &v)) && v.vt == VT_BSTR && v.bstrVal) s = v.bstrVal;
    VariantClear(&v);
    return s;
}

std::wstring Lower(std::wstring s) {
    for (auto& c : s) c = (wchar_t)towlower(c);
    return s;
}

// A running Visual Studio whose loaded solution is one of `solutions`.
Disp FindDte(const std::vector<std::wstring>& solutions) {
    Disp found;
    IRunningObjectTable* rot = nullptr;
    if (FAILED(GetRunningObjectTable(0, &rot)) || !rot) return found;
    IEnumMoniker* en = nullptr;
    IBindCtx* ctx = nullptr;
    if (SUCCEEDED(rot->EnumRunning(&en)) && SUCCEEDED(CreateBindCtx(0, &ctx))) {
        IMoniker* mon = nullptr;
        while (!found && en->Next(1, &mon, nullptr) == S_OK) {
            LPOLESTR name = nullptr;
            if (SUCCEEDED(mon->GetDisplayName(ctx, nullptr, &name)) && name) {
                if (wcsncmp(name, L"!VisualStudio.DTE", 17) == 0) {
                    IUnknown* unk = nullptr;
                    if (SUCCEEDED(rot->GetObject(mon, &unk)) && unk) {
                        IDispatch* disp = nullptr;
                        if (SUCCEEDED(unk->QueryInterface(IID_IDispatch, (void**)&disp)) && disp) {
                            Disp dte(disp);
                            Disp sol = GetObjectProp(dte.p, L"Solution");
                            std::wstring full = sol ? Lower(GetStringProp(sol.p, L"FullName")) : L"";
                            if (!full.empty() && std::find(solutions.begin(), solutions.end(), full) != solutions.end()) found = std::move(dte);
                        }
                        unk->Release();
                    }
                }
                CoTaskMemFree(name);
            }
            mon->Release();
        }
    }
    if (ctx) ctx->Release();
    if (en) en->Release();
    rot->Release();
    return found;
}

bool OpenFileInDte(IDispatch* dte, const std::wstring& file, int line) {
    Disp ops = GetObjectProp(dte, L"ItemOperations");
    if (!ops) return false;
    VARIANT arg;
    VariantInit(&arg);
    arg.vt = VT_BSTR;
    arg.bstrVal = SysAllocString(file.c_str());
    VARIANT res;
    VariantInit(&res);
    // The IDE rejects calls while it is still loading the solution: retry for a while.
    HRESULT hr = E_FAIL;
    for (int i = 0; i < 40; ++i) {
        hr = CallDispatch(ops.p, L"OpenFile", DISPATCH_METHOD, &res, &arg, 1);
        if (SUCCEEDED(hr)) break;
        Sleep(250);
    }
    VariantClear(&res);
    VariantClear(&arg);
    if (FAILED(hr)) return false;

    if (line > 0) {
        Disp doc = GetObjectProp(dte, L"ActiveDocument");
        Disp sel = doc ? GetObjectProp(doc.p, L"Selection") : Disp();
        if (sel) {
            VARIANT a[2];
            VariantInit(&a[0]);
            VariantInit(&a[1]);
            a[0].vt = VT_I4;
            a[0].lVal = line;
            a[1].vt = VT_BOOL;
            a[1].boolVal = VARIANT_TRUE;
            VARIANT r;
            VariantInit(&r);
            CallDispatch(sel.p, L"GotoLine", DISPATCH_METHOD, &r, a, 2);
            VariantClear(&r);
        }
    }
    Disp win = GetObjectProp(dte, L"MainWindow");
    if (win) {
        VARIANT r;
        VariantInit(&r);
        CallDispatch(win.p, L"Activate", DISPATCH_METHOD, &r);
        VariantClear(&r);
        VARIANT h;
        VariantInit(&h);
        if (SUCCEEDED(CallDispatch(win.p, L"HWnd", DISPATCH_PROPERTYGET, &h)) && (h.vt == VT_I4 || h.vt == VT_I8)) {
            HWND hw = (HWND)(intptr_t)(h.vt == VT_I4 ? h.lVal : h.llVal);
            if (IsIconic(hw)) ShowWindow(hw, SW_RESTORE);
            SetForegroundWindow(hw);
        }
        VariantClear(&h);
    }
    return true;
}

// Finds (or starts) Visual Studio with the solution and opens the file in it. Runs on a worker thread.
void VisualStudioWorker(fs::path devenv, fs::path solution, fs::path otherSolution, fs::path file, int line) {
    if (FAILED(CoInitializeEx(nullptr, COINIT_APARTMENTTHREADED))) return;
    std::vector<std::wstring> sols{Lower(solution.wstring()), Lower(otherSolution.wstring())};
    Disp dte = FindDte(sols);
    bool started = false;
    if (!dte) {
        started = Launch(devenv.wstring(), L"\"" + solution.wstring() + L"\"");
        if (!started) ShellExecuteW(nullptr, L"open", solution.c_str(), nullptr, nullptr, SW_SHOWNORMAL);
        // Wait for the new instance to register itself and load the solution (large projects take a while).
        for (int i = 0; i < 240 && !dte; ++i) {
            Sleep(500);
            dte = FindDte(sols);
        }
    }
    if (dte && !file.empty()) {
        if (!OpenFileInDte(dte.p, file.wstring(), line)) OpenWithShell(file);
    } else if (!dte && !file.empty()) {
        OpenWithShell(file);
    }
    dte.reset();
    CoUninitialize();
}

}  // namespace

fs::path ResolveSolution(const fs::path& projectRoot, const fs::path& managedDir, SolutionFormat format) {
    ScriptSolutionFiles f = WriteScriptSolution(projectRoot, managedDir);
    if (format == SolutionFormat::Sln) return f.sln;
    if (format == SolutionFormat::Slnx) return f.slnx;
    const VisualStudio& vs = FindVisualStudio();
    return vs.found && vs.SupportsSlnx() ? f.slnx : f.sln;
}

void OpenInIde(const fs::path& projectRoot, const fs::path& managedDir, SolutionFormat format, const fs::path& file, int line) {
    ScriptSolutionFiles files = WriteScriptSolution(projectRoot, managedDir);
    const VisualStudio& vs = FindVisualStudio();
    fs::path solution;
    if (format == SolutionFormat::Sln) solution = files.sln;
    else if (format == SolutionFormat::Slnx) solution = files.slnx;
    else solution = vs.found && vs.SupportsSlnx() ? files.slnx : files.sln;
    fs::path other = solution == files.sln ? files.slnx : files.sln;

    if (vs.found) {
        AllowSetForegroundWindow(ASFW_ANY);
        std::thread(VisualStudioWorker, vs.devenv, solution, other, file, line).detach();
        return;
    }
    // Rider and VS Code take the solution/folder and the file on the command line.
    fs::path rider = FindRider();
    if (!rider.empty()) {
        std::wstring args = L"\"" + (format == SolutionFormat::Slnx ? files.slnx : files.sln).wstring() + L"\"";
        if (!file.empty()) {
            if (line > 0) args += L" --line " + std::to_wstring(line);
            args += L" \"" + file.wstring() + L"\"";
        }
        if (Launch(rider.wstring(), args)) return;
    }
    fs::path code = FindVsCode();
    if (!code.empty()) {
        std::wstring args = L"\"" + projectRoot.wstring() + L"\"";
        if (!file.empty()) args += L" -g \"" + file.wstring() + L"\"" + (line > 0 ? L":" + std::to_wstring(line) : L"");
        if (Launch(code.wstring(), args)) return;
    }
    // No known IDE: the system default handles the script, or the solution when there is no script.
    if (!file.empty()) OpenWithShell(file);
    else OpenWithShell(files.sln);
}

#else  // ----------------------------------------------------------------------------------------- Linux

namespace {

// An executable by name: PATH first, then the usual install locations.
fs::path FindExecutable(const std::vector<std::string>& names, const std::vector<fs::path>& extra) {
    std::error_code ec;
    std::string path = os::GetEnv("PATH");
    size_t pos = 0;
    while (pos <= path.size()) {
        size_t e = path.find(':', pos);
        if (e == std::string::npos) e = path.size();
        std::string dir = path.substr(pos, e - pos);
        if (!dir.empty())
            for (const std::string& n : names) {
                fs::path p = fs::path(dir) / n;
                if (fs::is_regular_file(p, ec)) return p;
            }
        pos = e + 1;
    }
    for (const fs::path& p : extra)
        if (fs::is_regular_file(p, ec)) return p;
    return {};
}

fs::path FindRider() {
    fs::path home = os::HomeDirectory();
    return FindExecutable({"rider", "rider.sh"},
                          {home / ".local/share/JetBrains/Toolbox/scripts/rider", "/snap/bin/rider", "/opt/rider/bin/rider.sh",
                           "/usr/local/bin/rider"});
}

fs::path FindVsCode() {
    return FindExecutable({"code", "codium", "code-insiders"}, {"/usr/bin/code", "/snap/bin/code", "/usr/local/bin/code"});
}

}  // namespace

fs::path ResolveSolution(const fs::path& projectRoot, const fs::path& managedDir, SolutionFormat format) {
    ScriptSolutionFiles f = WriteScriptSolution(projectRoot, managedDir);
    return format == SolutionFormat::Slnx ? f.slnx : f.sln;   // Auto: .sln, which every editor reads
}

void OpenInIde(const fs::path& projectRoot, const fs::path& managedDir, SolutionFormat format, const fs::path& file, int line) {
    ScriptSolutionFiles files = WriteScriptSolution(projectRoot, managedDir);
    fs::path solution = format == SolutionFormat::Slnx ? files.slnx : files.sln;
    // Rider takes the solution and the file (with a line) on the command line.
    if (fs::path rider = FindRider(); !rider.empty()) {
        std::vector<std::string> args{solution.string()};
        if (!file.empty()) {
            if (line > 0) { args.push_back("--line"); args.push_back(std::to_string(line)); }
            args.push_back(file.string());
        }
        if (os::SpawnDetached(rider.string(), args)) return;
    }
    if (fs::path code = FindVsCode(); !code.empty()) {
        std::vector<std::string> args{projectRoot.string()};
        if (!file.empty()) {
            args.push_back("-g");
            args.push_back(file.string() + (line > 0 ? ":" + std::to_string(line) : std::string()));
        }
        if (os::SpawnDetached(code.string(), args)) return;
    }
    // No known IDE: the system default handles the script, or the solution when there is no script.
    if (!file.empty()) OpenWithShell(file);
    else OpenWithShell(files.sln);
}

#endif

}  // namespace prism::editor
