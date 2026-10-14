cmake_minimum_required(VERSION 3.24)
project(PrismEngine VERSION 0.1.0 LANGUAGES C CXX)

set(CMAKE_CXX_STANDARD 20)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_CXX_EXTENSIONS OFF)
# Single-config generators (Ninja) without -DCMAKE_BUILD_TYPE would otherwise build without optimizations.
get_property(PRISM_MULTI_CONFIG GLOBAL PROPERTY GENERATOR_IS_MULTI_CONFIG)
if(NOT PRISM_MULTI_CONFIG AND NOT CMAKE_BUILD_TYPE)
  set(CMAKE_BUILD_TYPE Release CACHE STRING "Build type" FORCE)
endif()
# Whole-program optimization (/GL + /LTCG) for shipping builds. Off by default: every executable linking the engine
# (editor, player, each test) then runs the whole code generation at link time, which multiplies build times.
option(PRISM_LTO "Link-time optimization in Release builds" OFF)
if(PRISM_LTO)
  set(CMAKE_INTERPROCEDURAL_OPTIMIZATION_RELEASE ON)
endif()
set(CMAKE_RUNTIME_OUTPUT_DIRECTORY ${CMAKE_BINARY_DIR}/bin)
set(CMAKE_LIBRARY_OUTPUT_DIRECTORY ${CMAKE_BINARY_DIR}/bin)
set(CMAKE_ARCHIVE_OUTPUT_DIRECTORY ${CMAKE_BINARY_DIR}/lib)

if(NOT WIN32)
  message(FATAL_ERROR "Prism Engine milestone 1 targets Windows (Direct3D 11).")
endif()

add_compile_definitions(NOMINMAX WIN32_LEAN_AND_MEAN _CRT_SECURE_NO_WARNINGS UNICODE _UNICODE)
if(MSVC)
  add_compile_options(/W3 /utf-8 /permissive- /Zc:__cplusplus /MP)
  # Release builds carry symbols (.pdb next to the binaries) so crash reports and dumps can be read.
  add_compile_options($<$<CONFIG:Release>:/Zi>)
  add_link_options($<$<CONFIG:Release>:/DEBUG> $<$<CONFIG:Release>:/OPT:REF> $<$<CONFIG:Release>:/OPT:ICF>)
endif()

include(cmake/Dependencies.cmake)
enable_testing()

add_subdirectory(engine)
add_subdirectory(managed)
add_subdirectory(editor)
add_subdirectory(player)
add_subdirectory(tests)
add_subdirectory(tools/bench)

# The editor's offline package cache (a folder registry): packages/<name>/<version>/package.json.
file(GLOB_RECURSE PRISM_PACKAGE_FILES CONFIGURE_DEPENDS ${CMAKE_SOURCE_DIR}/packages/*)
add_custom_target(prism_packages ALL
  COMMAND ${CMAKE_COMMAND} -E copy_directory ${CMAKE_SOURCE_DIR}/packages ${CMAKE_BINARY_DIR}/bin/packages
  SOURCES ${PRISM_PACKAGE_FILES})
add_dependencies(prism_editor prism_packages)

# `cmake --install <build> --prefix dist` produces a relocatable editor + player folder.
install(TARGETS prism_editor prism_player RUNTIME DESTINATION .)
install(DIRECTORY ${CMAKE_BINARY_DIR}/bin/managed DESTINATION . FILES_MATCHING PATTERN "*" PATTERN "*.pdb" EXCLUDE)
install(DIRECTORY ${CMAKE_BINARY_DIR}/bin/fonts DESTINATION .)
install(DIRECTORY ${CMAKE_BINARY_DIR}/bin/packages DESTINATION .)
install(FILES README.md LICENSE-THIRD-PARTY.md DESTINATION .)
