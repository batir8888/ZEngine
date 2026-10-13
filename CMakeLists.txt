cmake_minimum_required(VERSION 3.24)
project(PrismEngine VERSION 0.1.0 LANGUAGES C CXX)

set(CMAKE_CXX_STANDARD 20)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_CXX_EXTENSIONS OFF)
set(CMAKE_RUNTIME_OUTPUT_DIRECTORY ${CMAKE_BINARY_DIR}/bin)
set(CMAKE_LIBRARY_OUTPUT_DIRECTORY ${CMAKE_BINARY_DIR}/bin)
set(CMAKE_ARCHIVE_OUTPUT_DIRECTORY ${CMAKE_BINARY_DIR}/lib)

if(NOT WIN32)
  message(FATAL_ERROR "Prism Engine milestone 1 targets Windows (Direct3D 11).")
endif()

add_compile_definitions(NOMINMAX WIN32_LEAN_AND_MEAN _CRT_SECURE_NO_WARNINGS UNICODE _UNICODE)
if(MSVC)
  add_compile_options(/W3 /utf-8 /permissive- /Zc:__cplusplus /MP)
endif()

include(cmake/Dependencies.cmake)
enable_testing()

add_subdirectory(engine)
add_subdirectory(managed)
add_subdirectory(editor)
add_subdirectory(player)
add_subdirectory(tests)

# `cmake --install <build> --prefix dist` produces a relocatable editor + player folder.
install(TARGETS prism_editor prism_player RUNTIME DESTINATION .)
install(DIRECTORY ${CMAKE_BINARY_DIR}/bin/managed DESTINATION . FILES_MATCHING PATTERN "*" PATTERN "*.pdb" EXCLUDE)
install(DIRECTORY ${CMAKE_BINARY_DIR}/bin/fonts DESTINATION .)
install(FILES README.md LICENSE-THIRD-PARTY.md DESTINATION .)
