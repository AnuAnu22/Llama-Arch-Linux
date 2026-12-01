//! Widgets shared by the GTK shell surfaces.

use gtk4::Label;

/// The list-row subtitle a download drives: progress percent, speed/ETA,
/// pause, or the failure headline. Kept as a thin wrapper so the state layer
/// never reaches into widget details.
#[derive(Debug, Clone)]
pub struct ProgressText {
    pub label: Label,
}

impl ProgressText {
    pub fn new() -> Self {
        Self {
            label: Label::new(Some("")),
        }
    }

    pub fn set_text(&self, text: &str) {
        self.label.set_text(text);
    }
}

impl Default for ProgressText {
    fn default() -> Self {
        Self::new()
    }
}
