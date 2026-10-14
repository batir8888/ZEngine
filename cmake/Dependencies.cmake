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

# --- Dear ImGui, docking branch (MIT), editor UI only ----------------------
FetchContent_Declare(imgui
  GIT_REPOSITORY https://github.com/ocornut/imgui.git
  GIT_TAG docking
  GIT_SHALLOW TRUE)
FetchContent_GetProperties(imgui)
if(NOT imgui_POPULATED)
  FetchContent_Populate(imgui)
endif()

# Default UI font shipped with ImGui (Roboto, Apache-2.0): used by the runtime UI system.
set(PRISM_DEFAULT_FONT ${imgui_SOURCE_DIR}/misc/fonts/Roboto-Medium.ttf)

add_library(imgui STATIC
  ${imgui_SOURCE_DIR}/imgui.cpp
  ${imgui_SOURCE_DIR}/imgui_draw.cpp
  ${imgui_SOURCE_DIR}/imgui_tables.cpp
  ${imgui_SOURCE_DIR}/imgui_widgets.cpp
  ${imgui_SOURCE_DIR}/imgui_demo.cpp
  ${imgui_SOURCE_DIR}/backends/imgui_impl_win32.cpp
  ${imgui_SOURCE_DIR}/backends/imgui_impl_dx11.cpp)
target_include_directories(imgui PUBLIC ${imgui_SOURCE_DIR} ${imgui_SOURCE_DIR}/backends)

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
endif()

# --- .NET hosting (nethost) from the installed apphost pack ----------------
if(DEFINED ENV{DOTNET_ROOT})
  set(_dotnet_root "$ENV{DOTNET_ROOT}")
else()
  set(_dotnet_root "$ENV{ProgramFiles}/dotnet")
endif()
file(GLOB _nethost_dirs "${_dotnet_root}/packs/Microsoft.NETCore.App.Host.win-x64/*/runtimes/win-x64/native")
list(SORT _nethost_dirs COMPARE NATURAL)
list(REVERSE _nethost_dirs)
list(GET _nethost_dirs 0 PRISM_NETHOST_DIR)
if(NOT EXISTS "${PRISM_NETHOST_DIR}/nethost.h")
  message(FATAL_ERROR "nethost not found. Install the .NET 10 SDK (apphost pack). Looked in ${_dotnet_root}/packs")
endif()
message(STATUS "nethost: ${PRISM_NETHOST_DIR}")

# Only the headers (hostfxr.h, coreclr_delegates.h) are used; hostfxr.dll is located at runtime.
add_library(dotnet_hosting INTERFACE)
target_include_directories(dotnet_hosting INTERFACE "${PRISM_NETHOST_DIR}")
