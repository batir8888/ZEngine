#include "EditorUtil.h"

#include <imgui.h>

#include <windows.h>

#include <ShlObj.h>
#include <shellapi.h>

namespace prism::editor {

namespace {
int StringResizeCallback(ImGuiInputTextCallbackData* data) {
    if (data->EventFlag == ImGuiInputTextFlags_CallbackResize) {
        auto* str = static_cast<std::string*>(data->UserData);
        str->resize((size_t)data->BufTextLen);
        data->Buf = str->data();
    }
    return 0;
}

}  // namespace

// Text field bound to a std::string of any length (single- or multi-line).
void BeginField(const char* label, float labelWidth) {
    ImGui::AlignTextToFramePadding();
    ImGui::TextUnformatted(label);
    ImGui::SameLine(labelWidth);
    ImGui::SetNextItemWidth(-FLT_MIN);
}

bool InputString(const char* id, std::string& s, int lines) {
    ImGuiInputTextFlags flags = ImGuiInputTextFlags_CallbackResize;
    if (lines > 0) {
        float h = ImGui::GetTextLineHeight() * (float)lines + ImGui::GetStyle().FramePadding.y * 2.0f;
        return ImGui::InputTextMultiline(id, s.data(), s.capacity() + 1, ImVec2(-FLT_MIN, h), flags, StringResizeCallback, &s);
    }
    return ImGui::InputText(id, s.data(), s.capacity() + 1, flags, StringResizeCallback, &s);
}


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

}  // namespace prism::editor
