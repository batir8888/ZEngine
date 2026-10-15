file(GLOB PRISM_ENGINE_SOURCES CONFIGURE_DEPENDS src/*.cpp)
file(GLOB PRISM_ENGINE_HEADERS CONFIGURE_DEPENDS include/prism/*.h)
if(PRISM_LINUX)
  # The Vulkan implementation of the D3D11 subset the renderer uses.
  file(GLOB PRISM_GPU_SOURCES CONFIGURE_DEPENDS src/gpu/*.cpp)
  list(APPEND PRISM_ENGINE_SOURCES ${PRISM_GPU_SOURCES})
endif()

add_library(prism_core STATIC ${PRISM_ENGINE_SOURCES} ${PRISM_ENGINE_HEADERS})
target_include_directories(prism_core PUBLIC include ${PRISM_EXTERN_DIR})
if(WIN32)
  target_link_libraries(prism_core PUBLIC d3d11 dxgi d3dcompiler advapi32 dbghelp psapi dotnet_hosting box3d box2d yogacore)
else()
  # <d3d11_1.h> & co. resolve to the shim headers; they are public because Renderer.h includes them.
  target_include_directories(prism_core PUBLIC src/gpu/shim PRIVATE src src/gpu)
  target_link_libraries(prism_core PUBLIC ${PRISM_SDL_TARGET} vulkan_headers_iface dotnet_hosting box3d box2d yogacore
                        Threads::Threads ${CMAKE_DL_LIBS})
endif()

# The default UI font lives next to every executable in <bin>/fonts.
add_custom_command(TARGET prism_core POST_BUILD
  COMMAND ${CMAKE_COMMAND} -E make_directory ${CMAKE_BINARY_DIR}/bin/fonts
  COMMAND ${CMAKE_COMMAND} -E copy_if_different ${PRISM_DEFAULT_FONT} ${CMAKE_BINARY_DIR}/bin/fonts/DefaultFont.ttf)
if(PRISM_LINUX)
  # The shader compiler next to the executables: <bin>/dxc/{bin,lib}.
  add_custom_command(TARGET prism_core POST_BUILD
    COMMAND ${CMAKE_COMMAND} -E make_directory ${CMAKE_BINARY_DIR}/bin/dxc
    COMMAND ${CMAKE_COMMAND} -E copy_directory ${PRISM_DXC_DIR}/bin ${CMAKE_BINARY_DIR}/bin/dxc/bin
    COMMAND ${CMAKE_COMMAND} -E copy_directory ${PRISM_DXC_DIR}/lib ${CMAKE_BINARY_DIR}/bin/dxc/lib)
endif()
