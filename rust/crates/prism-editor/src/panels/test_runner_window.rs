//! The Test Runner window (C++ `TestRunnerWindow.cpp`, 61 lines; its UI is `BuildTestRunnerUI` in
//! `dev_tools_uitk`): edit mode and play mode tests of the project (`prism_engine::TestSession`), results per test.
//!
//! STUB. To port: `DrawTestRunner`, `RefreshTestList`, `StartTests`, `UpdateTests`; C++ members `testTab_`,
//! `testSession_`, `testList_`, `testListStamp_`, `testResults_`, `selectedTest_`, `testFilter_`. Automation:
//! "run-edit-tests", "run-play-tests".

use prism_math::Vec2;

use crate::app::EditorApp;

#[derive(Default)]
pub struct State {
    pub session: prism_engine::TestSession,
}

impl EditorApp {
    pub fn draw_test_runner(&mut self) {
        self.dock_window(
            "Test Runner",
            Vec2::new(560.0, 420.0),
            |a| &mut a.show.test_runner,
            |app| app.placeholder_content("Test Runner"),
        );
    }

    /// A test run in progress (keeps the editor at full frame rate).
    pub fn test_session_running(&self) -> bool {
        self.test_runner_window.session.running()
    }

    /// Advances a running test session (every frame while one runs).
    pub fn update_tests(&mut self) {
        let e = self.engine.clone();
        let dt = self.delta_time;
        if self.test_runner_window.session.running() {
            self.test_runner_window.session.update(&e, dt);
        }
    }

    pub fn test_runner_test_command(&mut self, _c: &str) -> bool {
        false
    }
}
