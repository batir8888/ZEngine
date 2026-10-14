#include "prism/Crash.h"

#include <windows.h>
// dbghelp.h needs windows.h first.
#include <dbghelp.h>
#include <psapi.h>

#include <cstdio>
#include <ctime>

namespace prism {

namespace {

fs::path g_dir;
std::string g_app;
void (*g_lastChance)() = nullptr;
volatile LONG g_inHandler = 0;

std::string Timestamp() {
    std::time_t t = std::time(nullptr);
    std::tm tm{};
    localtime_s(&tm, &t);
    char buf[32];
    std::strftime(buf, sizeof(buf), "%Y-%m-%d_%H-%M-%S", &tm);
    return buf;
}

std::string ModuleOf(void* address, uintptr_t& offset) {
    HMODULE mod = nullptr;
    offset = 0;
    if (!GetModuleHandleExW(GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT, (LPCWSTR)address, &mod))
        return "?";
    wchar_t name[MAX_PATH];
    GetModuleFileNameW(mod, name, MAX_PATH);
    offset = (uintptr_t)address - (uintptr_t)mod;
    return Narrow(fs::path(name).filename().wstring());
}

const char* CodeName(DWORD code) {
    switch (code) {
        case EXCEPTION_ACCESS_VIOLATION: return "EXCEPTION_ACCESS_VIOLATION";
        case EXCEPTION_STACK_OVERFLOW: return "EXCEPTION_STACK_OVERFLOW";
        case EXCEPTION_ILLEGAL_INSTRUCTION: return "EXCEPTION_ILLEGAL_INSTRUCTION";
        case EXCEPTION_INT_DIVIDE_BY_ZERO: return "EXCEPTION_INT_DIVIDE_BY_ZERO";
        case EXCEPTION_ARRAY_BOUNDS_EXCEEDED: return "EXCEPTION_ARRAY_BOUNDS_EXCEEDED";
        case 0xC0000409: return "STATUS_STACK_BUFFER_OVERRUN";
        case 0xE06D7363: return "C++ exception";
        default: return "exception";
    }
}

// The crashing thread's stack, with function names and source lines when the .pdb files are next to the binaries.
std::string StackTrace(EXCEPTION_POINTERS* info) {
    if (!info || !info->ContextRecord) return std::string();
    HANDLE proc = GetCurrentProcess(), thread = GetCurrentThread();
    SymSetOptions(SYMOPT_LOAD_LINES | SYMOPT_UNDNAME | SYMOPT_DEFERRED_LOADS);
    SymInitialize(proc, nullptr, TRUE);
    CONTEXT ctx = *info->ContextRecord;
    STACKFRAME64 frame{};
    frame.AddrPC.Offset = ctx.Rip;
    frame.AddrPC.Mode = AddrModeFlat;
    frame.AddrFrame.Offset = ctx.Rbp;
    frame.AddrFrame.Mode = AddrModeFlat;
    frame.AddrStack.Offset = ctx.Rsp;
    frame.AddrStack.Mode = AddrModeFlat;
    std::string out;
    alignas(SYMBOL_INFO) char symBuf[sizeof(SYMBOL_INFO) + 512];
    for (int i = 0; i < 48; ++i) {
        if (!StackWalk64(IMAGE_FILE_MACHINE_AMD64, proc, thread, &frame, &ctx, nullptr, SymFunctionTableAccess64, SymGetModuleBase64, nullptr)) break;
        DWORD64 pc = frame.AddrPC.Offset;
        if (!pc) break;
        uintptr_t off = 0;
        std::string mod = ModuleOf((void*)pc, off);
        auto* sym = reinterpret_cast<SYMBOL_INFO*>(symBuf);
        sym->SizeOfStruct = sizeof(SYMBOL_INFO);
        sym->MaxNameLen = 511;
        DWORD64 disp = 0;
        char line[1024];
        if (SymFromAddr(proc, pc, &disp, sym)) {
            IMAGEHLP_LINE64 li{};
            li.SizeOfStruct = sizeof(li);
            DWORD ld = 0;
            if (SymGetLineFromAddr64(proc, pc, &ld, &li))
                std::snprintf(line, sizeof(line), "  %s!%s (%s:%lu)\n", mod.c_str(), sym->Name, li.FileName, li.LineNumber);
            else
                std::snprintf(line, sizeof(line), "  %s!%s+0x%llX\n", mod.c_str(), sym->Name, (unsigned long long)disp);
        } else {
            std::snprintf(line, sizeof(line), "  %s+0x%llX\n", mod.c_str(), (unsigned long long)off);
        }
        out += line;
    }
    SymCleanup(proc);
    return out;
}

CrashReport Write(const std::string& reason, EXCEPTION_POINTERS* info) {
    CrashReport r;
    std::error_code ec;
    r.folder = g_dir / Timestamp();
    for (int i = 2; fs::exists(r.folder, ec); ++i) r.folder = g_dir / (Timestamp() + "_" + std::to_string(i));
    fs::create_directories(r.folder, ec);

    // Minidump (threads, stacks and data segments: enough to see where it crashed in a debugger).
    HANDLE f = CreateFileW((r.folder / "crash.dmp").c_str(), GENERIC_WRITE, 0, nullptr, CREATE_ALWAYS, FILE_ATTRIBUTE_NORMAL, nullptr);
    if (f != INVALID_HANDLE_VALUE) {
        MINIDUMP_EXCEPTION_INFORMATION mei{GetCurrentThreadId(), info, FALSE};
        MiniDumpWriteDump(GetCurrentProcess(), GetCurrentProcessId(), f,
                          (MINIDUMP_TYPE)(MiniDumpWithDataSegs | MiniDumpWithThreadInfo | MiniDumpWithIndirectlyReferencedMemory),
                          info ? &mei : nullptr, nullptr, nullptr);
        CloseHandle(f);
    }

    std::string text = g_app + " crash report\n";
    text += "Time: " + Timestamp() + "\n";
    text += "Reason: " + reason + "\n";
    if (info && info->ExceptionRecord) {
        uintptr_t off = 0;
        std::string mod = ModuleOf(info->ExceptionRecord->ExceptionAddress, off);
        char buf[256];
        std::snprintf(buf, sizeof(buf), "Exception: 0x%08lX %s at %s+0x%llX\n", info->ExceptionRecord->ExceptionCode,
                      CodeName(info->ExceptionRecord->ExceptionCode), mod.c_str(), (unsigned long long)off);
        text += buf;
    }
    std::string stack = StackTrace(info);
    if (!stack.empty()) text += "Stack:\n" + stack;
    PROCESS_MEMORY_COUNTERS pmc{};
    if (GetProcessMemoryInfo(GetCurrentProcess(), &pmc, sizeof(pmc)))
        text += "Working set: " + std::to_string(pmc.WorkingSetSize / (1024 * 1024)) + " MB\n";
    r.summary = text;
    text += "\nLast log messages:\n";
    Log::Flush();
    std::vector<LogEntry> log = Log::Snapshot();
    for (size_t i = log.size() > 40 ? log.size() - 40 : 0; i < log.size(); ++i) text += log[i].message + "\n";
    WriteTextFile(r.folder / "crash.txt", text);
    WriteTextFile(r.folder / "pending", "");   // shown to the user on the next start
    return r;
}

// Separate function: SEH (__try) cannot share a frame with objects that need destruction.
void CallLastChance() {
    __try { g_lastChance(); } __except (EXCEPTION_EXECUTE_HANDLER) {}
}

LONG WINAPI Handler(EXCEPTION_POINTERS* info) {
    if (InterlockedExchange(&g_inHandler, 1) != 0) return EXCEPTION_CONTINUE_SEARCH;   // crashed while reporting
    Write("unhandled exception", info);
    if (g_lastChance) CallLastChance();
    return EXCEPTION_EXECUTE_HANDLER;   // terminate without the system error dialog
}

void PureCall() { RaiseException(0xE0000001, EXCEPTION_NONCONTINUABLE, 0, nullptr); }

}  // namespace

void InstallCrashHandler(const fs::path& dir, const std::string& app, void (*lastChance)()) {
    g_dir = dir;
    g_app = app;
    g_lastChance = lastChance;
    SetUnhandledExceptionFilter(Handler);
    _set_purecall_handler(PureCall);
}

std::vector<CrashReport> PendingCrashReports(const fs::path& dir) {
    std::vector<CrashReport> out;
    std::error_code ec;
    for (auto& e : fs::directory_iterator(dir, ec)) {
        if (!e.is_directory(ec) || !fs::exists(e.path() / "pending", ec)) continue;
        CrashReport r;
        r.folder = e.path();
        std::string text;
        ReadTextFile(e.path() / "crash.txt", text);
        r.summary = text.substr(0, text.find("\nLast log messages:"));
        out.push_back(std::move(r));
    }
    std::sort(out.begin(), out.end(), [](auto& a, auto& b) { return a.folder < b.folder; });
    return out;
}

void AcknowledgeCrashReports(const fs::path& dir) {
    std::error_code ec;
    for (auto& r : PendingCrashReports(dir)) fs::remove(r.folder / "pending", ec);
}

CrashReport WriteCrashReport(const fs::path& dir, const std::string& app, const std::string& reason) {
    fs::path keepDir = g_dir;
    std::string keepApp = g_app;
    g_dir = dir;
    g_app = app;
    CrashReport r = Write(reason, nullptr);
    g_dir = keepDir;
    g_app = keepApp;
    return r;
}

}  // namespace prism
