// Prism Engine — hosts the .NET (CoreCLR) runtime inside the native process.
#pragma once

#include "prism/Core.h"
#include "prism/Interop.h"

namespace prism {

class ManagedRuntime {
public:
    // `managedDir` contains PrismEngine.dll and PrismEngine.runtimeconfig.json.
    bool Start(const fs::path& managedDir, const NativeApi& nativeApi);
    void Shutdown();
    bool IsRunning() const { return running_; }
    const ManagedApi& Api() const { return api_; }
    const fs::path& ManagedDir() const { return dir_; }

private:
    bool running_ = false;
    ManagedApi api_{};
    fs::path dir_;
};

}  // namespace prism
