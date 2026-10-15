#include "EditorUtil.h"
#include "EditorPlatform.h"
#include "Gui.h"

#ifdef _WIN32
#include <ShlObj.h>
#else
#include <SDL3/SDL.h>
#include <fcntl.h>
#include <sys/stat.h>
#include <unistd.h>

#include <atomic>
#include <cerrno>
#include <fstream>

#include "prism/Os.h"
#endif

namespace prism::editor {

#ifdef _WIN32

std::optional<fs::path> PickFolder(void* owner, const wchar_t* title) {
    std::optional<fs::path> result;
    IFileOpenDialog* dlg = nullptr;
    if (FAILED(CoCreateInstance(CLSID_FileOpenDialog, nullptr, CLSCTX_ALL, IID_PPV_ARGS(&dlg)))) return result;
    DWORD opts = 0;
    dlg->GetOptions(&opts);
    dlg->SetOptions(opts | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM);
    dlg->SetTitle(title);
    if (SUCCEEDED(dlg->Show((HWND)owner))) {
        IShellItem* item = nullptr;
        if (SUCCEEDED(dlg->GetResult(&item))) {
            PWSTR path = nullptr;
            if (SUCCEEDED(item->GetDisplayName(SIGDN_FILESYSPATH, &path))) {
                result = fs::path(path);
                CoTaskMemFree(path);
            }
            item->Release();
        }
    }
    dlg->Release();
    return result;
}

namespace {
std::optional<fs::path> FileDialog(bool save, void* owner, const wchar_t* title, const wchar_t* defaultName, const wchar_t* ext) {
    std::optional<fs::path> result;
    IFileDialog* dlg = nullptr;
    if (FAILED(CoCreateInstance(save ? CLSID_FileSaveDialog : CLSID_FileOpenDialog, nullptr, CLSCTX_ALL, IID_PPV_ARGS(&dlg)))) return result;
    std::wstring pattern = std::wstring(L"*.") + ext;
    std::wstring label = std::wstring(ext) + L" files";
    COMDLG_FILTERSPEC spec[2] = {{label.c_str(), pattern.c_str()}, {L"All files", L"*.*"}};
    dlg->SetFileTypes(2, spec);
    dlg->SetDefaultExtension(ext);
    dlg->SetTitle(title);
    if (defaultName) dlg->SetFileName(defaultName);
    DWORD opts = 0;
    dlg->GetOptions(&opts);
    dlg->SetOptions(opts | FOS_FORCEFILESYSTEM | (save ? FOS_OVERWRITEPROMPT : FOS_FILEMUSTEXIST));
    if (SUCCEEDED(dlg->Show((HWND)owner))) {
        IShellItem* item = nullptr;
        if (SUCCEEDED(dlg->GetResult(&item))) {
            PWSTR path = nullptr;
            if (SUCCEEDED(item->GetDisplayName(SIGDN_FILESYSPATH, &path))) {
                result = fs::path(path);
                CoTaskMemFree(path);
            }
            item->Release();
        }
    }
    dlg->Release();
    return result;
}
}  // namespace

std::optional<fs::path> PickOpenFile(void* owner, const wchar_t* title, const wchar_t* ext) { return FileDialog(false, owner, title, nullptr, ext); }
std::optional<fs::path> PickSaveFile(void* owner, const wchar_t* title, const wchar_t* defaultName, const wchar_t* ext) {
    return FileDialog(true, owner, title, defaultName, ext);
}

bool MoveToRecycleBin(const fs::path& path) {
    std::wstring from = path.wstring();
    from.push_back(L'\0');   // double-NUL terminated list
    SHFILEOPSTRUCTW op{};
    op.wFunc = FO_DELETE;
    op.pFrom = from.c_str();
    op.fFlags = FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI;
    return SHFileOperationW(&op) == 0 && !op.fAnyOperationsAborted;
}

void OpenWithShell(const fs::path& path) {
    ShellExecuteW(nullptr, L"open", path.c_str(), nullptr, nullptr, SW_SHOWNORMAL);
}

void RevealInExplorer(const fs::path& path) {
    std::wstring args = L"/select,\"" + path.wstring() + L"\"";
    ShellExecuteW(nullptr, L"open", L"explorer.exe", args.c_str(), nullptr, SW_SHOWNORMAL);
}

fs::path UserDataDir() {
    PWSTR p = nullptr;
    fs::path dir;
    if (SUCCEEDED(SHGetKnownFolderPath(FOLDERID_RoamingAppData, 0, nullptr, &p))) {
        dir = fs::path(p) / L"PrismEngine";
        CoTaskMemFree(p);
    } else {
        dir = fs::temp_directory_path() / L"PrismEngine";
    }
    std::error_code ec;
    fs::create_directories(dir, ec);
    return dir;
}

fs::path DefaultProjectsDir() {
    PWSTR p = nullptr;
    fs::path dir;
    if (SUCCEEDED(SHGetKnownFolderPath(FOLDERID_Documents, 0, nullptr, &p))) {
        dir = fs::path(p) / L"Prism Projects";
        CoTaskMemFree(p);
    } else {
        dir = fs::current_path() / L"Prism Projects";
    }
    return dir;
}

bool LaunchSelf(const std::wstring& args) {
    wchar_t exe[MAX_PATH];
    GetModuleFileNameW(nullptr, exe, MAX_PATH);
    std::wstring cmd = L"\"" + std::wstring(exe) + L"\" " + args;
    STARTUPINFOW si{};
    si.cb = sizeof(si);
    PROCESS_INFORMATION pi{};
    if (!CreateProcessW(nullptr, cmd.data(), nullptr, nullptr, FALSE, 0, nullptr, nullptr, &si, &pi)) return false;
    CloseHandle(pi.hThread);
    CloseHandle(pi.hProcess);
    return true;
}

#else  // ------------------------------------------------------------------------------------- Linux

namespace {

struct DialogResult {
    std::atomic<bool> done{false};
    std::vector<std::string> paths;
};

void SDLCALL OnDialog(void* userdata, const char* const* list, int) {
    auto* r = static_cast<DialogResult*>(userdata);
    if (list)
        for (; *list; ++list) r->paths.push_back(*list);
    r->done = true;
}

// SDL's dialogs (xdg-desktop-portal, falling back to zenity / kdialog) report through a callback; the editor's
// modal flows want the answer in place, so the events are pumped until it arrives.
std::optional<fs::path> RunDialog(SDL_FileDialogType type, void* owner, const wchar_t* title, const char* defaultLocation,
                                  const std::string& extensions) {
    DialogResult result;
    std::string titleUtf8 = Narrow(title ? title : L"");
    std::string label = extensions.empty() ? std::string("All files") : extensions + " files";
    SDL_DialogFileFilter filters[2] = {{label.c_str(), extensions.empty() ? "*" : extensions.c_str()}, {"All files", "*"}};
    SDL_PropertiesID props = SDL_CreateProperties();
    SDL_SetStringProperty(props, SDL_PROP_FILE_DIALOG_TITLE_STRING, titleUtf8.c_str());
    if (owner) SDL_SetPointerProperty(props, SDL_PROP_FILE_DIALOG_WINDOW_POINTER, owner);
    if (type != SDL_FILEDIALOG_OPENFOLDER) {
        SDL_SetPointerProperty(props, SDL_PROP_FILE_DIALOG_FILTERS_POINTER, filters);
        SDL_SetNumberProperty(props, SDL_PROP_FILE_DIALOG_NFILTERS_NUMBER, extensions.empty() ? 1 : 2);
    }
    if (defaultLocation && *defaultLocation) SDL_SetStringProperty(props, SDL_PROP_FILE_DIALOG_LOCATION_STRING, defaultLocation);
    SDL_ShowFileDialogWithProperties(type, OnDialog, &result, props);
    while (!result.done) {
        SDL_PumpEvents();
        SDL_Delay(10);
    }
    SDL_DestroyProperties(props);
    if (result.paths.empty()) return std::nullopt;
    return fs::path(result.paths.front());
}

// "zip;*.tgz;*.tar.gz" (Windows filter syntax) -> "zip;tgz;tar.gz" (SDL: extensions without wildcard).
std::string SdlExtensions(const wchar_t* ext) {
    std::string in = Narrow(ext ? ext : L""), out;
    size_t pos = 0;
    while (pos <= in.size()) {
        size_t e = in.find(';', pos);
        if (e == std::string::npos) e = in.size();
        std::string part = in.substr(pos, e - pos);
        if (part.rfind("*.", 0) == 0) part = part.substr(2);
        if (!part.empty()) out += (out.empty() ? "" : ";") + part;
        pos = e + 1;
    }
    return out;
}

fs::path XdgDataHome() {
    std::string xdg = os::GetEnv("XDG_DATA_HOME");
    if (!xdg.empty()) return fs::path(xdg);
    return os::HomeDirectory() / ".local" / "share";
}

std::string PercentEncode(const std::string& s) {
    std::string out;
    char buf[4];
    for (unsigned char c : s) {
        if (std::isalnum(c) || c == '/' || c == '-' || c == '_' || c == '.' || c == '~') out.push_back((char)c);
        else { std::snprintf(buf, sizeof(buf), "%%%02X", c); out += buf; }
    }
    return out;
}

}  // namespace

std::optional<fs::path> PickFolder(void* owner, const wchar_t* title) {
    return RunDialog(SDL_FILEDIALOG_OPENFOLDER, owner, title, nullptr, {});
}

std::optional<fs::path> PickOpenFile(void* owner, const wchar_t* title, const wchar_t* ext) {
    return RunDialog(SDL_FILEDIALOG_OPENFILE, owner, title, nullptr, SdlExtensions(ext));
}

std::optional<fs::path> PickSaveFile(void* owner, const wchar_t* title, const wchar_t* defaultName, const wchar_t* ext) {
    std::string name = defaultName ? Narrow(defaultName) : std::string();
    auto r = RunDialog(SDL_FILEDIALOG_SAVEFILE, owner, title, name.c_str(), SdlExtensions(ext));
    if (r && r->extension().empty() && ext && *ext) {
        std::string first = SdlExtensions(ext);
        first = first.substr(0, first.find(';'));
        if (!first.empty()) r->replace_extension("." + first);
    }
    return r;
}

// freedesktop.org Trash specification: ~/.local/share/Trash/files + info/<name>.trashinfo
bool MoveToRecycleBin(const fs::path& path) {
    std::error_code ec;
    fs::path abs = fs::absolute(path, ec);
    if (ec || !fs::exists(abs, ec)) return false;
    fs::path trash = XdgDataHome() / "Trash";
    fs::create_directories(trash / "files", ec);
    fs::create_directories(trash / "info", ec);
    std::string name = abs.filename().string();
    fs::path stem = fs::path(name).stem(), ext = fs::path(name).extension();
    fs::path target = trash / "files" / name;
    fs::path info = trash / "info" / (name + ".trashinfo");
    for (int n = 2; fs::exists(target, ec) || fs::exists(info, ec); ++n) {
        std::string candidate = stem.string() + "." + std::to_string(n) + ext.string();
        target = trash / "files" / candidate;
        info = trash / "info" / (candidate + ".trashinfo");
    }
    std::time_t t = std::time(nullptr);
    char when[32];
    std::tm tm = LocalTime(t);
    std::strftime(when, sizeof(when), "%Y-%m-%dT%H:%M:%S", &tm);
    {
        std::ofstream f(info);
        if (!f) return false;
        f << "[Trash Info]\nPath=" << PercentEncode(abs.string()) << "\nDeletionDate=" << when << "\n";
    }
    fs::rename(abs, target, ec);
    if (ec) {
        // Another file system: copy, then delete.
        ec.clear();
        fs::copy(abs, target, fs::copy_options::recursive | fs::copy_options::copy_symlinks, ec);
        if (!ec) fs::remove_all(abs, ec);
    }
    if (ec) {
        std::error_code ignore;
        fs::remove(info, ignore);
        return false;
    }
    return true;
}

void OpenWithShell(const fs::path& path) { os::OpenWithDefaultApp(path.string()); }

void RevealInExplorer(const fs::path& path) { os::RevealInFileManager(path); }

fs::path UserDataDir() {
    std::string xdg = os::GetEnv("XDG_CONFIG_HOME");
    fs::path base = !xdg.empty() ? fs::path(xdg) : os::HomeDirectory() / ".config";
    fs::path dir = (base.empty() ? fs::temp_directory_path() : base) / "PrismEngine";
    std::error_code ec;
    fs::create_directories(dir, ec);
    return dir;
}

fs::path DefaultProjectsDir() {
    fs::path home = os::HomeDirectory();
    fs::path documents = home / "Documents";
    // ~/.config/user-dirs.dirs: XDG_DOCUMENTS_DIR="$HOME/Documents" (localised names live here).
    std::string text;
    std::string xdg = os::GetEnv("XDG_CONFIG_HOME");
    fs::path cfg = (!xdg.empty() ? fs::path(xdg) : home / ".config") / "user-dirs.dirs";
    if (ReadTextFile(cfg, text)) {
        size_t p = text.find("XDG_DOCUMENTS_DIR=");
        if (p != std::string::npos) {
            size_t q1 = text.find('"', p), q2 = q1 == std::string::npos ? q1 : text.find('"', q1 + 1);
            if (q2 != std::string::npos) {
                std::string v = text.substr(q1 + 1, q2 - q1 - 1);
                if (v.rfind("$HOME", 0) == 0) v = home.string() + v.substr(5);
                if (!v.empty()) documents = v;
            }
        }
    }
    std::error_code ec;
    if (!fs::is_directory(documents, ec)) documents = home;
    return documents / "Prism Projects";
}

bool LaunchSelf(const std::wstring& args) {
    // Split the command line: spaces separate, double quotes group.
    std::vector<std::string> list;
    std::string cur;
    bool quoted = false, any = false;
    for (char c : Narrow(args)) {
        if (c == '"') { quoted = !quoted; any = true; }
        else if (c == ' ' && !quoted) { if (any || !cur.empty()) list.push_back(cur); cur.clear(); any = false; }
        else cur.push_back(c);
    }
    if (any || !cur.empty()) list.push_back(cur);
    return os::SpawnDetached(os::ExecutablePath().string(), list);
}

#endif  // _WIN32

}  // namespace prism::editor

