add_executable(prism_smoke smoke_core.cpp)
target_link_libraries(prism_smoke PRIVATE prism_core)

add_executable(prism_anim_smoke smoke_animation.cpp)
target_link_libraries(prism_anim_smoke PRIVATE prism_core)

add_executable(prism_prefab_smoke smoke_prefab.cpp)
target_link_libraries(prism_prefab_smoke PRIVATE prism_core)

add_executable(prism_physics_smoke smoke_physics.cpp)
target_link_libraries(prism_physics_smoke PRIVATE prism_core)

add_executable(prism_model_smoke smoke_model.cpp)
target_link_libraries(prism_model_smoke PRIVATE prism_core)

add_executable(prism_particles_smoke smoke_particles.cpp)
target_link_libraries(prism_particles_smoke PRIVATE prism_core)

add_executable(prism_ui_smoke smoke_ui.cpp)
target_link_libraries(prism_ui_smoke PRIVATE prism_core)

add_executable(prism_script_smoke smoke_scripting.cpp)
target_link_libraries(prism_script_smoke PRIVATE prism_core)
add_dependencies(prism_script_smoke prism_managed)

add_executable(prism_audio_smoke smoke_audio.cpp)
target_link_libraries(prism_audio_smoke PRIVATE prism_core)

add_executable(prism_asm_smoke smoke_assemblies.cpp)
target_link_libraries(prism_asm_smoke PRIVATE prism_core)
add_dependencies(prism_asm_smoke prism_managed)

add_executable(prism_testfw_smoke smoke_testing.cpp)
target_link_libraries(prism_testfw_smoke PRIVATE prism_core)
add_dependencies(prism_testfw_smoke prism_managed)

# Run with: ctest --test-dir build/<config>
enable_testing()
add_test(NAME core COMMAND prism_smoke WORKING_DIRECTORY ${CMAKE_BINARY_DIR}/bin)
add_test(NAME animation COMMAND prism_anim_smoke WORKING_DIRECTORY ${CMAKE_BINARY_DIR}/bin)
add_test(NAME prefab COMMAND prism_prefab_smoke WORKING_DIRECTORY ${CMAKE_BINARY_DIR}/bin)
add_test(NAME physics COMMAND prism_physics_smoke WORKING_DIRECTORY ${CMAKE_BINARY_DIR}/bin)
add_test(NAME model COMMAND prism_model_smoke WORKING_DIRECTORY ${CMAKE_BINARY_DIR}/bin)
add_test(NAME particles COMMAND prism_particles_smoke WORKING_DIRECTORY ${CMAKE_BINARY_DIR}/bin)
add_test(NAME ui COMMAND prism_ui_smoke WORKING_DIRECTORY ${CMAKE_BINARY_DIR}/bin)
add_test(NAME scripting COMMAND prism_script_smoke WORKING_DIRECTORY ${CMAKE_BINARY_DIR}/bin)
add_test(NAME assemblies COMMAND prism_asm_smoke WORKING_DIRECTORY ${CMAKE_BINARY_DIR}/bin)
add_test(NAME testing COMMAND prism_testfw_smoke WORKING_DIRECTORY ${CMAKE_BINARY_DIR}/bin)
add_test(NAME audio COMMAND prism_audio_smoke WORKING_DIRECTORY ${CMAKE_BINARY_DIR}/bin)

add_executable(prism_vcs_smoke smoke_vcs.cpp)
target_link_libraries(prism_vcs_smoke PRIVATE prism_core)
add_test(NAME vcs COMMAND prism_vcs_smoke WORKING_DIRECTORY ${CMAKE_BINARY_DIR}/bin)

add_executable(prism_packages_smoke smoke_packages.cpp)
target_link_libraries(prism_packages_smoke PRIVATE prism_core)
add_dependencies(prism_packages_smoke prism_packages)
add_test(NAME packages COMMAND prism_packages_smoke WORKING_DIRECTORY ${CMAKE_BINARY_DIR}/bin)

add_executable(prism_navigation_smoke smoke_navigation.cpp)
target_link_libraries(prism_navigation_smoke PRIVATE prism_core)
add_test(NAME navigation COMMAND prism_navigation_smoke WORKING_DIRECTORY ${CMAKE_BINARY_DIR}/bin)

add_executable(prism_shader_smoke smoke_shaders.cpp)
target_link_libraries(prism_shader_smoke PRIVATE prism_core)
add_test(NAME shaders COMMAND prism_shader_smoke WORKING_DIRECTORY ${CMAKE_BINARY_DIR}/bin)

add_executable(prism_server_smoke smoke_server.cpp)
target_link_libraries(prism_server_smoke PRIVATE prism_core)
add_dependencies(prism_server_smoke prism_player)
add_test(NAME server COMMAND prism_server_smoke WORKING_DIRECTORY ${CMAKE_BINARY_DIR}/bin)

add_executable(prism_physics2d_smoke smoke_physics2d.cpp)
target_link_libraries(prism_physics2d_smoke PRIVATE prism_core)
add_test(NAME physics2d COMMAND prism_physics2d_smoke WORKING_DIRECTORY ${CMAKE_BINARY_DIR}/bin)

add_executable(prism_tilemap_smoke smoke_tilemap.cpp)
target_link_libraries(prism_tilemap_smoke PRIVATE prism_core)
add_test(NAME tilemap COMMAND prism_tilemap_smoke WORKING_DIRECTORY ${CMAKE_BINARY_DIR}/bin)

add_executable(prism_uitk_smoke smoke_uitk.cpp)
target_link_libraries(prism_uitk_smoke PRIVATE prism_core)
add_test(NAME uitoolkit COMMAND prism_uitk_smoke WORKING_DIRECTORY ${CMAKE_BINARY_DIR}/bin)

add_executable(prism_lighting_smoke smoke_lighting.cpp)
target_link_libraries(prism_lighting_smoke PRIVATE prism_core)
add_test(NAME lighting COMMAND prism_lighting_smoke WORKING_DIRECTORY ${CMAKE_BINARY_DIR}/bin)

# Micro benchmarks (run by scripts/bench.cmd, not by ctest).
add_executable(prism_bench_micro bench_micro.cpp)
target_link_libraries(prism_bench_micro PRIVATE prism_core)
add_dependencies(prism_bench_micro prism_managed)
