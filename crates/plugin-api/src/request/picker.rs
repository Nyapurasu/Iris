//! Indexed file picker parameters.

use serde::{Deserialize, Serialize};

/// Parameters for opening the host view.
#[derive(Debug, Deserialize, Serialize)]
pub struct Open {
    /// One-use token from a user command.
    pub invocation: u64,
    /// Maximum number of results.
    pub limit: usize,
    #[serde(default)]
    /// Include similar results.
    pub similar: bool,
    #[serde(default)]
    /// Optional setting ID holding excluded file paths.
    pub excluded_files_setting: Option<String>,
    #[serde(default)]
    /// Optional setting ID holding excluded directory paths.
    pub excluded_folders_setting: Option<String>,
}
