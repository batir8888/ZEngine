# Managed engine layer (C# 14 / .NET 10, runs on CoreCLR).
find_program(DOTNET_EXE dotnet HINTS "$ENV{ProgramFiles}/dotnet" REQUIRED)

set(PRISM_MANAGED_OUT ${CMAKE_BINARY_DIR}/bin/managed)
file(GLOB_RECURSE PRISM_MANAGED_SOURCES CONFIGURE_DEPENDS PrismEngine/*.cs PrismEngine/*.csproj)
list(FILTER PRISM_MANAGED_SOURCES EXCLUDE REGEX "/(obj|bin)/")

add_custom_command(
  OUTPUT ${PRISM_MANAGED_OUT}/PrismEngine.dll
  COMMAND ${CMAKE_COMMAND} -E env DOTNET_CLI_TELEMETRY_OPTOUT=1 DOTNET_NOLOGO=1
          ${DOTNET_EXE} build ${CMAKE_CURRENT_SOURCE_DIR}/PrismEngine/PrismEngine.csproj
          -c Release -o ${PRISM_MANAGED_OUT} --nologo -v:minimal
  DEPENDS ${PRISM_MANAGED_SOURCES}
  COMMENT "Building managed engine (C# 14 / .NET 10)"
  VERBATIM)

add_custom_target(prism_managed ALL DEPENDS ${PRISM_MANAGED_OUT}/PrismEngine.dll)
