//! Running project tests (C++ TestSession.h / TestSession.cpp, FR-PLY-06): shared by the editor's Test Runner
//! window and `--run-tests`. The tests themselves run in managed code (`ScriptSystem::test_command`).

use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::json;
use zengine_core::{Json, log_error, log_info};
use zengine_scene::SceneSerializer;

use crate::{Engine, PlayState};

/// One finished test.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TestResult {
    pub id: String,
    /// Passed, Failed, Skipped, Inconclusive.
    pub status: String,
    pub message: String,
    pub stack: String,
    pub output: String,
    pub duration: f64,
    pub performance: Json,
}

#[derive(Default)]
pub struct TestSession {
    running: bool,
    mode: String,
    current: String,
    total: i32,
    results: Vec<TestResult>,
    saved_scene: Option<Json>,
    saved_scene_path: String,
    saved_dirty: bool,
}

fn s(j: &Json, k: &str) -> String {
    j.get(k).and_then(Json::as_str).unwrap_or("").to_owned()
}

impl TestSession {
    pub fn new() -> Self {
        Self { mode: "edit".into(), ..Default::default() }
    }

    /// Tests discovered in the loaded script assemblies: [{id, name, fullName, className, assembly, mode, kind,
    /// categories, ignored?}].
    pub fn list(engine: &Engine) -> Json {
        let r = engine.scripts().test_command(&json!({"cmd": "list"}));
        r.get("tests").cloned().unwrap_or_else(|| Json::Array(Vec::new()))
    }

    /// Starts a run of Edit Mode ("edit") or Play Mode ("play") tests; `ids` empty = every test of that mode.
    /// The open scene is saved and restored when the run ends; Play Mode tests run in an empty scene in Play mode.
    pub fn start(
        &mut self,
        engine: &Engine,
        mode: &str,
        ids: &[String],
        filter: &str,
        categories: &[String],
    ) -> Result<(), String> {
        if self.running {
            return Err("A test run is already in progress".into());
        }
        if engine.state() != PlayState::Edit {
            return Err("Exit Play mode before running tests".into());
        }
        if engine.script_sources_changed() {
            engine.rebuild_scripts();
        }
        if !engine.scripts_ok() {
            return Err("Fix the script compile errors first".into());
        }
        self.mode = mode.to_owned();
        self.results.clear();
        self.current.clear();
        // The tests may change the scene freely; it comes back as it was.
        {
            let mut scene = engine.scene().borrow_mut();
            self.saved_scene = Some(SceneSerializer::save(&mut scene));
            self.saved_scene_path = scene.path.clone();
        }
        self.saved_dirty = engine.scene_dirty();
        if mode == "play" {
            // Enter Play first: it may reload the script assemblies, and the run must use the reloaded types.
            {
                let mut scene = engine.scene().borrow_mut();
                scene.clear();
                scene.name = "Test Scene".into();
                scene.path.clear();
            }
            if !engine.enter_play() {
                self.finish(engine);
                return Err("Could not enter Play mode".into());
            }
        }
        let reply = engine.scripts().test_command(
            &json!({"cmd": "start", "mode": mode, "ids": ids, "filter": filter, "categories": categories}),
        );
        let Some(count) = reply.get("count").and_then(Json::as_i64) else {
            self.finish(engine);
            return Err("The scripting runtime does not support tests".into());
        };
        self.total = count as i32;
        self.running = true;
        Ok(())
    }

    /// Advances the run by one frame. In Play mode the caller ticks the engine as usual.
    pub fn update(&mut self, engine: &Engine, dt: f32) {
        if !self.running {
            return;
        }
        // Play mode was stopped from outside (e.g. the Stop button): the runner ends the run on this step.
        if self.mode == "play" && engine.state() == PlayState::Edit {
            engine.scripts().test_command(&json!({"cmd": "cancel"}));
        }
        let reply = engine.scripts().test_command(&json!({"cmd": "step", "dt": dt}));
        if !reply.is_object() {
            log_error!("Test runner stopped responding");
            self.finish(engine);
            return;
        }
        self.current = s(&reply, "current");
        if let Some(rs) = reply.get("results").and_then(Json::as_array) {
            for r in rs {
                self.results.push(TestResult {
                    id: s(r, "id"),
                    status: s(r, "status"),
                    message: s(r, "message"),
                    stack: s(r, "stack"),
                    output: s(r, "output"),
                    duration: r.get("duration").and_then(Json::as_f64).unwrap_or(0.0),
                    performance: r.get("performance").cloned().unwrap_or_else(|| Json::Array(Vec::new())),
                });
            }
        }
        if !reply.get("running").and_then(Json::as_bool).unwrap_or(false) {
            self.finish(engine);
        }
    }

