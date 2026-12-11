use serde::{Deserialize, Serialize};
use std::path::PathBuf;
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "Each result category can be enabled independently"
)]
pub(crate) struct LauncherResults {
    pub(crate) english_input: bool,
    pub(crate) files: bool,
    pub(crate) apps: bool,
    pub(crate) settings: bool,
    pub(crate) actions: bool,
    pub(crate) limit: u8,
    pub(crate) max_results: u16,
    pub(crate) launcher_size: u8,
    pub(crate) primary_monitor: bool,
    pub(crate) position: u8,
    pub(crate) preview: bool,
    pub(crate) clock_format: u8,
    pub(crate) hide_system_files: bool,
    pub(crate) frequent: bool,
}

impl LauncherResults {
    pub(crate) const MIN_VISIBLE_ROWS: u8 = 6;
    pub(crate) const MAX_VISIBLE_ROWS: u8 = 10;

    pub(crate) fn visible_rows(self) -> u8 {
        self.limit
            .clamp(Self::MIN_VISIBLE_ROWS, Self::MAX_VISIBLE_ROWS)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum LauncherExclusion {
    File(PathBuf),
    Folder(PathBuf),
    App { id: String, label: String },
    System { id: String, label: String },
}
impl Default for LauncherResults {
    fn default() -> Self {
        Self {
            english_input: false,
            files: true,
            apps: true,
            settings: true,
            actions: true,
            limit: 8,
            max_results: 0,
            launcher_size: 0,
            primary_monitor: false,
            position: 0,
            preview: true,
            clock_format: 1,
            hide_system_files: false,
            frequent: true,
        }
    }
}
