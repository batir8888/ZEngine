// Prism Editor — the few Win32 calls the editor code makes, for Linux.
//
// On Windows this is <windows.h> and friends. On Linux the same call shapes exist as thin functions over SDL and
// POSIX, so the editor sources read the same on both platforms (the implementations are in EditorUtil.cpp).
#pragma once

#include <ctime>
#include <string>

#include "prism/Core.h"
#include "prism/WinCompat.h"

#ifdef _WIN32
#include <shellapi.h>
#include <psapi.h>
#else

#include <chrono>
#include <thread>

#include "prism/Platform.h"

#define MAX_PATH 4096
typedef unsigned int UINT;

// ---- message boxes (SDL) -------------------------------------------------------------------------------------
#define MB_OK 0x0u
#define MB_OKCANCEL 0x1u
#define MB_YESNOCANCEL 0x3u
#define MB_YESNO 0x4u
#define MB_ICONWARNING 0x30u
#define MB_ICONQUESTION 0x20u
#define MB_ICONINFORMATION 0x40u
#define MB_DEFBUTTON2 0x100u
#define IDOK 1
#define IDCANCEL 2
#define IDNO 7
#define IDYES 6
int MessageBoxW(void* owner, const wchar_t* text, const wchar_t* caption, unsigned type);

// ---- shell -----------------------------------------------------------------------------------------------------
#define SW_SHOWNORMAL 1
// `verb` is ignored (always "open"); `file` is a path or URL; parameters are not supported.
int ShellExecuteW(void* owner, const wchar_t* verb, const wchar_t* file, const wchar_t* params, const wchar_t* dir, int show);

// ---- process, time ---------------------------------------------------------------------------------------------
inline void Sleep(unsigned ms) { std::this_thread::sleep_for(std::chrono::milliseconds(ms)); }
unsigned long GetModuleFileNameW(void* module, wchar_t* buffer, unsigned long size);
inline int localtime_s(std::tm* out, const std::time_t* t) { return localtime_r(t, out) ? 0 : 1; }

// ---- window focus ------------------------------------------------------------------------------------------------
HWND GetForegroundWindow();                      // the application's window that has the keyboard focus
inline HWND GetAncestor(HWND w, int) { return w; }
#define GA_ROOTOWNER 3

// ---- process memory ------------------------------------------------------------------------------------------------
struct PROCESS_MEMORY_COUNTERS_EX {
    size_t WorkingSetSize = 0;
    size_t PrivateUsage = 0;
};
typedef PROCESS_MEMORY_COUNTERS_EX PROCESS_MEMORY_COUNTERS;
inline int GetCurrentProcess() { return 0; }
int GetProcessMemoryInfo(int process, PROCESS_MEMORY_COUNTERS* counters, unsigned long size);

// ---- COM (nothing to initialise) ---------------------------------------------------------------------------------------
#define COINIT_APARTMENTTHREADED 0
inline int CoInitializeEx(void*, int) { return 0; }
inline void CoUninitialize() {}

#endif