#ifndef _WIN32
// ---- the Win32 call shapes of EditorPlatform.h ---------------------------------------------------------------------
int MessageBoxW(void* owner, const wchar_t* text, const wchar_t* caption, unsigned type) {
    using prism::Narrow;
    std::string msg = Narrow(text ? text : L""), title = Narrow(caption ? caption : L"");
    const unsigned kind = type & 0xF;
    std::vector<SDL_MessageBoxButtonData> buttons;
    auto add = [&](int id, const char* label, unsigned flags) { buttons.push_back({flags, id, label}); };
    const bool secondDefault = (type & MB_DEFBUTTON2) != 0;
    switch (kind) {
        case MB_OKCANCEL:
            add(IDCANCEL, "Cancel", SDL_MESSAGEBOX_BUTTON_ESCAPEKEY_DEFAULT);
            add(IDOK, "OK", SDL_MESSAGEBOX_BUTTON_RETURNKEY_DEFAULT);
            break;
        case MB_YESNOCANCEL:
            add(IDCANCEL, "Cancel", SDL_MESSAGEBOX_BUTTON_ESCAPEKEY_DEFAULT);
            add(IDNO, "No", 0);
            add(IDYES, "Yes", SDL_MESSAGEBOX_BUTTON_RETURNKEY_DEFAULT);
            break;
        case MB_YESNO:
            add(IDNO, "No", SDL_MESSAGEBOX_BUTTON_ESCAPEKEY_DEFAULT | (secondDefault ? SDL_MESSAGEBOX_BUTTON_RETURNKEY_DEFAULT : 0));
            add(IDYES, "Yes", secondDefault ? 0 : SDL_MESSAGEBOX_BUTTON_RETURNKEY_DEFAULT);
            break;
        default:
            add(IDOK, "OK", SDL_MESSAGEBOX_BUTTON_RETURNKEY_DEFAULT | SDL_MESSAGEBOX_BUTTON_ESCAPEKEY_DEFAULT);
            break;
    }
    SDL_MessageBoxData data{};
    data.flags = (type & MB_ICONWARNING) == MB_ICONWARNING ? SDL_MESSAGEBOX_WARNING : SDL_MESSAGEBOX_INFORMATION;
    data.window = reinterpret_cast<SDL_Window*>(owner);
    data.title = title.c_str();
    data.message = msg.c_str();
    data.numbuttons = (int)buttons.size();
    data.buttons = buttons.data();
    int chosen = IDCANCEL;
    if (!SDL_ShowMessageBox(&data, &chosen)) {
        // No dialog available (headless session): report as the default answer.
        return kind == MB_YESNO || kind == MB_YESNOCANCEL ? IDNO : kind == MB_OKCANCEL ? IDCANCEL : IDOK;
    }
    return chosen;
}