    pub fn cancel(&mut self, engine: &Engine) {
        if !self.running {
            return;
        }
        engine.scripts().test_command(&json!({"cmd": "cancel"}));
        self.update(engine, 0.0); // the runner skips the current test and ends the run
        if self.running {
            self.finish(engine);
        }
    }

    fn finish(&mut self, engine: &Engine) {
        self.running = false;
        self.current.clear();
        if engine.state() != PlayState::Edit {
            engine.exit_play();
        }
        if let Some(saved) = self.saved_scene.take() {
            {
                let mut scene = engine.scene().borrow_mut();
                SceneSerializer::load(&mut scene, &saved);
                scene.path = self.saved_scene_path.clone();
            }
            if self.saved_dirty {
                engine.mark_scene_dirty();
            } else {
                engine.clear_scene_dirty();
            }
        }
        log_info!(
            "Tests finished ({} mode): {} passed, {} failed, {} skipped",
            if self.mode == "play" { "Play" } else { "Edit" },
            self.count("Passed"),
            self.count("Failed"),
            self.count("Skipped")
        );
    }

    pub fn running(&self) -> bool {
        self.running
    }
    pub fn results(&self) -> &[TestResult] {
        &self.results
    }
    pub fn total(&self) -> i32 {
        self.total
    }
    pub fn done(&self) -> i32 {
        self.results.len() as i32
    }
    pub fn current(&self) -> &str {
        &self.current
    }
    pub fn mode(&self) -> &str {
        &self.mode
    }
    pub fn count(&self, status: &str) -> i32 {
        self.results.iter().filter(|r| r.status == status).count() as i32
    }

    /// NUnit 3 XML of the last run.
    pub fn write_report(&self, engine: &Engine, path: &Path) -> bool {
        let abs = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
        let reply = engine.scripts().test_command(&json!({"cmd": "report", "path": abs.to_string_lossy()}));
        if reply.get("ok").and_then(Json::as_bool) == Some(true) {
            return true;
        }
        let why = if reply.is_object() {
            reply.get("error").and_then(Json::as_str).unwrap_or("unknown error").to_owned()
        } else {
            "no reply".into()
        };
        log_error!("Could not write the test report: {why}");
        false
    }

    /// Blocking run (command line / CI): Play Mode runs tick the engine at 60 Hz. Returns the summary, `Err` with
    /// it on errors or failures.
    pub fn run_blocking(engine: &Engine, mode: &str, filter: &str, results_xml: &Path) -> Result<String, String> {
        let mut s = TestSession::new();
        s.start(engine, mode, &[], filter, &[])?;
        let t0 = Instant::now();
        while s.running() {
            if engine.state() != PlayState::Edit {
                engine.tick(1.0 / 60.0);
            } else {
                std::thread::sleep(Duration::from_millis(1)); // async tests wait for real time
            }
            s.update(engine, 1.0 / 60.0);
            if t0.elapsed() > Duration::from_secs(30 * 60) {
                s.cancel(engine); // safety net for hung tests
                break;
            }
        }
        let report_ok = results_xml.as_os_str().is_empty() || s.write_report(engine, results_xml);
        let failed = s.count("Failed");
        let mut summary = format!(
            "{} test(s): {} passed, {} failed, {} skipped, {} inconclusive",
            s.total(),
            s.count("Passed"),
            failed,
            s.count("Skipped"),
            s.count("Inconclusive")
        );
        for r in s.results().iter().filter(|r| r.status == "Failed") {
            summary += &format!("\n  FAILED {}\n    {}", r.id, r.message);
        }
        if !report_ok {
            summary += &format!("\nCould not write {}", results_xml.display());
        }
        if failed == 0 && report_ok { Ok(summary) } else { Err(summary) }
    }
}
