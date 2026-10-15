# Third-party dependencies, fetched at configure time (all permissively licensed).
include(FetchContent)
set(FETCHCONTENT_QUIET OFF)

set(PRISM_EXTERN_DIR ${CMAKE_SOURCE_DIR}/extern)
file(MAKE_DIRECTORY ${PRISM_EXTERN_DIR}/nlohmann ${PRISM_EXTERN_DIR}/stb)

# --- nlohmann/json (single header, MIT) ------------------------------------
if(NOT EXISTS ${PRISM_EXTERN_DIR}/nlohmann/json.hpp)
  file(DOWNLOAD https://github.com/nlohmann/json/releases/download/v3.12.0/json.hpp
       ${PRISM_EXTERN_DIR}/nlohmann/json.hpp SHOW_PROGRESS STATUS _st)
  list(GET _st 0 _code)
  if(NOT _code EQUAL 0)
    message(FATAL_ERROR "Failed to download nlohmann/json: ${_st}")
  endif()
endif()

# --- stb_image (public domain / MIT) ---------------------------------------
if(NOT EXISTS ${PRISM_EXTERN_DIR}/stb/stb_image.h)
  file(DOWNLOAD https://raw.githubusercontent.com/nothings/stb/master/stb_image.h
       ${PRISM_EXTERN_DIR}/stb/stb_image.h SHOW_PROGRESS STATUS _st)
  list(GET _st 0 _code)
  if(NOT _code EQUAL 0)
    message(FATAL_ERROR "Failed to download stb_image: ${_st}")
  endif()
endif()

# --- miniaudio (public domain / MIT-0): audio playback ------------------------
file(MAKE_DIRECTORY ${PRISM_EXTERN_DIR}/miniaudio)
if(NOT EXISTS ${PRISM_EXTERN_DIR}/miniaudio/miniaudio.h)
  file(DOWNLOAD https://raw.githubusercontent.com/mackron/miniaudio/0.11.22/miniaudio.h
       ${PRISM_EXTERN_DIR}/miniaudio/miniaudio.h SHOW_PROGRESS STATUS _st)
  list(GET _st 0 _code)
  if(NOT _code EQUAL 0)
    message(FATAL_ERROR "Failed to download miniaudio: ${_st}")
  endif()
endif()

# stb_dxt: BC1/BC3 block compression of imported textures.
if(NOT EXISTS ${PRISM_EXTERN_DIR}/stb/stb_dxt.h)
  file(DOWNLOAD https://raw.githubusercontent.com/nothings/stb/master/stb_dxt.h
       ${PRISM_EXTERN_DIR}/stb/stb_dxt.h SHOW_PROGRESS STATUS _st)
  list(GET _st 0 _code)
  if(NOT _code EQUAL 0)
    message(FATAL_ERROR "Failed to download stb_dxt: ${_st}")
  endif()
endif()

if(NOT EXISTS ${PRISM_EXTERN_DIR}/stb/stb_image_write.h)
  file(DOWNLOAD https://raw.githubusercontent.com/nothings/stb/master/stb_image_write.h
       ${PRISM_EXTERN_DIR}/stb/stb_image_write.h SHOW_PROGRESS STATUS _st)
  list(GET _st 0 _code)
  if(NOT _code EQUAL 0)
    message(FATAL_ERROR "Failed to download stb_image_write: ${_st}")
  endif()
endif()

if(NOT EXISTS ${PRISM_EXTERN_DIR}/stb/stb_truetype.h)
  file(DOWNLOAD https://raw.githubusercontent.com/nothings/stb/master/stb_truetype.h
       ${PRISM_EXTERN_DIR}/stb/stb_truetype.h SHOW_PROGRESS STATUS _st)
  list(GET _st 0 _code)
  if(NOT _code EQUAL 0)
    message(FATAL_ERROR "Failed to download stb_truetype: ${_st}")
  endif()
endif()

# Default UI font (Roboto, Apache-2.0, engine/assets/fonts): used by the runtime UI system.
set(PRISM_DEFAULT_FONT ${CMAKE_SOURCE_DIR}/engine/assets/fonts/Roboto-Medium.ttf)

# --- Box3D (MIT, Erin Catto): rigid bodies, colliders, sensors, joints, queries, character mover ------------
# The library is a handful of C17 files; they are compiled here instead of through the upstream CMake project
# (which forces the static CRT and builds samples/tests).
FetchContent_Declare(box3d
  URL https://github.com/erincatto/box3d/archive/a2e4816b4359b32408d5623784a7fe2d7259d3d6.zip
  DOWNLOAD_EXTRACT_TIMESTAMP TRUE
  SOURCE_SUBDIR prism-no-cmake)   # download only; the project is built below
