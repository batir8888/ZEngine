// Win32 names the smoke tests use, for Linux: sleeping, the process id, the executable's path and BSD sockets.
#pragma once

#include "prism/Core.h"
#include "prism/WinCompat.h"

#ifdef _WIN32
#include <winsock2.h>
#include <windows.h>
#pragma comment(lib, "ws2_32.lib")
#define PRISM_EXE_SUFFIX L".exe"
inline int PrismSocketLen(int v) { return v; }
using PrismSockLen = int;
#else
#include <arpa/inet.h>
#include <netinet/in.h>
#include <sys/select.h>
#include <sys/socket.h>
#include <unistd.h>

#include <chrono>
#include <thread>

#include "prism/Os.h"

#define PRISM_EXE_SUFFIX L""
#define MAX_PATH 4096

inline void Sleep(unsigned ms) { std::this_thread::sleep_for(std::chrono::milliseconds(ms)); }
inline unsigned long GetCurrentProcessId() { return prism::os::ProcessId(); }
inline unsigned long GetModuleFileNameW(void*, wchar_t* buf, unsigned long size) {
    std::wstring w = prism::os::ExecutablePath().wstring();
    size_t n = std::min<size_t>(w.size(), size ? size - 1 : 0);
    for (size_t i = 0; i < n; ++i) buf[i] = w[i];
    if (size) buf[n] = 0;
    return (unsigned long)n;
}

// Sockets.
typedef int SOCKET;
#define INVALID_SOCKET (-1)
#define SD_SEND SHUT_WR
#define MAKEWORD(a, b) ((unsigned short)((a) | ((b) << 8)))
inline int closesocket(SOCKET s) { return close(s); }
struct WSADATA { int unused; };
inline int WSAStartup(unsigned short, WSADATA*) { return 0; }
inline int WSACleanup() { return 0; }
using PrismSockLen = socklen_t;
#endif