int ShellExecuteW(void*, const wchar_t*, const wchar_t* file, const wchar_t*, const wchar_t*, int) {
    return file && prism::os::OpenWithDefaultApp(prism::Narrow(file)) ? 33 : 0;
}

unsigned long GetModuleFileNameW(void*, wchar_t* buffer, unsigned long size) {
    std::wstring w = prism::os::ExecutablePath().wstring();
    size_t n = std::min<size_t>(w.size(), size ? size - 1 : 0);
    for (size_t i = 0; i < n; ++i) buffer[i] = w[i];
    if (size) buffer[n] = 0;
    return (unsigned long)n;
}

HWND GetForegroundWindow() { return reinterpret_cast<HWND>(SDL_GetKeyboardFocus()); }

int GetProcessMemoryInfo(int, PROCESS_MEMORY_COUNTERS* counters, unsigned long) {
    FILE* f = std::fopen("/proc/self/statm", "r");
    if (!f) return 0;
    long long size = 0, resident = 0, shared = 0;
    int n = std::fscanf(f, "%lld %lld %lld", &size, &resident, &shared);
    std::fclose(f);
    if (n < 2) return 0;
    const long long page = sysconf(_SC_PAGESIZE);
    counters->WorkingSetSize = (size_t)(resident * page);
    counters->PrivateUsage = (size_t)(std::max(0LL, resident - (n >= 3 ? shared : 0)) * page);
    return 1;
}
#endif