FetchContent_MakeAvailable(box3d)
file(GLOB BOX3D_SOURCES CONFIGURE_DEPENDS "${box3d_SOURCE_DIR}/src/*.c")
add_library(box3d STATIC ${BOX3D_SOURCES})
target_include_directories(box3d PUBLIC "${box3d_SOURCE_DIR}/include" PRIVATE "${box3d_SOURCE_DIR}/src")
set_target_properties(box3d PROPERTIES C_STANDARD 17 C_STANDARD_REQUIRED YES C_EXTENSIONS YES)
if(MSVC)
  target_compile_options(box3d PRIVATE /W3 /wd4244 /wd4267 /wd4996)
  # Only the 8-wide kernels need AVX2; they are selected at run time on CPUs that support them.
  set_source_files_properties("${box3d_SOURCE_DIR}/src/wide8.c" PROPERTIES COMPILE_OPTIONS "/arch:AVX2")
else()
  target_compile_options(box3d PRIVATE -w)
  if(CMAKE_SYSTEM_PROCESSOR MATCHES "x86_64|AMD64")
    set_source_files_properties("${box3d_SOURCE_DIR}/src/wide8.c" PROPERTIES COMPILE_OPTIONS "-mavx2;-mfma")
  endif()
  target_link_libraries(box3d PUBLIC m Threads::Threads)
endif()

# --- Box2D v3 (MIT, Erin Catto): 2D rigid bodies, colliders, sensors, joints and queries ------------------------
FetchContent_Declare(box2d
  URL https://github.com/erincatto/box2d/archive/refs/tags/v3.1.1.zip
  DOWNLOAD_EXTRACT_TIMESTAMP TRUE
  SOURCE_SUBDIR prism-no-cmake)   # download only; built below like Box3D
FetchContent_MakeAvailable(box2d)
file(GLOB BOX2D_SOURCES CONFIGURE_DEPENDS "${box2d_SOURCE_DIR}/src/*.c")
add_library(box2d STATIC ${BOX2D_SOURCES})
target_include_directories(box2d PUBLIC "${box2d_SOURCE_DIR}/include" PRIVATE "${box2d_SOURCE_DIR}/src")
set_target_properties(box2d PROPERTIES C_STANDARD 17 C_STANDARD_REQUIRED YES C_EXTENSIONS YES)
if(MSVC)
  target_compile_options(box2d PRIVATE /W3 /wd4244 /wd4267 /wd4996)
else()
  target_compile_options(box2d PRIVATE -w)
  target_link_libraries(box2d PUBLIC m Threads::Threads)
endif()

# --- Yoga 3 (MIT, Meta): flexbox layout for UI Toolkit (the same engine Unity's UI Toolkit uses) ---------------
FetchContent_Declare(yoga
  URL https://github.com/facebook/yoga/archive/refs/tags/v3.2.1.zip
  DOWNLOAD_EXTRACT_TIMESTAMP TRUE
  SOURCE_SUBDIR prism-no-cmake)   # download only; built below
FetchContent_MakeAvailable(yoga)
file(GLOB_RECURSE YOGA_SOURCES CONFIGURE_DEPENDS "${yoga_SOURCE_DIR}/yoga/*.cpp")
add_library(yogacore STATIC ${YOGA_SOURCES})
target_include_directories(yogacore PUBLIC "${yoga_SOURCE_DIR}")
set_target_properties(yogacore PROPERTIES CXX_STANDARD 20 CXX_STANDARD_REQUIRED YES)
if(MSVC)
  target_compile_options(yogacore PRIVATE /W3 /wd4244 /wd4267)
else()
  target_compile_options(yogacore PRIVATE -w)
endif()

# --- .NET hosting (nethost) from the installed apphost pack ----------------
if(WIN32)
  set(_dotnet_rid win-x64)
  if(DEFINED ENV{DOTNET_ROOT})
    set(_dotnet_roots "$ENV{DOTNET_ROOT}")
  else()
    set(_dotnet_roots "$ENV{ProgramFiles}/dotnet")
  endif()
else()
  set(_dotnet_rid linux-x64)
  set(_dotnet_roots "")
  if(DEFINED ENV{DOTNET_ROOT})
    list(APPEND _dotnet_roots "$ENV{DOTNET_ROOT}")
  endif()
  list(APPEND _dotnet_roots /usr/share/dotnet /usr/lib/dotnet /usr/lib64/dotnet /usr/local/share/dotnet /opt/dotnet "$ENV{HOME}/.dotnet")
