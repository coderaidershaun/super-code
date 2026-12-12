//! Provides a job's progress lines, to support the watch summary so that
//! the home preview and the open job can share the same steps.

use ratatui::text::Line;

use super::data::WatchData;

pub(super) fn job_lines(_data: &WatchData, _id: &str, _width: u16) -> Vec<Line<'static>> {
    Vec::new()
}
