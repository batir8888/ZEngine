#include "EditorApp.h"
#include "Gui.h"
#include "DockUITK.h"
#include "MenuAdapter.h"

#include <windows.h>
#include <shellapi.h>


#include "EditorUtil.h"
#include "ScriptIde.h"
#include "prism/ScriptSolution.h"
#include "prism/ImageIO.h"
#include "prism/Profiler.h"
#include "prism/SceneSerializer.h"


namespace prism::editor {

// ------------------------------- UndoStack ---------------------------------
void UndoStack::Reset(const Json& state) {
    undo_.clear();
    redo_.clear();
    undoLabels_.clear();
    redoLabels_.clear();
    current_ = state;
}

bool UndoStack::Commit(const Json& state, const std::string& label) {
    if (state == current_) return false;
    undo_.push_back(std::move(current_));
    undoLabels_.push_back(label);
    if (undo_.size() > kMaxSteps) {
        undo_.erase(undo_.begin());
        undoLabels_.erase(undoLabels_.begin());
    }
    redo_.clear();
    redoLabels_.clear();
    current_ = state;
    return true;
}

const Json* UndoStack::Undo() {
    if (undo_.empty()) return nullptr;
    redo_.push_back(std::move(current_));
    redoLabels_.push_back(undoLabels_.back());
    current_ = std::move(undo_.back());
    undo_.pop_back();
    undoLabels_.pop_back();
    return &current_;
}

const Json* UndoStack::Redo() {
    if (redo_.empty()) return nullptr;
    undo_.push_back(std::move(current_));
    undoLabels_.push_back(redoLabels_.back());
    current_ = std::move(redo_.back());
    redo_.pop_back();
    redoLabels_.pop_back();
    return &current_;
}

// ------------------------------ lifecycle ----------------------------------
void EditorApp::SetStatus(const std::string& s, int level) {
    status_ = s;
    statusUntil_ = gui::GetTime() + 5.0;
    if (s.empty()) return;
    // The same message again refreshes its toast instead of stacking another.
    for (auto& t : toasts_)
        if (t.text == s) { t.t0 = gui::GetTime(); t.level = level; return; }
    toasts_.push_back({s, level, gui::GetTime()});
    if (toasts_.size() > 4) toasts_.erase(toasts_.begin());
}

GameObject* EditorApp::SelectedObject() {
    return selected_ ? Engine::Get().GetScene().Find(selected_) : nullptr;
}

int EditorApp::Run(const std::vector<std::wstring>& args) {
    wchar_t exe[MAX_PATH];
    GetModuleFileNameW(nullptr, exe, MAX_PATH);
    exeDir_ = fs::path(exe).parent_path();
    CoInitializeEx(nullptr, COINIT_APARTMENTTHREADED);

    fs::path projectArg;
    for (size_t i = 0; i < args.size(); ++i) {
        const std::wstring& a = args[i];
        auto next = [&]() -> std::wstring { return i + 1 < args.size() ? args[++i] : L""; };
        if (a == L"--project") projectArg = next();
        else if (a == L"--screenshot") autoScreenshot_ = next();
        else if (a == L"--frames") autoFrames_ = std::stoi(next());
        else if (a == L"--play") autoPlay_ = true;
        else if (a == L"--build") buildOut_ = next();
        else if (a == L"--create-project") createProject_ = next();
        else if (a == L"--run-tests") runTests_ = true;
        else if (a == L"--test-platform") testPlatform_ = Narrow(next());
        else if (a == L"--test-filter") testFilterArg_ = Narrow(next());
        else if (a == L"--test-results") testResultsPath_ = next();
        else if (a == L"--test-script") autoScript_ = next();
        else if (a == L"--bench") benchOut_ = next();
        else if (a == L"--warmup") benchWarmup_ = std::stoi(next());
        else if (a == L"--paced") benchPaced_ = true;
        else if (a == L"--headless") headless_ = true;
        else if (a == L"--scene") benchScene_ = Narrow(next());
        else if (a == L"--execute-method" || a == L"-executeMethod") executeMethod_ = Narrow(next());
        else if (a == L"--select") autoSelect_ = Narrow(next());
        else if (a == L"--focus") autoFocus_ = Narrow(next());
        else if (a == L"--tool") {
            std::wstring t = next();
            tool_ = t == L"rotate" ? Tool::Rotate : t == L"scale" ? Tool::Scale : t == L"hand" ? Tool::Hand : Tool::Move;
        }
    }

    Log::SetFile(UserDataDir() / "editor.log");

    // Batch modes (no window, for CI):
    //   prism_editor --create-project <dir>
    //   prism_editor --project <dir> --build <outDir>
    //   prism_editor --project <dir> --run-tests [--test-platform editmode|playmode|all] [--test-filter text]
    //                [--test-results file.xml]          exit code: 0 passed, 2 failed tests, 3 could not run
    //   prism_editor --project <dir> --execute-method Namespace.Class.Method   (exit code from EditorApplication.Exit)
    if (!buildOut_.empty() || !createProject_.empty() || runTests_ || !executeMethod_.empty()) {
        batch_ = true;
        if (AttachConsole(ATTACH_PARENT_PROCESS)) {
            FILE* f = nullptr;
            freopen_s(&f, "CONOUT$", "w", stdout);
            freopen_s(&f, "CONOUT$", "w", stderr);
        }
    }
    if (!createProject_.empty()) {
        fs::path dir = fs::absolute(createProject_);
        if (IsProjectDirectory(dir)) { Log::Error("'{}' already contains a project", Narrow(dir.wstring())); return 1; }
        if (!CreateProjectOnDisk(dir, Narrow(dir.filename().wstring()))) { Log::Error("Failed to create project"); return 1; }
        Log::Info("Created project at {}", Narrow(dir.wstring()));
        return 0;
    }
    if (runTests_) return RunTestsBatch(projectArg.empty() ? fs::path() : fs::absolute(projectArg));
    if (!executeMethod_.empty()) return RunExecuteMethodBatch(projectArg.empty() ? fs::path() : fs::absolute(projectArg));
    if (!buildOut_.empty()) {
        if (projectArg.empty() || !OpenProject(fs::absolute(projectArg))) {
            Log::Error("--build requires --project <dir> pointing to a valid project");
            return 2;
        }
        std::string msg;
        bool ok = BuildPlayer(fs::absolute(buildOut_), msg);
        Log::Write(ok ? LogLevel::Info : LogLevel::Error, msg);
        Engine::Get().Shutdown();
        return ok ? 0 : 1;
    }

    ephemeral_ = !autoScript_.empty() || autoFrames_ > 0 || !benchOut_.empty();
    if (!InitGraphics()) return 1;
    // Crash reports stay on this machine (nothing is sent); unsaved scene changes are backed up on the way down.
    static EditorApp* s_app = this;
    // Scripted / ephemeral runs keep their crash reports in the temp folder (they must not touch the user's data).
    fs::path crashDir = ephemeral_ ? fs::temp_directory_path() / "PrismEngine" / "Crashes" : UserDataDir() / "Crashes";
    InstallCrashHandler(crashDir, "Prism Editor " + std::string(kEditorVersion), [] {
        if (s_app && s_app->hasProject_ && Engine::Get().State() == PlayState::Edit && Engine::Get().SceneDirty()) s_app->BackupScene();
    });
    if (!ephemeral_) ShowPendingCrashReports();
    LoadPreferences();
    RegisterCommands();
    LoadShortcutProfile(prefs_.shortcutProfile);
    currentLayout_ = prefs_.layout;
    InitGui();
    LoadRecent();

    if (!projectArg.empty()) {
        fs::path p = fs::absolute(projectArg);
        auto t0 = std::chrono::steady_clock::now();
        if (!OpenProject(p)) Log::Error("Could not open project '{}'", Narrow(p.wstring()));
        else if (!benchScene_.empty()) RequestOpenScene(benchScene_);
        projectOpenMs_ = std::chrono::duration<double, std::milli>(std::chrono::steady_clock::now() - t0).count();
    }
    if (!benchOut_.empty()) {
        std::string name = benchScene_.empty() ? std::string("editor") : Narrow(fs::path(benchScene_).stem().wstring());
        name += autoPlay_ ? ".play" : ".edit";
        if (!autoSelect_.empty()) name += ".selected";
        if (benchPaced_) name += ".paced";
        bench_ = std::make_unique<BenchRecorder>(name, benchWarmup_, autoFrames_ > 0 ? autoFrames_ : 600);
        autoFrames_ = -1;   // the benchmark decides when to stop
    }

    if (!autoScript_.empty()) LoadAutomation(autoScript_);
    lastFrame_ = std::chrono::steady_clock::now();
    MainLoop();

    if (hasProject_) ClearSceneBackup();   // clean exit: nothing to recover
    if (hasProject_) SaveScriptWindows();
    if (hasProject_) SaveDockTree();
    if (hasProject_) Engine::Get().Shutdown();
    projectLock_.Release();
    ShutdownGui();
    renderer_.Shutdown();
    window_.Destroy();
    CoUninitialize();
    return exitCode_ >= 0 ? exitCode_ : 0;
}

bool EditorApp::InitGraphics() {
    // --headless: the window exists for messages and layout but is never shown, and there is no swap chain (the
    // renderer draws into an offscreen buffer): benchmarks and automation without a visible UI.
    if (!window_.Create("Prism Editor", 1600, 900, !headless_)) return false;
    window_.SetMessageHook([this](void* hwnd, unsigned msg, uintptr_t wp, intptr_t lp, intptr_t& result) {
        if (FrameMessage(hwnd, msg, wp, lp, result)) return true;
        return gui::ProcessMessage(hwnd, msg, wp, lp, result);
    });
    // Drop the system caption (the title bar is drawn by the editor).
    SetWindowPos(window_.Handle(), nullptr, 0, 0, 0, 0, SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
    window_.ConsumeResize();
    if (headless_) {
        if (!renderer_.Init(nullptr, window_.Width(), window_.Height())) return false;
        renderer_.UseOffscreenBackbuffer(window_.Width(), window_.Height());
        return true;
    }
    if (!renderer_.Init(window_.Handle(), window_.Width(), window_.Height())) return false;
    return true;
}

// theme: 0 dark, 1 light.
void ApplyStyle(int theme) {
    (void)theme;   // the editor's panels use the dark UI Toolkit theme
}

void EditorApp::InitGui() {
    guiReady_ = true;   // the window layer (Gui.h) needs no setup
}

void EditorApp::ShutdownGui() {
    guiReady_ = false;
}

bool EditorApp::OpenProject(const fs::path& root) {
    if (!IsProjectDirectory(root)) return false;
    // One editor per project. Retry briefly: a relaunching editor may still be releasing the lock.
    uint32_t owner = 0;
    bool locked = false;
    for (int i = 0; i < 30 && !(locked = projectLock_.Acquire(root, &owner)); ++i) Sleep(100);
    if (!locked) {
        Log::Error("Project '{}' is already open in another editor instance (process {})", Narrow(root.wstring()), owner);
        if (window_.Handle()) {
            std::wstring msg = L"The project\n" + root.wstring() + L"\nis already open in another Prism Editor window.";
            MessageBoxW(window_.Handle(), msg.c_str(), L"Project is open", MB_OK | MB_ICONINFORMATION);
            ProjectLock::ActivateProcessWindow(owner);
        }
        return false;
    }
    // Projects saved by another editor version: upgrade older ones, warn about newer ones (FR-PRJ-04).
    ProjectVersionInfo version = ReadProjectVersion(root);
    VersionCheck check = CheckProjectVersion(version);
    std::string saved = version.editorVersion.empty() ? std::string("an earlier version") : version.editorVersion;
    if (check == VersionCheck::Newer) {
        std::string msg = "This project was saved with Prism Editor " + saved + " (project format " + std::to_string(version.format) +
                          "), which is newer than this editor (" + kEditorVersion + ").\n\nOpening it here may lose data that this "
                          "version does not understand. Open anyway?";
        bool open = window_.Handle() && MessageBoxW(window_.Handle(), Widen(msg).c_str(), L"Newer project version",
                                                    MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2) == IDYES;
        if (!open) {
            Log::Error("Project '{}' comes from a newer editor ({}); not opened", Narrow(root.wstring()), saved);
            projectLock_.Release();
            return false;
        }
    } else if (check == VersionCheck::Older) {
        if (window_.Handle() && !version.editorVersion.empty()) {
            std::string msg = "This project was saved with Prism Editor " + saved + ". It will be upgraded to " + kEditorVersion +
                              "; older editors may not open it afterwards.\n\nUpgrade and open?";
            if (MessageBoxW(window_.Handle(), Widen(msg).c_str(), L"Upgrade project", MB_OKCANCEL | MB_ICONINFORMATION) != IDOK) {
                projectLock_.Release();
                return false;
            }
        }
        std::vector<std::string> steps;
        bool upgraded = UpgradeProject(root, steps);
        for (auto& s : steps) Log::Info("Project upgrade: {}", s);
        if (!upgraded) {
            Log::Error("Project upgrade failed; the project was not opened");
            projectLock_.Release();
            return false;
        }
    }
    projectRoot_ = root;
    Log::SetFile(root / "Logs" / "editor.log");

    Engine::Config cfg;
    cfg.projectRoot = root;
    cfg.managedDir = exeDir_ / "managed";
    cfg.compileScripts = true;
    Engine& engine = Engine::Get();
    InstallEditorHooks();   // before scripts load: [InitializeOnLoad] code may use the editor API
    if (!engine.Initialize(cfg)) return false;
    hasProject_ = true;
    // C# project files for external IDEs (cheap: files are only rewritten when their content changes).
    if (fs::exists(cfg.managedDir / "PrismEngine.dll")) WriteScriptSolution(root, cfg.managedDir);

    // Open the start scene, or the first scene found, or build a default one.
    std::string scenePath = engine.Settings().startScene;
    auto& db = AssetDatabase::Get();
    if (!db.FindByPath(scenePath)) {
        scenePath.clear();
        for (auto& r : db.All()) if (r.type == AssetType::Scene) { scenePath = r.path; break; }
    }
    if (!scenePath.empty() && engine.OpenScene(scenePath)) {
        // ok
    } else {
        engine.BuildDefaultScene();
    }
    undo_.Reset(SceneSerializer::Save(engine.GetScene()));
    selected_ = 0;
    currentFolder_ = "Assets";
    if (!batch_) RestoreScriptWindows();
    LoadGizmoSettings();
    LoadGameViewSettings();
    LoadOverlays();
    // Safe Mode offer: the project's code does not compile (FR-PRJ-06).
    if (!batch_ && engine.Scripts().Ready() && !engine.ScriptsOk()) dialog_ = Dialog::SafeMode;
    OfferSceneRecovery();

    // Remember in recent list.
    recentProjects_.erase(std::remove(recentProjects_.begin(), recentProjects_.end(), root), recentProjects_.end());
    recentProjects_.insert(recentProjects_.begin(), root);
    if (recentProjects_.size() > 10) recentProjects_.resize(10);
    if (!ephemeral_) SaveRecent();
    return true;
}

int EditorApp::RunTestsBatch(const fs::path& project) {
    if (project.empty() || !OpenProject(project)) {
        Log::Error("--run-tests requires --project <dir> pointing to a valid project");
        return 3;
    }
    Engine& e = Engine::Get();
    if (!e.ScriptsOk()) {
        Log::Error("Scripts do not compile:\n{}", e.ScriptDiagnostics());
        e.Shutdown();
        return 3;
    }
    std::vector<std::string> modes;
    if (testPlatform_ == "editmode" || testPlatform_ == "all") modes.push_back("edit");
    if (testPlatform_ == "playmode" || testPlatform_ == "all") modes.push_back("play");
    if (modes.empty()) { Log::Error("--test-platform must be editmode, playmode or all"); e.Shutdown(); return 3; }
    bool allPassed = true;
    for (const std::string& m : modes) {
        fs::path xml = testResultsPath_.empty() ? project / "TestResults" / (m == "edit" ? "EditMode.xml" : "PlayMode.xml")
                     : modes.size() == 1 ? fs::absolute(testResultsPath_)
                                         : fs::absolute(testResultsPath_).parent_path() /
                                               (testResultsPath_.stem().wstring() + (m == "edit" ? L"-EditMode" : L"-PlayMode") + testResultsPath_.extension().wstring());
        std::string summary;
        bool ok = TestSession::RunBlocking(e, m, testFilterArg_, xml, summary);
        Log::Write(ok ? LogLevel::Info : LogLevel::Error, std::string(m == "edit" ? "Edit Mode: " : "Play Mode: ") + summary);
        Log::Info("Results: {}", Narrow(xml.wstring()));
        allPassed &= ok;
    }
    e.Shutdown();
    return allPassed ? 0 : 2;
}

void EditorApp::RelaunchWithProject(const fs::path& root) {
    if (!hasProject_ || root != projectRoot_) {
        ProjectLock probe;
        uint32_t owner = 0;
        if (!probe.Acquire(root, &owner)) {   // already open elsewhere: switch to that editor instead
            if (!ProjectLock::ActivateProcessWindow(owner))
                Log::Warn("Project '{}' is already open in another editor instance", Narrow(root.wstring()));
            return;
        }
    }
    if (LaunchSelf(L"--project \"" + root.wstring() + L"\"")) window_.RequestClose();
}

void EditorApp::LoadRecent() {
    recentProjects_.clear();
    std::string text;
    if (!ReadTextFile(UserDataDir() / "recent_projects.json", text)) return;
    Json j = Json::parse(text, nullptr, false);
    if (!j.is_array()) return;
    for (auto& e : j) {
        if (!e.is_string()) continue;
        fs::path p = fs::path(Widen(e.get<std::string>()));
        std::error_code ec;
        if (fs::exists(p / "ProjectSettings", ec)) recentProjects_.push_back(p);
    }
}

void EditorApp::SaveRecent() {
    Json j = Json::array();
    for (auto& p : recentProjects_) j.push_back(Narrow(p.wstring()));
    WriteTextFile(UserDataDir() / "recent_projects.json", j.dump(2));
}

// ------------------------------- main loop ---------------------------------
void EditorApp::MainLoop() {
    Engine& engine = Engine::Get();
    double lastScriptPoll = 0;

    while (true) {
        {
            PRISM_PROFILE("Window.Messages");
            if (!window_.PumpMessages()) break;
        }
        if (window_.IsClosed()) {}
        if (window_.IsMinimized()) { Sleep(30); continue; }
        if (window_.ConsumeResize()) renderer_.ResizeBackbuffer(window_.Width(), window_.Height());
        // Files dropped from Explorer are copied into the folder open in the Project panel.
        if (auto dropped = window_.TakeDroppedFiles(); !dropped.empty()) {
            std::vector<fs::path> files(dropped.begin(), dropped.end());
            ImportExternalFiles(files);
            SetStatus("Imported " + std::to_string(files.size()) + " file(s) into " + currentFolder_);
        }

        auto now =std::chrono::steady_clock::now();
        deltaTime_ = std::min(std::chrono::duration<float>(now - lastFrame_).count(), 0.25f);
        lastFrame_ = now;
        fpsSmooth_ = fpsSmooth_ * 0.95f + (1.0f / std::max(deltaTime_, 1e-4f)) * 0.05f;

        if (hasProject_) {
            // Asset refresh and script hot reload (edit mode only): only after the folder watcher saw a change.
            double t = gui::GetTime();
            if (engine.State() == PlayState::Edit && prefs_.autoRefresh && t - lastScriptPoll > 0.5) {
                PRISM_PROFILE("Editor.AssetRefresh");
                lastScriptPoll = t;
                PollAssetChanges(t);
                if (pendingAssetChanges_) {
                    pendingAssetChanges_ = false;
                    AssetDatabase::Get().Refresh();
                    if (PrefabSystem::CheckForChanges(engine.GetScene())) engine.MarkSceneDirty();
                }
                if (pendingScriptChanges_ && !engine.ScriptRebuildRunning()) {
                    pendingScriptChanges_ = false;
                    if (engine.ScriptSourcesChanged()) engine.BeginRebuildScriptsAsync();
                }
            }
            if (engine.PollScriptRebuild()) {
                SetStatus(engine.ScriptsOk() ? "Scripts compiled" : "Script compilation failed — see Console", engine.ScriptsOk() ? 0 : 2);
                if (safeMode_ && engine.ScriptsOk()) ExitSafeMode("the scripts compile again");
            }
            // Periodic backup of unsaved scene changes (crash recovery).
            if (engine.State() == PlayState::Edit && engine.SceneDirty() && t - lastBackup_ > 30.0 && !ephemeral_ && !stage_.active) {
                lastBackup_ = t;
                BackupScene();
            }
            // Error Pause: an error or exception logged while playing pauses the game.
            if (engine.State() == PlayState::Playing && prefs_.consoleErrorPause && Log::ErrorCount() != errorPauseSeen_) {
                engine.SetPaused(true);
                SetStatus("Paused: an error was logged (Console > Error Pause)");
            }
            errorPauseSeen_ = Log::ErrorCount();
            // Script changes while playing (Preferences).
            if (engine.State() != PlayState::Edit && t - lastScriptPoll > 0.5 && prefs_.scriptChangesWhilePlaying != 0) {
                lastScriptPoll = t;
                PollAssetChanges(t);
                bool check = pendingScriptChanges_;
                pendingScriptChanges_ = false;
                if (check && engine.ScriptSourcesChanged()) {
                    if (prefs_.scriptChangesWhilePlaying == 1) {
                        SetStatus("Reloading scripts...");
                        bool reloaded = engine.HotReloadScripts();
                        SetStatus(reloaded ? "Scripts reloaded" : "Script compilation failed — the previous code keeps running", reloaded ? 0 : 2);
                    } else {
                        ExitPlay();
                        SetStatus("Play mode stopped: scripts changed");
                    }
                }
            }
            engine.inputEnabled = engine.State() == PlayState::Playing && gameFocused_;
            {
                // Cursor requests of the running game apply only while the Game view has focus.
                bool active = engine.inputEnabled;
                int wantVisible = active ? engine.cursorVisible : 1, wantLock = active ? engine.cursorLock : 0;
                if (gui::IsKeyPressed(gui::KeyEscape, false) && wantLock != 0) { engine.cursorLock = 0; engine.cursorVisible = 1; wantLock = 0; wantVisible = 1; }
                if (wantVisible != appliedCursorVisible_ || wantLock != appliedCursorLock_) {
                    Input::SetCursorState(window_.Handle(), wantVisible != 0, wantLock);
                    appliedCursorVisible_ = wantVisible;
                    appliedCursorLock_ = wantLock;
                }
            }
            {
                PRISM_PROFILE("Engine.Tick");
                engine.Tick(deltaTime_);
                if (engine.State() == PlayState::Edit) engine.EditorUpdate(deltaTime_);   // [ExecuteAlways]
            }
            if (engine.quitRequested) {
                engine.quitRequested = false;
                ExitPlay();
            }
        }

        if (automation_) {
            // Deterministic frame: scripted input only, fixed time step.
            deltaTime_ = 1.0f / 60.0f;
            RunAutomation(frameCounter_);
        }
        gui::SetUIScale(prefs_.uiScale);
        gui::NewFrame(deltaTime_, Vec2((float)window_.Width(), (float)window_.Height()));
        gui::SetWorkInsets(kMenuBarHeight + (hasProject_ && safeMode_ ? kSafeModeBarHeight : 0.0f), hasProject_ ? kStatusBarHeight : 0.0f);
        UIToolkitHost::playMode = hasProject_ && Engine::Get().State() != PlayState::Edit;

        sceneShown_ = gameShown_ = false;   // set by the views drawn below
        if (hasProject_) {
            PRISM_PROFILE("Editor.UI");
            UpdateBackgroundTasks();
            DrawStatusBar();
            UpdateAnimationPreview();
            UpdateParticlePreview();
            BeginDockspace();
            RunMenuActivations();
            DrawMenuBar();
            if (safeMode_) DrawSafeModeBar();
            // Maximize On Play shows only the Game view; Safe Mode only Console, Project and Inspector.
            bool full = !GameMaximized() && !safeMode_;
            if (showHierarchy_ && full) { PRISM_PROFILE("Editor.Hierarchy"); DrawHierarchy(); }
            if (showInspector_ && !GameMaximized()) { PRISM_PROFILE("Editor.Inspector"); DrawInspector(); }
            if (showProject_ && !GameMaximized()) { PRISM_PROFILE("Editor.Project"); DrawProject(); }
            if (showConsole_ && !GameMaximized()) { PRISM_PROFILE("Editor.Console"); DrawConsole(); }
            if (showScene_ && full) { PRISM_PROFILE("Editor.SceneView"); DrawSceneView(); }
            if ((showGame_ || GameMaximized()) && !safeMode_) { PRISM_PROFILE("Editor.GameView"); DrawGameView(); }
            if (showAnimation_ && full) DrawAnimationWindow();
            if (showAnimator_ && full) DrawAnimatorWindow();
            if (showProfiler_) DrawProfiler();
            if (showTestRunner_ || testSession_.Running()) {
                if (showTestRunner_) DrawTestRunner();
                UpdateTests();
            }
            if (showLighting_) DrawLighting();
            if (showSettings_) DrawProjectSettings();
            if (showPrefs_) DrawPreferences();
            if (showBuild_) DrawBuildWindow();
            if (showShortcuts_) DrawShortcutsWindow();
            if (showPhysicsDebugger_) DrawPhysicsDebugger();
            if (showFrameDebugger_) DrawFrameDebugger();
            else if (frameDebugEnabled_) frameDebugEnabled_ = false;
            if (showMemoryProfiler_) DrawMemoryProfiler();
            VcsTick();
            if (showVcs_) DrawVersionControl();
            PackagesTick();
            if (showPackages_) DrawPackageManager();
            if (showNavigation_) DrawNavigationWindow();
            if (graph_.open) DrawShaderGraphWindow();
            if (showTimeline_) DrawTimelineWindow();
            if (showTilePalette_) DrawTilePaletteWindow();
            if (showUitkSamples_) DrawUIToolkitSamples();
            if (showUitkDebugger_) DrawUIToolkitDebugger();
            if (showUIBuilder_) DrawUIBuilder();
            DrawVcsPopups();
            if (showReferences_) DrawReferencesWindow();
            if (showExportPackage_) DrawExportPackage();
            if (showImportPackage_) DrawImportPackage();
            if (showTasks_) DrawBackgroundTasks();
            DrawSearch();
            DrawDialogs();
            { PRISM_PROFILE("Editor.ScriptWindows"); UpdateScriptWindows(); }
            {
                Dock().EndFrame();
                if (Dock().dirty && !gui::IsMouseDown(0)) { Dock().dirty = false; SaveDockTree(); }
            }
            DrawMenuPopups();
            if (hasProject_) DrawContentDrawer();
            if (hasProject_) DrawToasts();
            UIToolkitHost::DrawTooltipLayer(renderer_);   // tooltips and drag labels
            { PRISM_PROFILE("Editor.ScriptGizmos"); UpdateScriptGizmos(); }
            TrackSelectionHistory();
            if (!pendingFocusWindow_.empty()) { FocusWindow(pendingFocusWindow_); pendingFocusWindow_.clear(); }
            CommitUndoIfNeeded();
        } else {
            DrawStartScreen();
        }

        if (hasProject_) {
            PRISM_PROFILE("Render.Views");
            RenderViews();
        }

        const float clear[4] = {0.098f, 0.098f, 0.098f, 1.0f};   // #191919
        renderer_.BeginBackbuffer(clear);
        {
            PRISM_PROFILE("Editor.GuiRender");
            gui::Render(renderer_);
        }

        ++frameCounter_;
        bool finalFrame = autoFrames_ > 0 && frameCounter_ >= autoFrames_;
        if ((finalFrame && !autoScreenshot_.empty()) || !pendingShot_.empty()) {
            std::vector<uint8_t> px;
            int w = 0, h = 0;
            if (renderer_.ReadbackBackbuffer(px, w, h)) {
                SavePng(pendingShot_.empty() ? autoScreenshot_ : pendingShot_, w, h, px.data());
            }
            pendingShot_.clear();
        }
        {
            PRISM_PROFILE("Present");
            // VSync unless an FPS cap or "Unlimited" is set; benchmarks run uncapped unless --paced.
            renderer_.Present((prefs_.frameLimit == 0 || automation_) && (!bench_ || benchPaced_));
        }
        if (!bench_ || benchPaced_) {
            // In the background (another application has focus) the editor only needs to keep up with file changes
            // and background work: edit mode then runs at a low rate instead of drawing every frame. In front but
            // idle (no input for a moment, nothing animating or running) it drops to kIdleFps and wakes up on the
            // next input message.
            HWND fg = GetForegroundWindow();
            bool focused = headless_ || (fg && (fg == window_.Handle() || GetAncestor(fg, GA_ROOTOWNER) == window_.Handle()));   // headless: as if in front
            bool editing = hasProject_ && engine.State() == PlayState::Edit && !automation_;
            if (!focused && editing) frameLimiter_.Wait(kBackgroundFps);
            else if (editing && IsIdle()) IdleWait();
            else LimitFrameRate();
        }
        if (!profilerPaused_ || bench_) {
            Profiler::Get().Add("Frame", deltaTime_ * 1000.0);
            Profiler::Get().NextFrame();
        }
        Input::NewFrame();
        if (bench_) {
            BenchFrame();
            if (bench_->Done()) break;
        }

        if (hasProject_ && frameCounter_ == 3) {
            if (!autoSelect_.empty())
                if (GameObject* go = engine.GetScene().FindByName(autoSelect_)) Select(go->id);
            FocusWindow(autoFocus_);
        }
        if (autoPlay_ && hasProject_ && frameCounter_ == 20) EnterPlay();
        if (finalFrame) break;

        // Closing the window with unsaved changes asks first.
        if (window_.IsClosed() && hasProject_ && engine.SceneDirty() && !exitRequested_ && engine.State() == PlayState::Edit) {
            window_.CancelClose();
            dialog_ = Dialog::UnsavedChanges;
            pendingExit_ = true;
        }
        if (exitRequested_ && window_.IsClosed()) break;
    }
}

void EditorApp::BenchFrame() {
    Engine& engine = Engine::Get();
    if (frameCounter_ == 1) {
        bench_->Set("startupMs", BenchRecorder::ProcessUptimeMs());
        bench_->Set("projectOpenMs", projectOpenMs_);
    }
    bench_->EndFrame();
    if (bench_->FirstMeasuredFrame()) benchGcBefore_ = BenchRecorder::ManagedGcStats();
    if (!bench_->Done()) return;
    const RendererStats& st = renderer_.Stats();
    bench_->Set("renderer", Json::object({{"drawCalls", st.drawCalls}, {"triangles", st.triangles}, {"objects", st.objects}, {"lights", st.lights},
                                          {"culled", st.culled}}));
    bench_->Set("memoryMB", ProcessMemoryMB());
    bench_->Set("gpuMemoryMB", renderer_.GpuMemoryMB());
    if (hasProject_) bench_->Set("objects", engine.GetScene().Objects().size());
    Json result = bench_->Result();
    Json gc = BenchRecorder::ManagedGcStats();
    if (gc.contains("allocated") && benchGcBefore_.contains("allocated")) {
        double n = (double)std::max(result["frames"].get<int>(), 1);
        result["managed"] = Json::object({{"allocatedPerFrame", (double)(gc["allocated"].get<int64_t>() - benchGcBefore_["allocated"].get<int64_t>()) / n},
                                          {"gen0", gc["gen0"].get<int>() - benchGcBefore_["gen0"].get<int>()},
                                          {"gen1", gc["gen1"].get<int>() - benchGcBefore_["gen1"].get<int>()},
                                          {"gen2", gc["gen2"].get<int>() - benchGcBefore_["gen2"].get<int>()}});
    }
    result["app"] = "editor";
    result["playing"] = hasProject_ && engine.State() != PlayState::Edit;
    result["window"] = Json::array({window_.Width(), window_.Height()});
    if (benchPaced_) {   // an unfocused editor throttles itself: say which case was measured
        HWND fg = GetForegroundWindow();
        result["focused"] = headless_ || (fg && (fg == window_.Handle() || GetAncestor(fg, GA_ROOTOWNER) == window_.Handle()));
    }
    result["headless"] = headless_;
    fs::path out = fs::absolute(benchOut_);
    std::error_code ec;
    fs::create_directories(out.parent_path(), ec);
    WriteTextFile(out, result.dump(2));
    Log::Info("Benchmark '{}': {:.2f} ms/frame avg, p95 {:.2f} ms -> {}", result["name"].get<std::string>(), result["frame"].value("avg", 0.0),
              result["frame"].value("p95", 0.0), Narrow(out.wstring()));
}

// Drains the watcher of Assets/ and the package folders into pendingAssetChanges_ / pendingScriptChanges_. Without
// a working watcher, after lost events, and every kFullAssetCheck seconds (scripting defines, folders that cannot be
// watched) everything counts as changed, as with plain polling.
void EditorApp::PollAssetChanges(double t) {
    auto& db = AssetDatabase::Get();
    std::vector<fs::path> dirs{db.AssetsRoot()};
    for (auto& [name, dir] : db.PackageMounts()) dirs.push_back(dir);
    if (dirs != assetWatcher_.Watched()) {
        assetWatcher_.Watch(dirs);
        pendingAssetChanges_ = pendingScriptChanges_ = true;   // changes before the watch started
        lastFullAssetCheck_ = t;
        return;
    }
    std::vector<fs::path> changed;
    bool complete = assetWatcher_.Active() && assetWatcher_.TakeChanges(changed);
    if (!complete || t - lastFullAssetCheck_ > kFullAssetCheck) {
        lastFullAssetCheck_ = t;
        pendingAssetChanges_ = pendingScriptChanges_ = true;
        return;
    }
    for (const fs::path& p : changed) {
        pendingAssetChanges_ = true;
        fs::path ext = p.extension();
        // A folder renamed or deleted (no extension) can move scripts too.
        if (ext == ".cs" || ext == ".asmdef" || ext == ".asmref" || ext.empty()) pendingScriptChanges_ = true;
    }
}

bool EditorApp::IsIdle() {
    double t = gui::GetTime();
    // Anything that changes the picture without input keeps the editor at its full rate.
    bool busy = !tasks_.empty() || particlePreviewId_ != 0 || AnimationPreviewPlaying() || testSession_.Running() ||
                Engine::Get().ScriptRebuildRunning() || window_.IsClosed();
    if (window_.InputCount() != idleInputCount_ || busy) {
        idleInputCount_ = window_.InputCount();
        lastActivity_ = t;
    }
    return t - lastActivity_ > kIdleDelay;
}

void EditorApp::IdleWait() {
    frameLimiter_.Reset();
    double spent = std::chrono::duration<double, std::milli>(std::chrono::steady_clock::now() - lastFrame_).count();
    Window::WaitForMessages(1000.0 / kIdleFps - spent);
}

// FPS lock (Preferences > Frame rate limit).
void EditorApp::LimitFrameRate() {
    frameLimiter_.Wait(automation_ ? 0 : prefs_.frameLimit);
}

// ------------------------------ automation ----------------------------------
void EditorApp::LoadAutomation(const fs::path& file) {
    std::string text;
    if (!ReadTextFile(file, text)) { Log::Error("Cannot read test script"); return; }
    Json j = Json::parse(text, nullptr, true, true);
    if (j.is_discarded() || !j.contains("steps")) { Log::Error("Invalid test script"); return; }
    int frame = 5;
    auto add = [&](int f, const std::string& op, Json arg = Json()) { autoSteps_.push_back({f, op, std::move(arg)}); };
    for (auto& s : j["steps"]) {
        frame += s.value("wait", 2);
        if (s.contains("mouse")) add(frame, "mouse", s["mouse"]);
        if (s.contains("click")) {
            int b = s.value("button", 0);
            add(frame, "mouse", s["click"]);
            add(frame + 1, "down", b);
            add(frame + 2, "up", b);
            frame += 2;
        }
        if (s.contains("drag")) {
            auto d = s["drag"];
            int steps = s.value("steps", 12), b = s.value("button", 0);
            add(frame, "mouse", Json::array({d[0], d[1]}));
            add(frame + 1, "down", b);
            for (int i = 1; i <= steps; ++i) {
                float t = (float)i / steps;
                float x = d[0].get<float>() + (d[2].get<float>() - d[0].get<float>()) * t;
                float y = d[1].get<float>() + (d[3].get<float>() - d[1].get<float>()) * t;
                add(frame + 1 + i, "mouse", Json::array({x, y}));
            }
            add(frame + 2 + steps, "up", b);
            frame += 2 + steps;
        }
        if (s.contains("key")) {
            add(frame, "keydown", s["key"]);
            add(frame + 1, "keyup", s["key"]);
            frame += 1;
        }
        if (s.contains("wheel")) add(frame, "wheel", s["wheel"]);
        if (s.contains("down")) add(frame, "down", s["down"]);
        if (s.contains("up")) add(frame, "up", s["up"]);
        if (s.contains("type")) add(frame, "type", s["type"]);
        if (s.contains("select")) add(frame, "select", s["select"]);
        if (s.contains("command")) add(frame, "command", s["command"]);
        if (s.contains("screenshot")) add(frame, "screenshot", s["screenshot"]);
        if (s.contains("quit")) add(frame, "quit");
    }
    automation_ = true;
    gui::AddFocusEvent(true);
}

void EditorApp::RunAutomation(int frame) {
    gui::IO& io = gui::GetIO();
    static const std::unordered_map<std::string, int> keys = {
        {"Delete", gui::KeyDelete}, {"F2", gui::Function(2)}, {"F", gui::Letter('F')}, {"W", gui::Letter('W')}, {"E", gui::Letter('E')},
        {"R", gui::Letter('R')}, {"Q", gui::Letter('Q')}, {"Enter", gui::KeyEnter}, {"Escape", gui::KeyEscape}};
    for (auto& s : autoSteps_) {
        if (s.frame != frame) continue;
        if (s.op == "mouse") gui::AddMousePosEvent(s.arg[0].get<float>(), s.arg[1].get<float>());
        else if (s.op == "down") gui::AddMouseButtonEvent(s.arg.get<int>(), true);
        else if (s.op == "up") gui::AddMouseButtonEvent(s.arg.get<int>(), false);
        else if (s.op == "wheel") gui::AddMouseWheelEvent(0, s.arg.get<float>());
        else if (s.op == "type") {
            std::wstring w = Widen(s.arg.get<std::string>());
            for (wchar_t ch : w) gui::AddInputCharacter((uint32_t)ch);
        }
        else if (s.op == "keydown" || s.op == "keyup") {
            bool down = s.op == "keydown";
            auto it = keys.find(s.arg.get<std::string>());
            if (it != keys.end()) gui::AddKeyEvent(it->second, down);
            else if (KeyCombo k = KeyCombo::Parse(s.arg.get<std::string>()); !k.Empty()) {
                if (down) {
                    if (k.ctrl) gui::AddKeyEvent(0x11, true);    // VK_CONTROL
                    if (k.shift) gui::AddKeyEvent(0x10, true);   // VK_SHIFT
                    if (k.alt) gui::AddKeyEvent(0x12, true);     // VK_MENU
                    gui::AddKeyEvent(k.key, true);
                } else {
                    gui::AddKeyEvent(k.key, false);
                    gui::AddKeyEvent(0x11, false);
                    gui::AddKeyEvent(0x10, false);
                    gui::AddKeyEvent(0x12, false);
                }
            }
        } else if (s.op == "select") {
            if (GameObject* go = Engine::Get().GetScene().FindByName(s.arg.get<std::string>())) Select(go->id);
        } else if (s.op == "command") {
            std::string c = s.arg.get<std::string>();
            if (c == "play") EnterPlay();
            else if (c == "stop") ExitPlay();
            else if (c == "undo") DoUndo();
            else if (c == "redo") DoRedo();
            else if (c == "save") SaveCurrentScene(false);
            else if (c == "backup") BackupScene();
            else if (c.rfind("select-add:", 0) == 0) {   // adds an object to the selection (Ctrl+click)
                if (GameObject* go = Engine::Get().GetScene().FindByName(c.substr(11))) ToggleSelect(go->id);
            }
            else if (c == "tool-move") tool_ = Tool::Move;
            else if (c == "tool-rotate") tool_ = Tool::Rotate;
            else if (c == "tool-scale") tool_ = Tool::Scale;
            else if (c == "tool-rect") tool_ = Tool::Rect;
            else if (c.rfind("open-scene:", 0) == 0) RequestOpenScene(c.substr(11));
            else if (c.rfind("open-prefab:", 0) == 0) OpenPrefabStage(c.substr(12));
            else if (c == "save-prefab") SavePrefabStage();
            else if (c == "close-prefab") ClosePrefabStage(true);
            else if (c == "back-prefab") ClosePrefabStage(false);
            else if (c.rfind("vcs-mode:", 0) == 0) { vcs_.loaded = true; vcs_.mode = c.substr(9); showVcs_ = true; VcsRefresh(); }
            else if (c.rfind("open-graph:", 0) == 0) OpenShaderGraph(c.substr(11));
            else if (TileTestCommand(c)) {}
            else if (c == "uitk-samples") showUitkSamples_ = true;
            else if (c == "uitk-debugger") showUitkDebugger_ = true;
            else if (UIBuilderTestCommand(c)) {}
            else if (c == "uitk-pick") UIToolkitHost::pickMode = true;
            else if (c == "timeline") showTimeline_ = true;
            else if (c.rfind("timeline-time:", 0) == 0) { showTimeline_ = true; timeline_.time = std::atof(c.c_str() + 14); TimelinePreviewAt(timeline_.time, false); }
            else if (c.rfind("timeline-select:", 0) == 0) {   // timeline-select:<track index> <clip index>
                std::sscanf(c.c_str() + 16, "%d %d", &timeline_.selTrack, &timeline_.selClip);
                timeline_.selMarker = -1;
            }
            else if (c == "timeline-stop") StopTimelinePreview();
            else if (c.rfind("create-graph:", 0) == 0) selectedAsset_ = CreateShaderGraphAsset(currentFolder_, c.substr(13) == "sub", c.substr(13) == "unlit" ? "Unlit" : "Lit");
            else if (c.rfind("graph-add:", 0) == 0 && graph_.open) {   // graph-add:<type>|x y  (selects the new node)
                std::string a = c.substr(10);
                size_t bar = a.find('|');
                float x = 0, y = 0;
                if (bar != std::string::npos) std::sscanf(a.c_str() + bar + 1, "%f %f", &x, &y);
                graph_.selected = graph_.graph.AddNode(a.substr(0, bar), x, y);
                GraphCommit();
            }
            else if (c.rfind("graph-connect:", 0) == 0 && graph_.open) {   // graph-connect:from port to port
                int a = 0, b = 0, cc = 0, d = 0;
                if (std::sscanf(c.c_str() + 14, "%d %d %d %d", &a, &b, &cc, &d) == 4 && graph_.graph.Connect(a, b, cc, d)) GraphCommit();
            }
            else if (c.rfind("graph-preview:", 0) == 0 && graph_.open) graph_.previewNode = std::atoi(c.c_str() + 14);
            else if (c == "graph-save") SaveShaderGraph();
            else if (c.rfind("create-shader:", 0) == 0) selectedAsset_ = CreateShaderAsset(currentFolder_, std::atoi(c.substr(14).c_str()));
            else if (c.rfind("material-shader:", 0) == 0) {   // material-shader:<material path>|<shader path>
                std::string a = c.substr(16);
                size_t bar = a.find('|');
                auto& db = AssetDatabase::Get();
                std::string mref = db.RefFromPath(a.substr(0, bar)), sref = db.RefFromPath(a.substr(bar + 1));
                if (auto mat = db.LoadMaterial(mref)) { Material m = *mat; m.shader = sref; db.SaveMaterial(mref, m); }
            }
            else if (c == "nav-bake") {
                showNavigation_ = true;
                for (NavMeshSurface* s : Engine::Get().GetScene().FindAll<NavMeshSurface>()) BakeNavSurface(*s);
            }
            else if (c.rfind("nav-destination:", 0) == 0) {   // nav-destination:<agent object>|x y z
                std::string a = c.substr(16);
                size_t bar = a.find('|');
                float p[3] = {0, 0, 0};
                if (bar != std::string::npos && std::sscanf(a.c_str() + bar + 1, "%f %f %f", &p[0], &p[1], &p[2]) == 3)
                    if (GameObject* go = Engine::Get().GetScene().FindByName(a.substr(0, bar)))
                        if (auto* ag = go->GetComponent<NavMeshAgent>())
                            Engine::Get().Navigation().SetDestination(Engine::Get().GetScene(), *ag, {p[0], p[1], p[2]}, Engine::Get().Settings());
            }
            else if (c.rfind("pkg-add:", 0) == 0) {   // pkg-add:<name>=<spec>
                std::string a = c.substr(8);
                size_t eq = a.find('=');
                if (eq != std::string::npos) { PackageManager::Get().AddDependency(a.substr(0, eq), a.substr(eq + 1)); PackagesResolveAsync(); }
            }
            else if (c.rfind("pkg-remove:", 0) == 0) { PackageManager::Get().RemoveDependency(c.substr(11)); PackagesResolveAsync(); }
            else if (c.rfind("pkg-select:", 0) == 0) { showPackages_ = true; pkg_.selected = c.substr(11); }
            else if (c.rfind("pkg-filter:", 0) == 0) { showPackages_ = true; pkg_.filter = std::atoi(c.substr(11).c_str()); }
            else if (c == "vcs-init") VcsRun("Init", [](VcsProvider& p, const fs::path& r) { return p.Init(r); });
            else if (c == "vcs-refresh") VcsRefresh();
            else if (c.rfind("vcs-revert-request:", 0) == 0) VcsRequestRevert({c.substr(19)});   // opens the confirmation only
            else if (c.rfind("slice-dialog:", 0) == 0) {   // opens the Slice Sprite Sheet dialog (UI Toolkit version)
                tiles_.slicePath = c.substr(13);
                tiles_.sliceCols = tiles_.sliceRows = 4;
                tiles_.sliceOpen = true;
                showTilePalette_ = true;
            }
            else if (c == "vcs-select-all") { vcs_.selected.clear(); for (auto& f : vcs_.files) vcs_.selected.push_back(f.path); }
            else if (c.rfind("vcs-diff:", 0) == 0) {
                vcs_.diffPath = c.substr(9);
                if (VcsProvider* p = VcsActive()) vcs_.diff = p->Diff(AssetDatabase::Get().ProjectRoot(), vcs_.diffPath).output;
            }
            else if (c.rfind("vcs-commit:", 0) == 0) {   // commits every changed file
                std::vector<std::string> all;
                for (auto& f : vcs_.files) all.push_back(f.path);
                std::string msg = c.substr(11);
                VcsRun("Commit", [all, msg](VcsProvider& p, const fs::path& r) { return p.Commit(r, all, msg); });
            }
            else if (c.rfind("make-variant:", 0) == 0) {   // make-variant:<prefab asset path>
                std::string out;
                PrefabSystem::CreateVariant(AssetDatabase::Get().RefFromPath(c.substr(13)), out);
            }
            else if (c == "make-prefab") {   // saves the selection as a prefab in the current Project folder
                std::string path;
                if (GameObject* go = Engine::Get().GetScene().Find(selected_))
                    if (PrefabSystem::CreateAsset(Engine::Get().GetScene(), *go, currentFolder_, path)) MarkChanged("Create Prefab");
            }
            else if (c.rfind("find-refs:", 0) == 0) ShowAssetReferences(c.substr(10), false);
            else if (c.rfind("find-scene-refs:", 0) == 0) ShowAssetReferences(c.substr(16), true);
            else if (c.rfind("deps:", 0) == 0) ShowAssetDependencies(c.substr(5));
            else if (c.rfind("export-package:", 0) == 0) OpenExportPackage({c.substr(15)});
            else if (c.rfind("focus:", 0) == 0) pendingFocusWindow_ = c.substr(6);
            else if (c.rfind("component:", 0) == 0) {   // component:<object>|<Type>|<json properties>
                std::string rest = c.substr(10);
                size_t a = rest.find('|'), b = a == std::string::npos ? a : rest.find('|', a + 1);
                if (b != std::string::npos) {
                    if (GameObject* go = Engine::Get().GetScene().FindByName(rest.substr(0, a))) {
                        std::string type = rest.substr(a + 1, b - a - 1);
                        Component* comp = go->FindComponent(type);
                        if (!comp) comp = go->AddComponent(type);
                        Json props = Json::parse(rest.substr(b + 1), nullptr, false);
                        if (props.is_object())   // asset references may be given as project paths
                            for (auto& [pk, pv] : props.items())
                                if (pv.is_string() && pv.get<std::string>().rfind("Assets/", 0) == 0)
                                    if (std::string ref = AssetDatabase::Get().RefFromPath(pv.get<std::string>()); !ref.empty()) pv = ref;
                        if (comp && props.is_object()) { JsonReader r(props); comp->Describe(r); MarkChanged("Automation"); }
                    }
                }
            }
            else if (c.rfind("overlay:", 0) == 0) {   // overlay:<id>|<dock 0-4>
                std::string rest = c.substr(8);
                size_t bar = rest.find('|');
                EnsureOverlays();
                for (auto& o : overlays_)
                    if (o.id == rest.substr(0, bar)) { o.visible = true; if (bar != std::string::npos) o.dock = std::atoi(rest.c_str() + bar + 1); }
            }
            else if (c == "memory-capture") { showMemoryProfiler_ = true; CaptureMemorySnapshot(); }
            else if (c == "frame-debug") { showFrameDebugger_ = true; frameDebugEnabled_ = true; frameDebugSelected_ = -1; showGame_ = true; pendingFocusWindow_ = "Game"; }
            else if (c.rfind("frame-event:", 0) == 0) frameDebugSelected_ = std::atoi(c.c_str() + 12);
            else if (c == "physics-debug") { showPhysicsDebugger_ = true; physDebug_.colliders = physDebug_.contacts = true; }
            else if (c.rfind("draw-mode:", 0) == 0) drawMode_ = std::atoi(c.c_str() + 10);
            else if (c == "tool-transform") tool_ = Tool::Transform;
            else if (c.rfind("tool:", 0) == 0) SetCustomTool(c.substr(5));
            else if (c == "snap-menu") snapMenuRequest_ = true;
            else if (AnimationAutomation(c)) {}
            else if (c == "test-runner") showTestRunner_ = true;
            else if (c.rfind("select-asset:", 0) == 0) { selectedAsset_ = c.substr(13); selected_ = 0; extraSelection_.clear(); }
            else if (c.rfind("menu:", 0) == 0) pendingMenu_.push_back({c.substr(5), 0});   // a [MenuItem] by path
            else if (c.rfind("project-create:", 0) == 0) {   // an item of the Project "+ Create" menu, e.g. "2D/Rule Tile"
                std::function<void()> build = [this] { DrawProjectCreateItems(); };
                std::vector<int> chosen;
                auto items = menu::Record(build, [&chosen](const std::vector<int>& path) { chosen = path; });
                std::string rest = c.substr(15);
                const std::vector<uitk::MenuItem>* list = &items;
                while (list) {
                    size_t slash = rest.find('/');
                    std::string head = rest.substr(0, slash);
                    const uitk::MenuItem* hit = nullptr;
                    for (auto& it : *list) if (it.text == head) hit = &it;
                    if (!hit) break;
                    if (slash == std::string::npos) { if (hit->action) hit->action(); break; }
                    rest = rest.substr(slash + 1);
                    list = &hit->children;
                }
                if (!chosen.empty()) menu::Activate(build, chosen);
            }
            else if (c.rfind("layout:", 0) == 0) ApplyLayout(c.substr(7));
            else if (c.rfind("save-layout:", 0) == 0) SaveLayout(c.substr(12));
            else if (c == "shortcuts") showShortcuts_ = true;
            else if (c == "prefs") showPrefs_ = true;
            else if (c == "safe-mode") { dialog_ = Dialog::None; EnterSafeMode(); }
            else if (c.rfind("game-size:", 0) == 0) {
                for (int i = 0; i < (int)gameSizes_.size(); ++i) if (gameSizes_[(size_t)i].name == c.substr(10)) gameSizeIndex_ = i;
            }
            else if (c == "game-stats") showStats_ = true;
            else if (c == "maximize-on-play") maximizeOnPlay_ = true;
            else if (c.rfind("append-file:", 0) == 0) {   // append-file:<project-relative path>|<text> (edits a script)
                std::string rest = c.substr(12);
                size_t bar = rest.find('|');
                if (bar != std::string::npos) {
                    std::string text;
                    fs::path f = projectRoot_ / fs::path(Widen(rest.substr(0, bar)));
                    ReadTextFile(f, text);
                    WriteTextFile(f, text + rest.substr(bar + 1));
                }
            }
            else if (c.rfind("search:", 0) == 0) { OpenSearch(); searchText_ = c.substr(7); }
            else if (c.rfind("bind:", 0) == 0) {   // bind:<command id>=<keys>
                std::string rest = c.substr(5);
                size_t eq = rest.rfind('=');
                if (eq != std::string::npos) SetBinding(rest.substr(0, eq), KeyCombo::Parse(rest.substr(eq + 1)));
            }
            else if (c.rfind("shortcut-profile:", 0) == 0) LoadShortcutProfile(c.substr(17));
            else if (c == "crash-for-test") { volatile int* p = nullptr; *p = 1; }   // exercises the crash handler
            else if (c == "run-edit-tests") { showTestRunner_ = true; testTab_ = 0; RefreshTestList(); StartTests({}); }
            else if (c == "run-play-tests") { showTestRunner_ = true; testTab_ = 1; RefreshTestList(); StartTests({}); }
            else if (c == "dump-camera") {
                Log::Info("[camera] yaw={:.1f} pitch={:.1f} ortho={} 2d={}", cam_.yaw, cam_.pitch, cam_.ortho, cam_.mode2D);
            }
            else if (c == "dump") {
                Scene& sc = Engine::Get().GetScene();
                for (GameObject* go : sc.Objects()) {
                    Vec3 p = go->transform->localPosition, e = go->transform->localRotation.ToEuler(), s2 = go->transform->localScale;
                    Log::Info("[dump] {} pos({:.2f},{:.2f},{:.2f}) rot({:.1f},{:.1f},{:.1f}) scale({:.2f},{:.2f},{:.2f})", go->name, p.x, p.y, p.z,
                              e.x, e.y, e.z, s2.x, s2.y, s2.z);
                }
                Log::Info("[dump] selected={} extra={} hidden={} dirty={} objects={}", selected_, extraSelection_.size(), sceneHidden_.size(),
                          Engine::Get().SceneDirty(), sc.Objects().size());
                Log::Info("[dump] gizmo hoverKind={} hoverAxis={} mouse=({:.0f},{:.0f}) img=({:.0f},{:.0f})", gizmo_.hoverKind, gizmo_.hoverAxis,
                          gui::GetIO().MousePos.x, gui::GetIO().MousePos.y, sceneImageMin_.x, sceneImageMin_.y);
            }
        } else if (s.op == "screenshot") {
            pendingShot_ = fs::path(Widen(s.arg.get<std::string>()));
        } else if (s.op == "quit") {
            exitRequested_ = true;
            autoFrames_ = frameCounter_ + 1;
        }
    }
}

// ------------------------------- selection history --------------------------
// Selection is written in many places, so changes are found by comparing it with the last frame's.
void EditorApp::TrackSelectionHistory() {
    SelectionSnapshot now{selected_, extraSelection_, selectedAsset_};
    if (now == selectionNow_) return;
    if (!selectionNavigating_ && !selectionNow_.Empty()) {
        selectionBack_.push_back(selectionNow_);
        if (selectionBack_.size() > 50) selectionBack_.erase(selectionBack_.begin());
        selectionForward_.clear();
    }
    selectionNavigating_ = false;
    selectionNow_ = std::move(now);
}

// Goes back (or forward) to the nearest recorded selection that still exists (deleted objects are skipped).
void EditorApp::SelectionStep(bool back) {
    auto& from = back ? selectionBack_ : selectionForward_;
    auto& to = back ? selectionForward_ : selectionBack_;
    Scene& scene = Engine::Get().GetScene();
    while (!from.empty()) {
        SelectionSnapshot s = std::move(from.back());
        from.pop_back();
        if (s.object && !scene.Find(s.object)) s.object = 0;
        std::erase_if(s.extra, [&](ObjectId id) { return !scene.Find(id); });
        if (!s.asset.empty() && !AssetDatabase::Get().FindByPath(s.asset)) s.asset.clear();
        if (s.object == 0 && !s.extra.empty()) { s.object = s.extra.back(); s.extra.pop_back(); }
        if (s.Empty() || s == selectionNow_) continue;
        if (!selectionNow_.Empty()) to.push_back(selectionNow_);
        selected_ = s.object;
        extraSelection_ = s.extra;
        selectedAsset_ = s.asset;
        selectionNow_ = s;
        selectionNavigating_ = true;
        return;
    }
}

// ------------------------------- helpers -----------------------------------
void EditorApp::MarkChanged(const char* label) {
    Engine& e = Engine::Get();
    if (e.State() == PlayState::Edit) e.MarkSceneDirty();
    changedThisFrame_ = true;
    changeLabel_ = label;
    hierarchyDirty_ = true;
}

void EditorApp::CommitUndoIfNeeded() {
    Engine& e = Engine::Get();
    if (changedThisFrame_) {
        pendingCommit_ = true;
        changedThisFrame_ = false;
    }
    if (pendingCommit_ && e.State() == PlayState::Edit && !gui::IsMouseDown(0) && !gui::IsAnyItemActive()) {
        undo_.Commit(SceneSerializer::Save(e.GetScene()), changeLabel_);
        pendingCommit_ = false;
        if (stage_.active && stage_.autoSave && e.SceneDirty()) SavePrefabStage();
    } else if (e.State() != PlayState::Edit) {
        pendingCommit_ = false;
    }
}

void EditorApp::DoUndo() {
    Engine& e = Engine::Get();
    if (e.State() != PlayState::Edit) return;
    if (const Json* s = undo_.Undo()) {
        SceneSerializer::Load(e.GetScene(), *s);
        if (!e.GetScene().Find(selected_)) selected_ = 0;
        e.MarkSceneDirty();
    }
}

void EditorApp::DoRedo() {
    Engine& e = Engine::Get();
    if (e.State() != PlayState::Edit) return;
    if (const Json* s = undo_.Redo()) {
        SceneSerializer::Load(e.GetScene(), *s);
        if (!e.GetScene().Find(selected_)) selected_ = 0;
        e.MarkSceneDirty();
    }
}

GameObject* EditorApp::CreateObject(const std::string& name, const char* meshName) {
    Scene& scene = Engine::Get().GetScene();
    GameObject* parent = SelectedObject();
    GameObject* go = scene.Create(name);
    (void)parent;
    if (meshName) {
        auto* mr = static_cast<MeshRenderer*>(go->AddComponent("MeshRenderer"));
        mr->mesh = std::string("builtin:") + meshName;
        AddPrimitiveCollider(*go, meshName);
        if (std::string(meshName) == "Plane") go->transform->localPosition = {0, 0, 0};
        else if (std::string(meshName) == "Capsule" || std::string(meshName) == "Cylinder") go->transform->localPosition = {0, 1, 0};
        else go->transform->localPosition = {0, 0.5f, 0};
    }
    Select(go->id);
    MarkChanged("Create Object");
    return go;
}

// Edit mode: particle systems of the selected object (and its children) run so they can be tuned in the Scene view.
void EditorApp::UpdateParticlePreview() {
    Engine& e = Engine::Get();
    Scene& scene = e.GetScene();
    if (e.State() != PlayState::Edit) { particlePreviewId_ = 0; return; }
    std::vector<ParticleSystem*> systems;
    std::function<void(Transform&)> collect = [&](Transform& t) {
        if (auto* ps = t.gameObject->GetComponent<ParticleSystem>()) systems.push_back(ps);
        for (Transform* c : t.Children()) collect(*c);
    };
    GameObject* sel = SelectedObject();
    if (sel) collect(*sel->transform);
    ObjectId id = sel ? sel->id : 0;
    if (id != particlePreviewId_) {
        // Selection changed: silence systems that were previewed, start the new ones.
        for (ParticleSystem* ps : scene.FindAll<ParticleSystem>()) ps->Stop(true);
        for (ParticleSystem* ps : systems) if (ps->playOnAwake) ps->Play();
        particlePreviewId_ = id;
    }
    auto wind = WindZone::Collect(scene);
    for (ParticleSystem* ps : systems) ps->Simulate(deltaTime_, e.Physics().gravity, &wind);
}

void EditorApp::DuplicateSelection() {
    auto objs = SelectedObjects();
    if (objs.empty()) return;
    std::vector<ObjectId> created;
    for (GameObject* g : objs)
        if (GameObject* c = DuplicateObject(*g)) created.push_back(c->id);
    if (created.empty()) return;
    selected_ = created.front();
    extraSelection_.assign(created.begin() + 1, created.end());
}

GameObject* EditorApp::DuplicateObject(GameObject& go) {
    Scene& scene = Engine::Get().GetScene();
    Json doc = SceneSerializer::SaveSubtree(go);
    Transform* parent = go.transform->Parent();
    auto roots = SceneSerializer::Instantiate(scene, doc, parent);
    if (roots.empty()) return nullptr;
    GameObject* clone = roots[0];
    if (!go.prefabRoot) {
        // A copy of a part of a prefab instance is just a set of new objects.
        std::vector<Transform*> stack{clone->transform};
        while (!stack.empty()) {
            Transform* t = stack.back();
            stack.pop_back();
            GameObject* g = t->gameObject;
            g->prefabAsset.clear();
            g->prefabSource = 0;
            g->prefabRoot = false;
            g->prefabOverrides.clear();
            g->prefabRemoved.clear();
            for (Transform* c : t->Children()) stack.push_back(c);
        }
    }
    if (!parent) {
        clone->transform->localPosition = go.transform->localPosition;
        clone->transform->localRotation = go.transform->localRotation;
        clone->transform->localScale = go.transform->localScale;
        clone->transform->MarkDirty();
    }
    // Place right below the original.
    clone->transform->SetParent(parent, false, go.transform->SiblingIndex() + 1);
    Select(clone->id);
    MarkChanged("Duplicate");
    return clone;
}

GameObject* EditorApp::InstantiatePrefabAsset(const std::string& path, Transform* parent) {
    const AssetRecord* r = AssetDatabase::Get().FindByPath(path);
    if (r && r->type == AssetType::Custom) {
        // Custom-imported asset: an object with its main mesh and first material.
        auto& db = AssetDatabase::Get();
        std::string g = r->guid.ToString();
        Json m = db.ImportManifest(g);
        std::string mesh, material;
        if (m.is_object())
            for (auto& o : m.value("objects", Json::array())) {
                std::string kind = o.value("kind", std::string()), id = o.value("id", std::string());
                if (kind == "mesh" && (mesh.empty() || id == m.value("main", std::string()))) mesh = g + "#" + id;
                if (kind == "material" && material.empty()) material = g + "#" + id;
            }
        if (mesh.empty()) { SetStatus(path + " has no mesh to place in the scene"); return nullptr; }
        GameObject* go = Engine::Get().GetScene().Create(Narrow(fs::path(Widen(path)).stem().wstring()), parent);
        auto* mr = static_cast<MeshRenderer*>(go->AddComponent("MeshRenderer"));
        mr->mesh = mesh;
        mr->material = material.empty() ? std::string("builtin:Default") : material;
        Select(go->id);
        MarkChanged("Instantiate");
        return go;
    }
    if (!r || (r->type != AssetType::Prefab && r->type != AssetType::Model)) return nullptr;
    GameObject* root = r->type == AssetType::Model
                           ? InstantiateModel(Engine::Get().GetScene(), r->guid.ToString(), parent)
                           : PrefabSystem::Instantiate(Engine::Get().GetScene(), r->guid.ToString(), parent);
    if (!root) {
        SetStatus("Could not instantiate " + path);
        return nullptr;
    }
    Select(root->id);
    MarkChanged("Instantiate Prefab");
    return root;
}

void EditorApp::ToggleSelect(ObjectId id) {
    if (id == 0) return;
    selectedAsset_.clear();
    if (id == selected_) {
        // Promote another selected object (or clear).
        if (!extraSelection_.empty()) { selected_ = extraSelection_.back(); extraSelection_.pop_back(); }
        else selected_ = 0;
        return;
    }
    auto it = std::find(extraSelection_.begin(), extraSelection_.end(), id);
    if (it != extraSelection_.end()) { extraSelection_.erase(it); return; }
    if (selected_ == 0) { selected_ = id; return; }
    extraSelection_.push_back(id);
}

void EditorApp::RangeSelect(ObjectId id) {
    if (selected_ == 0 || hierarchyOrderPrev_.empty()) { Select(id); return; }
    auto a = std::find(hierarchyOrderPrev_.begin(), hierarchyOrderPrev_.end(), selected_);
    auto b = std::find(hierarchyOrderPrev_.begin(), hierarchyOrderPrev_.end(), id);
    if (a == hierarchyOrderPrev_.end() || b == hierarchyOrderPrev_.end()) { Select(id); return; }
    if (a > b) std::swap(a, b);
    ObjectId primary = selected_;
    extraSelection_.clear();
    for (auto it = a; it <= b; ++it)
        if (*it != primary) extraSelection_.push_back(*it);
}

std::vector<GameObject*> EditorApp::SelectedObjects() {
    Scene& scene = Engine::Get().GetScene();
    std::vector<GameObject*> all;
    if (GameObject* p = SelectedObject()) all.push_back(p);
    for (ObjectId id : extraSelection_)
        if (GameObject* g = scene.Find(id)) all.push_back(g);
    // Drop objects whose ancestor is selected as well (they move / delete with it).
    std::vector<GameObject*> out;
    for (GameObject* g : all) {
        bool covered = false;
        for (Transform* t = g->transform->Parent(); t && !covered; t = t->Parent())
            for (GameObject* o : all)
                if (o == t->gameObject) { covered = true; break; }
        if (!covered) out.push_back(g);
    }
    return out;
}

void EditorApp::DeleteSelected() {
    auto objs = SelectedObjects();
    if (objs.empty()) return;
    Scene& scene = Engine::Get().GetScene();
    std::vector<ObjectId> ids;
    for (GameObject* g : objs) ids.push_back(g->id);
    for (ObjectId id : ids)
        if (GameObject* g = scene.Find(id)) scene.DestroyImmediate(g);
    selected_ = 0;
    extraSelection_.clear();
    MarkChanged("Delete Object");
}

void EditorApp::FocusSelection() {
    GameObject* go = SelectedObject();
    if (!go) return;
    AABB b;
    Vec3 center = go->transform->Position();
    float radius = 1.0f;
    if (GetHierarchyBounds(*go, b)) {
        center = b.Center();
        radius = std::max(Length(b.Extents()), 0.5f);
    }
    float dist = radius / std::tan(cam_.fov * 0.5f * kDeg2Rad) * 1.2f;
    cam_.LookAround(center, std::max(dist, 1.5f));
}

void EditorApp::NewSceneWithDefaults() {
    Engine& e = Engine::Get();
    e.NewScene("Untitled");
    GameObject* cam = e.GetScene().Create("Main Camera");
    cam->tag = "MainCamera";
    cam->transform->localPosition = {0, 1.5f, -6};
    cam->AddComponent("Camera");
    GameObject* sun = e.GetScene().Create("Directional Light");
    sun->transform->localRotation = Quat::Euler({50, -30, 0});
    sun->AddComponent("Light");
    selected_ = 0;
    undo_.Reset(SceneSerializer::Save(e.GetScene()));
    e.ClearSceneDirty();
}

void EditorApp::SaveCurrentScene(bool saveAs) {
    Engine& e = Engine::Get();
    StopTimelinePreview();   // never save the previewed state
    if (stage_.active && !saveAs) { SavePrefabStage(); return; }
    if (e.State() != PlayState::Edit) { SetStatus("Stop Play Mode before saving"); return; }
    StopAnimationPreview();   // never persist a posed animation preview
    std::string path = e.GetScene().path;
    if (path.empty() || saveAs) {
        std::string base = e.GetScene().name.empty() ? "Untitled" : e.GetScene().name;
        path = AssetDatabase::Get().UniquePath("Assets/Scenes", base, ".scene");
        if (saveAs && !e.GetScene().path.empty()) path = AssetDatabase::Get().UniquePath("Assets/Scenes", base + " Copy", ".scene");
    }
    if (e.SaveScene(path)) {
        SetStatus("Saved " + path);
        ClearSceneBackup();
    }
}

void EditorApp::BackupScene() {
    Engine& e = Engine::Get();
    Json doc = Json::object({{"path", e.GetScene().path}, {"name", e.GetScene().name},
                             {"time", (int64_t)std::time(nullptr)}, {"scene", SceneSerializer::Save(e.GetScene())}});
    std::error_code ec;
    fs::create_directories(RecoveryFile().parent_path(), ec);
    WriteTextFile(RecoveryFile(), doc.dump());
}

void EditorApp::ClearSceneBackup() {
    std::error_code ec;
    fs::remove(RecoveryFile(), ec);
}

void EditorApp::OfferSceneRecovery() {
    std::string text;
    if (!ReadTextFile(RecoveryFile(), text)) return;
    Json doc = Json::parse(text, nullptr, false);
    ClearSceneBackup();
    if (!doc.is_object() || !doc.contains("scene") || !window_.Handle()) return;
    std::time_t t = (std::time_t)doc.value("time", (int64_t)0);
    std::tm tm{};
    localtime_s(&tm, &t);
    char when[64];
    std::strftime(when, sizeof(when), "%Y-%m-%d %H:%M", &tm);
    std::string name = doc.value("path", std::string());
    if (name.empty()) name = doc.value("name", std::string("Untitled"));
    std::string msg = "Prism Editor did not close properly last time.\n\nRecover the unsaved changes to scene '" + name +
                      "' (backed up " + when + ")?";
    if (MessageBoxW(window_.Handle(), Widen(msg).c_str(), L"Recover scene", MB_YESNO | MB_ICONQUESTION) != IDYES) return;
    Engine& e = Engine::Get();
    if (SceneSerializer::Load(e.GetScene(), doc["scene"])) {
        e.GetScene().path = doc.value("path", std::string());
        e.MarkSceneDirty();
        undo_.Reset(SceneSerializer::Save(e.GetScene()));
        SetStatus("Recovered unsaved changes to " + name);
    }
}

void EditorApp::ShowPendingCrashReports() {
    fs::path dir = UserDataDir() / "Crashes";
    auto reports = PendingCrashReports(dir);
    if (reports.empty() || ephemeral_) return;
    const CrashReport& r = reports.back();
    std::string msg = "Prism Editor closed unexpectedly.\n\n" + r.summary + "\nThe report (crash.txt and crash.dmp) was saved to:\n" +
                      Narrow(r.folder.wstring()) + "\n\nNothing was sent anywhere. Open the folder?";
    if (MessageBoxW(window_.Handle(), Widen(msg).c_str(), L"Crash report", MB_YESNO | MB_ICONWARNING) == IDYES)
        ShellExecuteW(nullptr, L"open", r.folder.c_str(), nullptr, nullptr, SW_SHOWNORMAL);
    AcknowledgeCrashReports(dir);
}

void EditorApp::RequestOpenScene(const std::string& path) {
    Engine& e = Engine::Get();
    if (e.State() != PlayState::Edit) { SetStatus("Stop Play Mode before opening another scene"); return; }
    if (stage_.active && !ClosePrefabStage(false)) return;
    StopTimelinePreview();
    if (e.SceneDirty()) {
        pendingOpenScene_ = path;
        dialog_ = Dialog::UnsavedChanges;
        return;
    }
    if (e.OpenScene(path)) {
        selected_ = 0;
        undo_.Reset(SceneSerializer::Save(e.GetScene()));
    }
}

void EditorApp::EnterPlay() {
    Engine& e = Engine::Get();
    if (e.State() != PlayState::Edit) return;
    if (stage_.active) { SetStatus("Leave Prefab Mode to enter Play Mode"); return; }
    StopTimelinePreview();
    StopAnimationPreview();
    if (prefs_.consoleClearOnPlay) Log::Clear();
    if (e.EnterPlay()) {
        FocusWindow("Game");
        SetStatus("Play Mode");
    } else {
        SetStatus("Cannot enter Play Mode — check the Console");
    }
}

void EditorApp::ExitPlay() {
    Engine& e = Engine::Get();
    if (e.State() == PlayState::Edit) return;
    e.ExitPlay();
    if (!e.GetScene().Find(selected_)) selected_ = 0;
    undo_.Reset(SceneSerializer::Save(e.GetScene()));
    pendingCommit_ = false;
}


void EditorApp::FocusWindow(const std::string& name) {
    Dock().Focus(name);
}

void EditorApp::BeginDockspace() {
    const gui::Viewport* vp = gui::GetMainViewport();
    EnsureDockTree();
    Dock().BeginFrame(renderer_, vp->WorkPos, vp->WorkSize);
}

// --------------------------------- menu --------------------------------------
void EditorApp::DrawMenuBar() {
    if (hasProject_) DispatchShortcuts();   // Edit > Shortcuts... (profiles, contexts, conflicts)
    const gui::Viewport* vp = gui::GetMainViewport();
    gui::SetNextWindowPos(vp->Pos);
    gui::SetNextWindowSize(Vec2(vp->Size.x, kMenuBarHeight));
    gui::Begin("##MainMenuBar", gui::WindowNoBringToFrontOnFocus);
    menuBarOrigin_ = vp->Pos;
    ToolkitWindow("Title Bar", [this](UITKForm& f) { BuildTitleBarUI(f); }, nullptr, kMenuBarHeight, vp->Size.x);
    gui::End();
}

// The main menus (File, Edit, GameObject, Assets, Window, script menus, Help) in menu-adapter calls.
void EditorApp::BuildMainMenus() {
    Engine& e = Engine::Get();
    bool editing = e.State() == PlayState::Edit;
    if (menu::BeginMenu("File")) {
        if (menu::MenuItem("New Scene", ShortcutText("File/New Scene"), false, editing)) {
            if (e.SceneDirty()) { pendingOpenScene_ = "<new>"; dialog_ = Dialog::UnsavedChanges; }
            else NewSceneWithDefaults();
        }
        if (menu::BeginMenu("Open Scene", editing)) {
            for (auto& r : AssetDatabase::Get().All())
                if (r.type == AssetType::Scene && menu::MenuItem(r.path.c_str())) RequestOpenScene(r.path);
            menu::EndMenu();
        }
        if (menu::MenuItem("Save", ShortcutText("File/Save"), false, editing)) SaveCurrentScene(false);
        if (menu::MenuItem("Save As...", ShortcutText("File/Save As..."), false, editing)) SaveCurrentScene(true);
        menu::Separator();
        if (menu::MenuItem("Open Project...")) {
            if (auto p = PickFolder(window_.Handle(), L"Open Prism project folder")) {
                if (IsProjectDirectory(*p)) RelaunchWithProject(*p);
                else SetStatus("Not a Prism project (ProjectSettings/ProjectSettings.json missing)");
            }
        }
        if (menu::MenuItem("New Project...")) {
            dialog_ = Dialog::NewProject;
            std::snprintf(nameBuf_, sizeof(nameBuf_), "My Project");
            std::string dir = Narrow(DefaultProjectsDir().wstring());
            std::snprintf(pathBuf_, sizeof(pathBuf_), "%s", dir.c_str());
        }
        menu::Separator();
        if (menu::MenuItem("Build Settings...", ShortcutText("File/Build Settings..."))) showBuild_ = true;
        if (menu::MenuItem("Build And Run", ShortcutText("File/Build And Run"), false, editing)) BuildAndRun();
        DrawScriptMenuItems("File/");
        menu::Separator();
        if (menu::MenuItem("Exit", "Alt+F4")) window_.RequestClose();
        menu::EndMenu();
    }
    if (menu::BeginMenu("Edit")) {
        std::string undoLabel = undo_.CanUndo() ? "Undo " + undo_.UndoLabel() : "Undo";
        if (menu::MenuItem(undoLabel.c_str(), ShortcutText("Edit/Undo"), false, editing && undo_.CanUndo())) DoUndo();
        if (menu::MenuItem("Redo", ShortcutText("Edit/Redo"), false, editing && undo_.CanRedo())) DoRedo();
        menu::Separator();
        if (menu::MenuItem("Duplicate", ShortcutText("Edit/Duplicate"), false, SelectedObject() != nullptr)) DuplicateSelection();
        if (menu::MenuItem("Delete", ShortcutText("Edit/Delete"), false, SelectedObject() != nullptr)) DeleteSelected();
        menu::Separator();
        if (menu::MenuItem("Frame Selected", ShortcutText("Scene View/Frame Selected"), false, SelectedObject() != nullptr)) FocusSelection();
        if (menu::MenuItem("Search...", ShortcutText("Edit/Search..."))) OpenSearch();
        menu::Separator();
        if (menu::MenuItem("Play", ShortcutText("Edit/Play"), !editing)) RunCommand("Edit/Play");
        if (menu::MenuItem("Pause", ShortcutText("Edit/Pause"), e.State() == PlayState::Paused, !editing)) RunCommand("Edit/Pause");
        if (menu::MenuItem("Step", ShortcutText("Edit/Step"), false, !editing)) RunCommand("Edit/Step");
        menu::Separator();
        if (menu::MenuItem("Project Settings...")) showSettings_ = true;
        if (menu::MenuItem("Preferences...")) showPrefs_ = true;
        if (menu::MenuItem("Shortcuts...")) showShortcuts_ = true;
        DrawScriptMenuItems("Edit/");
        menu::EndMenu();
    }
    if (menu::BeginMenu("GameObject")) {
        if (menu::MenuItem("Create Empty", ShortcutText("GameObject/Create Empty"))) CreateObject("GameObject");
        if (menu::MenuItem("Group Selection", ShortcutText("GameObject/Group Selection"), false, editing && SelectedObject())) GroupSelection();
        if (menu::BeginMenu("3D Object")) {
            for (const char* n : {"Cube", "Sphere", "Capsule", "Cylinder", "Plane", "Quad"})
                if (menu::MenuItem(n)) CreateObject(n, n);
            if (menu::MenuItem("Terrain")) {
                GameObject* go = CreateObject("Terrain");
                go->AddComponent("Terrain");
                go->transform->localPosition = {-50, 0, -50};   // centred on the origin
                go->transform->MarkDirty();
                terrainSculpt_ = true;
            }
            menu::EndMenu();
        }
        if (menu::BeginMenu("Light")) {
            const char* names[] = {"Directional Light", "Point Light", "Spot Light"};
            for (int i = 0; i < 3; ++i)
                if (menu::MenuItem(names[i])) {
                    GameObject* go = CreateObject(names[i]);
                    auto* l = static_cast<Light*>(go->AddComponent("Light"));
                    l->type = i;
                    if (i == 0) go->transform->localRotation = Quat::Euler({50, -30, 0});
                    else go->transform->localPosition = {0, 3, 0};
                    if (i == 2) go->transform->localRotation = Quat::Euler({90, 0, 0});
                }
            menu::EndMenu();
        }
        if (menu::MenuItem("Camera")) {
            GameObject* go = CreateObject("Camera");
            go->AddComponent("Camera");
            go->transform->localPosition = {0, 1.5f, -6};
        }
        if (menu::BeginMenu("2D Object")) {
            if (menu::MenuItem("Sprite")) {
                GameObject* go = CreateObject("Sprite");
                go->AddComponent("SpriteRenderer");
            }
            if (menu::BeginMenu("Tilemap")) {
                if (menu::MenuItem("Rectangular")) CreateTilemapObject((int)GridLayout::Rectangle);
                if (menu::MenuItem("Hexagonal (pointy top)")) CreateTilemapObject((int)GridLayout::Hexagon);
                if (menu::MenuItem("Hexagonal (flat top)")) CreateTilemapObject((int)GridLayout::HexagonFlat);
                if (menu::MenuItem("Isometric")) CreateTilemapObject((int)GridLayout::Isometric);
                menu::EndMenu();
            }
            menu::EndMenu();
        }
        if (menu::MenuItem("Sprite")) {
            GameObject* go = CreateObject("Sprite");
            go->AddComponent("SpriteRenderer");
        }
        if (menu::MenuItem("Particle System")) {
            GameObject* go = CreateObject("Particle System");
            go->AddComponent("ParticleSystem");
            go->transform->localPosition = {0, 0.5f, 0};
            go->transform->localRotation = Quat::Euler({-90, 0, 0});   // emit upwards
            go->transform->MarkDirty();
        }
        if (menu::BeginMenu("UI")) {
            for (const char* n : {"Canvas", "Panel", "Text", "Image", "Button", "Toggle", "Slider"})
                if (menu::MenuItem(n)) CreateUIElement(n);
            menu::EndMenu();
        }
        DrawScriptMenuItems("GameObject/");
        menu::EndMenu();
    }
    if (menu::BeginMenu("Assets")) {
        auto& db = AssetDatabase::Get();
        if (menu::MenuItem("Create Material")) { db.CreateMaterialAsset(currentFolder_, "New Material"); }
        if (menu::MenuItem("Create C# Script")) { db.CreateScriptAsset(currentFolder_, "NewBehaviour"); }
        if (menu::MenuItem("Create Animation Clip")) { db.CreateAnimationAsset(currentFolder_, "New Animation"); }
        if (menu::MenuItem("Create Animator Controller")) { db.CreateControllerAsset(currentFolder_, "New Controller"); }
        if (menu::MenuItem("Create Folder")) {
            std::string p = db.UniquePath(currentFolder_, "New Folder", "");
            std::error_code ec;
            fs::create_directories(db.AbsolutePath(p), ec);
            db.Refresh();
        }
        menu::Separator();
        if (menu::MenuItem("Refresh")) { db.Refresh(); if (editing) e.RebuildScripts(); }
        if (menu::MenuItem("Reimport All")) { db.InvalidateCaches(); db.Refresh(); SetStatus("All assets reimported"); }
        menu::Separator();
        if (menu::MenuItem("Import Package...")) {
            if (auto f = PickOpenFile(window_.Handle(), L"Import package", L"prismpackage")) OpenImportPackage(*f);
        }
        if (menu::MenuItem("Export Package...", nullptr, false, !selectedAsset_.empty() || currentFolder_ != "Assets"))
            OpenExportPackage({selectedAsset_.empty() ? currentFolder_ : selectedAsset_});
        if (menu::MenuItem("Open C# Project")) OpenCSharpProject();
        DrawScriptMenuItems("Assets/");
        menu::EndMenu();
    }
    if (menu::BeginMenu("Window")) {
        DrawLayoutMenu();
        menu::Separator();
        menu::MenuItem("Hierarchy", ShortcutText("Window/Hierarchy"), &showHierarchy_);
        menu::MenuItem("Inspector", ShortcutText("Window/Inspector"), &showInspector_);
        menu::MenuItem("Project", ShortcutText("Window/Project"), &showProject_);
        menu::MenuItem("Console", ShortcutText("Window/Console"), &showConsole_);
        menu::MenuItem("Scene", ShortcutText("Window/Scene"), &showScene_);
        menu::MenuItem("Game", ShortcutText("Window/Game"), &showGame_);
        menu::MenuItem("Animation", ShortcutText("Window/Animation"), &showAnimation_);
        menu::MenuItem("Animator", nullptr, &showAnimator_);
        menu::MenuItem("Profiler", ShortcutText("Window/Profiler"), &showProfiler_);
        menu::MenuItem("Background Tasks", nullptr, &showTasks_);
        menu::MenuItem("Physics Debugger", nullptr, &showPhysicsDebugger_);
        menu::MenuItem("Frame Debugger", nullptr, &showFrameDebugger_);
        menu::MenuItem("Memory Profiler", nullptr, &showMemoryProfiler_);
        menu::MenuItem("Version Control", nullptr, &showVcs_);
        menu::MenuItem("Package Manager", nullptr, &showPackages_);
        menu::MenuItem("Navigation", nullptr, &showNavigation_);
        menu::MenuItem("Tile Palette", nullptr, &showTilePalette_);
        if (menu::BeginMenu("UI Toolkit")) {
            menu::MenuItem("Samples", nullptr, &showUitkSamples_);
            menu::MenuItem("Debugger", nullptr, &showUitkDebugger_);
            menu::MenuItem("UI Builder", nullptr, &showUIBuilder_);
            menu::EndMenu();
        }
        menu::MenuItem("Timeline", nullptr, &showTimeline_);
        menu::MenuItem("Test Runner", nullptr, &showTestRunner_);
        menu::MenuItem("Lighting", nullptr, &showLighting_);
        menu::Separator();
        DrawScriptMenuItems("Window/");
        DrawScriptWindowMenu();
        menu::EndMenu();
    }
    DrawScriptTopMenus();
    if (menu::BeginMenu("Help")) {
        menu::MenuItem("Prism Engine — C++20 core, .NET 10 / C# 14 scripting on CoreCLR", nullptr, false, false);
        menu::EndMenu();
    }

}

void EditorApp::EnterSafeMode() {
    safeMode_ = true;
    showConsole_ = showProject_ = showInspector_ = true;
    pendingFocusWindow_ = "Console";
    Log::Warn("Safe Mode: fix the script compilation errors; project code does not run until they compile");
}

void EditorApp::ExitSafeMode(const char* why) {
    if (!safeMode_) return;
    safeMode_ = false;
    SetStatus(std::string("Left Safe Mode: ") + why);
    Log::Info("Left Safe Mode: {}", why);
}

void EditorApp::DrawSafeModeBar() {
    const gui::Viewport* vp = gui::GetMainViewport();
    gui::SetNextWindowPos(Vec2(vp->Pos.x, vp->Pos.y + kMenuBarHeight));
    gui::SetNextWindowSize(Vec2(vp->Size.x, kSafeModeBarHeight));
    gui::Begin("##safemode", gui::WindowNoBringToFrontOnFocus);
    ToolkitWindow("Safe Mode", [this](UITKForm& f) { BuildSafeModeUI(f); });
    gui::End();
}

void EditorApp::BuildAndRun() {
    ProjectSettings& ps = Engine::Get().MutableSettings();
    if (ps.buildOutput.empty()) ps.buildOutput = Narrow((projectRoot_ / "Build" / ps.productName).wstring());
    std::string msg;
    bool ok = BuildPlayer(fs::path(Widen(ps.buildOutput)), msg);
    if (ok && !lastBuildExe_.empty()) OpenWithShell(lastBuildExe_);
    else { showBuild_ = true; SetStatus("Build failed — see Build Settings"); }
}

// ------------------------------- dialogs -------------------------------------
void EditorApp::ProceedAfterUnsaved() {
    Engine& e = Engine::Get();
    if (pendingExit_) { exitRequested_ = true; window_.RequestClose(); }
    else if (pendingOpenScene_ == "<new>") NewSceneWithDefaults();
    else if (!pendingOpenScene_.empty() && e.OpenScene(pendingOpenScene_)) {
        selected_ = 0;
        undo_.Reset(SceneSerializer::Save(e.GetScene()));
    }
    pendingOpenScene_.clear();
    pendingExit_ = false;
    dialog_ = Dialog::None;
}

void EditorApp::DeleteDialogAsset() {
    auto& db = AssetDatabase::Get();
    std::error_code ec;
    fs::path p = db.AbsolutePath(dialogText_);
    fs::path meta = p;
    meta += ".meta";
    if (!MoveToRecycleBin(p)) fs::remove_all(p, ec);   // no Recycle Bin (e.g. network drive): delete
    if (fs::exists(meta, ec) && !MoveToRecycleBin(meta)) fs::remove(meta, ec);
    db.Refresh();
    if (selectedAsset_ == dialogText_) selectedAsset_.clear();
    dialog_ = Dialog::None;
}

void EditorApp::BuildFromDialog() {
    std::string msg;
    bool ok = BuildPlayer(fs::path(Widen(pathBuf_)), msg);
    dialogText_ = (ok ? "" : "Build FAILED\n\n") + msg;
    if (ok) SetStatus("Build succeeded");
}

void EditorApp::DrawDialogs() {
    Engine& e = Engine::Get();
    if (dialog_ != Dialog::None) DrawDialogsUITK();
}

// ------------------------------ start screen ---------------------------------
void EditorApp::DrawStartScreen() {
    DrawMenuBar();   // the title bar (window caption)
    const gui::Viewport* vp = gui::GetMainViewport();
    gui::SetNextWindowPos(vp->WorkPos);
    gui::SetNextWindowSize(vp->WorkSize);
    gui::Begin("##Start", gui::WindowNoBringToFrontOnFocus);
    ToolkitWindow("Start", [this](UITKForm& f) { BuildStartUI(f); });
    gui::End();
    DrawDialogs();   // "New Project"
}

void EditorApp::OpenScript(const fs::path& absolute, int line) {
    Engine& e = Engine::Get();
    OpenInIde(projectRoot_, exeDir_ / "managed", ParseSolutionFormat(e.Settings().scriptSolution), absolute, line);
}

void EditorApp::OpenCSharpProject() {
    Engine& e = Engine::Get();
    OpenInIde(projectRoot_, exeDir_ / "managed", ParseSolutionFormat(e.Settings().scriptSolution), {}, 0);
    SetStatus("Opening the C# project...");
}

// ------------------------------ preferences (per user) ------------------------
void EditorApp::LoadPreferences() {
    std::string text;
    if (!ReadTextFile(UserDataDir() / "preferences.json", text)) return;
    Json j = Json::parse(text, nullptr, false);
    if (!j.is_object()) return;
    prefs_.scriptChangesWhilePlaying = std::clamp(j.value("scriptChangesWhilePlaying", prefs_.scriptChangesWhilePlaying), 0, 2);
    prefs_.autoRefresh = j.value("autoRefresh", prefs_.autoRefresh);
    prefs_.theme = std::clamp(j.value("theme", prefs_.theme), 0, 1);
    prefs_.uiScale = std::clamp(j.value("uiScale", prefs_.uiScale), 0.75f, 2.0f);
    prefs_.frameLimit = j.value("frameLimit", prefs_.frameLimit);
    if (prefs_.frameLimit != -1 && prefs_.frameLimit != 0) prefs_.frameLimit = std::clamp(prefs_.frameLimit, 15, 1000);
    prefs_.consoleCollapse = j.value("consoleCollapse", prefs_.consoleCollapse);
    prefs_.consoleClearOnPlay = j.value("consoleClearOnPlay", prefs_.consoleClearOnPlay);
    prefs_.consoleClearOnBuild = j.value("consoleClearOnBuild", prefs_.consoleClearOnBuild);
    prefs_.consoleErrorPause = j.value("consoleErrorPause", prefs_.consoleErrorPause);
    prefs_.shortcutProfile = j.value("shortcutProfile", prefs_.shortcutProfile);
    prefs_.layout = j.value("layout", prefs_.layout);
}

void EditorApp::SavePreferences() {
    if (ephemeral_) return;
    Json j = Json::object({{"scriptChangesWhilePlaying", prefs_.scriptChangesWhilePlaying},
                           {"autoRefresh", prefs_.autoRefresh},
                           {"theme", prefs_.theme},
                           {"uiScale", prefs_.uiScale},
                           {"frameLimit", prefs_.frameLimit},
                           {"consoleCollapse", prefs_.consoleCollapse},
                           {"consoleClearOnPlay", prefs_.consoleClearOnPlay},
                           {"consoleClearOnBuild", prefs_.consoleClearOnBuild},
                           {"consoleErrorPause", prefs_.consoleErrorPause},
                           {"shortcutProfile", shortcutProfile_},
                           {"layout", currentLayout_}});
    WriteTextFile(UserDataDir() / "preferences.json", j.dump(2));
}

void EditorApp::DrawPreferences() {
    gui::SetNextWindowSize(Vec2(480, 260));
    if (!DockBegin("Preferences", &showPrefs_)) { gui::End(); return; }
    ToolkitWindow("Preferences", [this](UITKForm& f) { BuildPreferencesUI(f); });
    gui::End();
}

void EditorApp::DrawProjectSettings() {
    Engine& e = Engine::Get();
    gui::SetNextWindowSize(Vec2(520, 460));
    if (!DockBegin("Project Settings", &showSettings_)) { gui::End(); return; }
    ToolkitWindow("Project Settings", [this](UITKForm& f) { BuildProjectSettingsUI(f); });
    gui::End();
}

}  // namespace prism::editor