endif()
# -DPRISM_NETHOST_DIR=<folder with nethost.h, hostfxr.h, coreclr_delegates.h> skips the search (cross builds).
if(NOT PRISM_NETHOST_DIR)
  foreach(_root IN LISTS _dotnet_roots)
    file(GLOB _nethost_dirs "${_root}/packs/Microsoft.NETCore.App.Host.${_dotnet_rid}/*/runtimes/${_dotnet_rid}/native")
    if(_nethost_dirs)
      list(SORT _nethost_dirs COMPARE NATURAL)
      list(REVERSE _nethost_dirs)
      list(GET _nethost_dirs 0 PRISM_NETHOST_DIR)
      set(_dotnet_root "${_root}")
      break()
    endif()
  endforeach()
endif()
if(NOT EXISTS "${PRISM_NETHOST_DIR}/nethost.h")
  message(FATAL_ERROR "nethost not found. Install the .NET 10 SDK (apphost pack). Looked in: ${_dotnet_roots} (packs/Microsoft.NETCore.App.Host.${_dotnet_rid})")
endif()
message(STATUS "nethost: ${PRISM_NETHOST_DIR}")
set(PRISM_DOTNET_ROOT "${_dotnet_root}" CACHE INTERNAL "")
set(PRISM_DOTNET_RID "${_dotnet_rid}" CACHE INTERNAL "")

# Only the headers (hostfxr.h, coreclr_delegates.h) are used; hostfxr is located at runtime.
add_library(dotnet_hosting INTERFACE)
target_include_directories(dotnet_hosting INTERFACE "${PRISM_NETHOST_DIR}")

if(PRISM_LINUX)
  # --- SDL3 (zlib): window, input, clipboard, dialogs ------------------------------------------------------------
  # A system SDL3 is used when present; otherwise it is built from source, statically. Building needs the X11 /
  # Wayland development packages (see docs/LINUX.md); SDL loads them at run time.
  find_package(SDL3 3.2 QUIET CONFIG)
  if(NOT SDL3_FOUND)
    set(SDL_SHARED OFF CACHE BOOL "" FORCE)
    set(SDL_STATIC ON CACHE BOOL "" FORCE)
    set(SDL_TESTS OFF CACHE BOOL "" FORCE)
    set(SDL_TEST_LIBRARY OFF CACHE BOOL "" FORCE)
    set(SDL_EXAMPLES OFF CACHE BOOL "" FORCE)
    set(SDL_INSTALL OFF CACHE BOOL "" FORCE)
    FetchContent_Declare(SDL3
      URL https://github.com/libsdl-org/SDL/releases/download/release-3.2.28/SDL3-3.2.28.tar.gz
      DOWNLOAD_EXTRACT_TIMESTAMP TRUE)
    FetchContent_MakeAvailable(SDL3)
  endif()
  if(TARGET SDL3::SDL3)
    set(PRISM_SDL_TARGET SDL3::SDL3)
  else()
    set(PRISM_SDL_TARGET SDL3::SDL3-static)
  endif()

  # --- Vulkan headers (Apache-2.0 / MIT): the loader is opened at run time, nothing is linked -------------------
  FetchContent_Declare(vulkan_headers
    URL https://github.com/KhronosGroup/Vulkan-Headers/archive/refs/tags/v1.4.321.tar.gz
    DOWNLOAD_EXTRACT_TIMESTAMP TRUE
    SOURCE_SUBDIR prism-no-cmake)
  FetchContent_MakeAvailable(vulkan_headers)
  add_library(vulkan_headers_iface INTERFACE)
  target_include_directories(vulkan_headers_iface INTERFACE "${vulkan_headers_SOURCE_DIR}/include")
  target_compile_definitions(vulkan_headers_iface INTERFACE VK_NO_PROTOTYPES)

  # --- DirectX Shader Compiler (NCSA): HLSL -> SPIR-V at run time, shipped next to the executables --------------
  FetchContent_Declare(dxc
    URL https://github.com/microsoft/DirectXShaderCompiler/releases/download/v1.9.2602.24/linux_dxc_2026_05_26.x86_64.tar.gz
    DOWNLOAD_EXTRACT_TIMESTAMP TRUE
    SOURCE_SUBDIR prism-no-cmake)
  FetchContent_MakeAvailable(dxc)
  set(PRISM_DXC_DIR "${dxc_SOURCE_DIR}" CACHE INTERNAL "")
endif()
