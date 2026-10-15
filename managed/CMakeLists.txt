# Managed engine layer (C# 14 / .NET 10, runs on CoreCLR).
find_program(DOTNET_EXE dotnet HINTS "${PRISM_DOTNET_ROOT}" "$ENV{ProgramFiles}/dotnet" REQUIRED)

# ReadyToRun: PrismEngine.dll and Roslyn are precompiled to native code (published for win-x64), so the editor starts
# and compiles scripts without JIT-compiling them first (~0.5 s faster start, first compile ~2x faster). Off: a plain
# IL build (faster to build, slower to start).
option(PRISM_MANAGED_R2R "Precompile the managed layer with ReadyToRun" ON)

set(PRISM_MANAGED_OUT ${CMAKE_BINARY_DIR}/bin/managed)
file(GLOB_RECURSE PRISM_MANAGED_SOURCES CONFIGURE_DEPENDS PrismEngine/*.cs PrismEngine/*.csproj)
list(FILTER PRISM_MANAGED_SOURCES EXCLUDE REGEX "/(obj|bin)/")

if(PRISM_MANAGED_R2R)
  set(PRISM_MANAGED_COMMAND publish ${CMAKE_CURRENT_SOURCE_DIR}/PrismEngine/PrismEngine.csproj
      -c Release -r ${PRISM_DOTNET_RID} --self-contained false -p:PublishReadyToRun=true -o ${PRISM_MANAGED_OUT} --nologo -v:minimal)
else()
  set(PRISM_MANAGED_COMMAND build ${CMAKE_CURRENT_SOURCE_DIR}/PrismEngine/PrismEngine.csproj
      -c Release -o ${PRISM_MANAGED_OUT} --nologo -v:minimal)
endif()

add_custom_command(
  OUTPUT ${PRISM_MANAGED_OUT}/PrismEngine.dll
  COMMAND ${CMAKE_COMMAND} -E env DOTNET_CLI_TELEMETRY_OPTOUT=1 DOTNET_NOLOGO=1 ${DOTNET_EXE} ${PRISM_MANAGED_COMMAND}
  DEPENDS ${PRISM_MANAGED_SOURCES}
  COMMENT "Building managed engine (C# 14 / .NET 10)"
  VERBATIM)

add_custom_target(prism_managed ALL DEPENDS ${PRISM_MANAGED_OUT}/PrismEngine.dll)
