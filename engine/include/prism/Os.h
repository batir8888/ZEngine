// Prism Engine — small operating-system helpers shared by the engine and the editor (Windows and Linux).
#pragma once

#include "prism/Core.h"

namespace prism::os {

// Full path of the running executable.
fs::path ExecutablePath();
// Value of an environment variable; empty when unset.
std::string GetEnv(const char* name);
// The user's home directory (USERPROFILE / HOME); empty when unknown.
fs::path HomeDirectory();
// Milliseconds since the machine started (monotonic).
uint64_t TickCountMs();
// Identifier of this process.
uint32_t ProcessId();

// Opens a file, folder or URL with the system's default handler (ShellExecute / xdg-open). False on failure.
bool OpenWithDefaultApp(const std::string& target);
// Shows a file in the system file manager (selected where the platform supports it).
bool RevealInFileManager(const fs::path& path);

// Starts a program without waiting for it (no console window, output discarded). False when it cannot be started.
bool SpawnDetached(const std::string& exe, const std::vector<std::string>& args);

// Makes narrow<->wide path conversions of the C++ library use UTF-8 (the C locale only knows ASCII). Called by the
// entry points; a no-op on Windows.
void InitLocale();

// Entry point helper for programs written against wide-character arguments (wmain on Windows): converts the
// UTF-8 command line of `main` and calls `fn`.
int RunWideMain(int argc, char** argv, int (*fn)(int, wchar_t**));

// A loaded shared library (LoadLibrary / dlopen).
void* LoadSharedLibrary(const fs::path& path);   // null on failure
void* Symbol(void* library, const char* name);

}  // namespace prism::os
