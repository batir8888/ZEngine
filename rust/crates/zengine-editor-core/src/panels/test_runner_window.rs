//! The Test Runner window (C++ `TestRunnerWindow.cpp`, 61 lines; FR-PLY-06; its UI is `build_test_runner_ui` in
//! `dev_tools_uitk`): Edit Mode and Play Mode tests of the project (`zengine_engine::TestSession`), the latest result
//! per test.
//!
//! Automation: "run-edit-tests", "run-play-tests".

use std::collections::BTreeMap;
use std::time::SystemTime;

use zengine_core::{Json, log_warn};
use zengine_engine::{TestResult, TestSession};
use zengine_math::Vec2;

use crate::app::EditorApp;

#[derive(Default)]
pub struct State {
    /// 0 Edit Mode, 1 Play Mode.
    pub tab: i32,
    pub session: TestSession,
    /// `TestSession::list` (null until listed).
    pub list: Json,
    /// Library/ScriptAssemblies/Assemblies.json when the list was made (a recompile lists again).
    pub list_stamp: Option<SystemTime>,
    /// The latest result per test id.
    pub results: BTreeMap<String, TestResult>,
    /// The selected node: an assembly, "assembly::class" or a test id.
    pub selected: String,
    pub filter: String,
}

impl EditorApp {
    fn test_list_stamp(&self) -> Option<SystemTime> {
        let p = self.engine.script_assembly_path().parent().map(|d| d.join("Assemblies.json"))?;
        std::fs::metadata(p).and_then(|m| m.modified()).ok()
    }

    /// "edit" or "play" for the selected tab.
    pub fn test_mode(&self) -> &'static str {
        if self.tools.test_runner_window.tab == 0 { "edit" } else { "play" }
    }

    pub fn refresh_test_list(&mut self) {
        self.tools.test_runner_window.list = TestSession::list(&self.engine);
        self.tools.test_runner_window.list_stamp = self.test_list_stamp();
    }

    /// The list is missing or the assemblies changed since it was made.
    pub fn test_list_outdated(&self) -> bool {
        self.tools.test_runner_window.list.is_null()
            || self.test_list_stamp() != self.tools.test_runner_window.list_stamp
    }

    /// Runs tests of the selected tab's mode (`ids` empty: all of them).
    pub fn start_tests(&mut self, ids: &[String]) {
        let mode = self.test_mode();
        let e = self.engine.clone();
        if let Err(err) = self.tools.test_runner_window.session.start(&e, mode, ids, "", &[]) {
            self.set_status(&format!("Cannot run tests: {err}"), 1);
            log_warn!("Cannot run tests: {err}");
            return;
        }
        let st = &mut self.tools.test_runner_window;
        for id in ids {
            st.results.remove(id);
        }
        if ids.is_empty()
            && let Some(list) = st.list.as_array()
        {
            for t in list {
                if t.get("mode").and_then(Json::as_str) == Some(mode)
                    && let Some(id) = t.get("id").and_then(Json::as_str)
                {
                    st.results.remove(id);
                }
            }
        }
        let n = st.session.total();
        self.set_status(&format!("Running {n} test(s)..."), 0);
    }

    pub fn draw_test_runner(&mut self) {
        self.dock_window(
            "Test Runner",
            Vec2::new(620.0, 520.0),
            |a| &mut a.show.test_runner,
            |app| app.toolkit_window("Test Runner", |f, app| app.build_test_runner_ui(f), None, 0.0, 0.0),
        );
    }

    /// A test run in progress (keeps the editor at full frame rate).
    pub fn test_session_running(&self) -> bool {
        self.tools.test_runner_window.session.running()
    }

    /// Advances a running test session (every frame while one runs).
    pub fn update_tests(&mut self) {
        if !self.tools.test_runner_window.session.running() {
            return;
        }
        let e = self.engine.clone();
        let dt = self.delta_time;
        let st = &mut self.tools.test_runner_window;
        let before = st.session.results().len();
        st.session.update(&e, dt);
        for r in &st.session.results()[before.min(st.session.results().len())..] {
            st.results.insert(r.id.clone(), r.clone());
        }
        if !st.session.running() {
            let s = &st.session;
            let msg = format!(
                "Tests: {} passed, {} failed, {} skipped",
                s.count("Passed"),
                s.count("Failed"),
                s.count("Skipped")
            );
            self.set_status(&msg, 0);
        }
    }

    pub fn test_runner_test_command(&mut self, c: &str) -> bool {
        let tab = match c {
            "run-edit-tests" => 0,
            "run-play-tests" => 1,
            _ => return false,
        };
        self.show.test_runner = true;
        self.tools.test_runner_window.tab = tab;
        self.refresh_test_list();
        self.start_tests(&[]);
        true
    }
}
