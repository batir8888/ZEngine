file(GLOB PRISM_ENGINE_SOURCES CONFIGURE_DEPENDS src/*.cpp)
file(GLOB PRISM_ENGINE_HEADERS CONFIGURE_DEPENDS include/prism/*.h)

add_library(prism_core STATIC ${PRISM_ENGINE_SOURCES} ${PRISM_ENGINE_HEADERS})
target_include_directories(prism_core PUBLIC include ${PRISM_EXTERN_DIR})
target_link_libraries(prism_core PUBLIC d3d11 dxgi d3dcompiler advapi32 dbghelp psapi dotnet_hosting box3d box2d yogacore)

# The default UI font lives next to every executable in <bin>/fonts.
add_custom_command(TARGET prism_core POST_BUILD
  COMMAND ${CMAKE_COMMAND} -E make_directory ${CMAKE_BINARY_DIR}/bin/fonts
  COMMAND ${CMAKE_COMMAND} -E copy_if_different ${PRISM_DEFAULT_FONT} ${CMAKE_BINARY_DIR}/bin/fonts/DefaultFont.ttf)
