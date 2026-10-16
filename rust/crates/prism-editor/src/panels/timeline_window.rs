//! The Timeline window's logic (C++ `TimelineWindow.cpp`, 454 lines): the edited PlayableDirector and timeline
//! asset, loading / saving, preview (scene snapshot and restore), duration, track colours and bindings. The
//! toolkit UI is in `timeline_uitk`.
//!
//! STUB. To port: `DrawTimelineWindow`, `TimelineDirector`, `TimelineLoad`, `TimelineSave`, `TimelineDuration`,
//! `TimelinePreviewAt`, `StopTimelinePreview`, `TrackColorOf`, `TrackBindingComponent`; C++ member `timeline_`
//! (TimelineState: this module's `State`), `timelineChanged_`, `timelineEdited_`. Automation commands
//! `"timeline-time:<t>"`, `"timeline-select:<track> <clip>"`, "timeline-stop".

use prism_math::Vec2;

use crate::app::EditorApp;

#[derive(Default)]
pub struct State {}

impl EditorApp {
    pub fn draw_timeline_window(&mut self) {
        self.dock_window(
            "Timeline",
            Vec2::default(),
            |a| &mut a.show.timeline,
            |app| app.placeholder_content("Timeline"),
        );
    }

    /// Restores the scene posed by a timeline preview (before saving, playing, opening scenes).
    pub fn stop_timeline_preview(&mut self) {}

    pub fn timeline_test_command(&mut self, _c: &str) -> bool {
        false
    }
}
