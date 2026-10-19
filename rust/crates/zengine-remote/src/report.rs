//! A command's successful result: the `data` of the CLI envelope, its warnings and its human text.

use zengine_core::Json;

#[derive(Debug, Default)]
pub struct Report {
    pub data: Json,
    pub warnings: Vec<String>,
    /// Text for `human` output; `None` prints `data` as an indented list.
    pub human: Option<String>,
}

impl Report {
    pub fn new(data: Json) -> Self {
        Report { data, ..Default::default() }
    }

    pub fn human(mut self, text: impl Into<String>) -> Self {
        self.human = Some(text.into());
        self
    }

    pub fn warnings(mut self, w: Vec<String>) -> Self {
        self.warnings = w;
        self
    }
}
