add_executable(prism_editor
  src/main.cpp
  src/EditorApp.cpp
  src/Panels.cpp
  src/SceneView.cpp
  src/AnimationEditor.cpp
  src/UIEditor.cpp
  src/ProfilerWindow.cpp
  src/LightingWindow.cpp
  src/ScriptIde.cpp
  src/TestRunnerWindow.cpp
  src/ComponentOps.cpp
  src/AudioEditor.cpp
  src/InputActionsEditor.cpp
  src/BuildPipeline.cpp
  src/EditorScripting.cpp
  src/Shortcuts.cpp
  src/Search.cpp
  src/Layouts.cpp
  src/Tasks.cpp
  src/AssetOps.cpp
  src/FrameDebugger.cpp
  src/MemoryProfiler.cpp
  src/Overlays.cpp
  src/Stages.cpp
  src/VersionControl.cpp
  src/PackageManagerWindow.cpp
  src/NavigationWindow.cpp
  src/ShaderEditor.cpp
  src/ShaderGraphWindow.cpp
  src/TimelineWindow.cpp
  src/TilePaletteWindow.cpp
  src/UIToolkitHost.cpp
  src/UIToolkitWindows.cpp
  src/InspectorUITK.cpp
  src/UIDebuggerWindow.cpp
  src/UIBuilderWindow.cpp
  src/ConsoleUITK.cpp
  src/UITKForm.cpp
  src/SettingsUITK.cpp
  src/DiagnosticsUITK.cpp
  src/AssetToolsUITK.cpp
  src/DevToolsUITK.cpp
  src/ShellUITK.cpp
  src/ViewsUITK.cpp
  src/TimelineUITK.cpp
  src/DialogsUITK.cpp
  src/OverlaysUITK.cpp
  src/MenuAdapter.cpp
  src/MenusUITK.cpp
  src/DockUITK.cpp
  src/CanvasUITK.cpp
  src/ImTk.cpp
  src/HierarchyUITK.cpp
  src/ProjectUITK.cpp
  src/EditorUtil.cpp
  src/EditorIcons.cpp
  src/Gui.cpp)
if(WIN32)
  set_target_properties(prism_editor PROPERTIES WIN32_EXECUTABLE TRUE)
  target_link_libraries(prism_editor PRIVATE prism_core shell32 ole32 comdlg32)
else()
  target_link_libraries(prism_editor PRIVATE prism_core)
endif()
target_include_directories(prism_editor PRIVATE src)
add_dependencies(prism_editor prism_managed prism_player)

# Keep the player next to the editor (used by "Build Player").
add_custom_command(TARGET prism_editor POST_BUILD
  COMMAND ${CMAKE_COMMAND} -E echo "Prism editor built.")
