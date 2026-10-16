//! Opening scripts in an external IDE (C++ `ScriptIde.h` / `.cpp`, 450 lines): finding Visual Studio / Rider / VS
//! Code, opening the generated solution (`prism_script::solution`) and a file at a line.
//!
//! STUB. To port: `OpenInIde(projectRoot, managedDir, format, file, line)` and the IDE discovery. Stub: opens the
//! file (or the project folder) with its default application.

use std::path::Path;

use crate::app::EditorApp;
use crate::platform;

#[derive(Default)]
pub struct State {}

impl EditorApp {
    /// Opens `file` at `line` (1-based, 0 = none) in the IDE, or only the solution when `file` is None.
    pub fn open_in_ide(&mut self, file: Option<&Path>, _line: i32) {
        match file {
            Some(f) => platform::open_with_shell(f),
            None => platform::open_with_shell(&self.project_root.clone()),
        }
    }
}
