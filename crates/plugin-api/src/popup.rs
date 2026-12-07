//! Data exchanged with Arke's generic search popup.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// One of the host's built-in target types or an action handled by the plugin.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum Target {
    /// Absolute path.
    File(PathBuf),
    /// Identifier returned by the application catalog.
    App(String),
    /// A host-supported Windows action.
    System(String),
    /// Send an event for this row without opening a target.
    Callback,
}

/// Indexed file metadata suitable for a result row.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct FileFacts {
    /// Directory or a link to one.
    pub folder: bool,
    /// File size in bytes.
    pub bytes: u64,
    /// Last write time, as Unix seconds.
    pub modified: Option<f64>,
}

/// Optional row menu item whose action is handled by the plugin.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MenuAction {
    /// Event identifier.
    pub id: String,
    /// Label displayed by the host.
    pub label: String,
}

/// A result produced and ordered by the plugin.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Row {
    /// Identifier unique within the query.
    pub id: u32,
    /// Visible result title.
    pub label: String,
    /// Subtitle or description.
    #[serde(default)]
    pub detail: String,
    /// Optional file metadata.
    pub file: Option<FileFacts>,
    /// Action on activation.
    pub target: Target,
    /// Plugin-owned context menu entries.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<MenuAction>,
}

/// Settings for an on-demand search window.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent presentation flags on the wire"
)]
pub struct Options {
    /// Accessible title.
    pub title: String,
    /// Search input placeholder.
    pub placeholder: String,
    /// Number of rows visible before scrolling.
    pub visible_rows: u8,
    /// Size preset from 0 through 2.
    pub size: u8,
    /// Position preset from 0 through 3.
    pub position: u8,
    /// Open on the primary display when a display is not specified.
    pub primary: bool,
    /// An optional stable display identity from `displays`.
    pub display: Option<String>,
    /// Show the built-in preview pane.
    pub preview: bool,
    /// A clock preset from 0 (hidden) through 8.
    pub clock: u8,
    /// Temporarily switch the popup input to English.
    pub english_input: bool,
    /// Follow the host's selected material.
    pub follow_material: bool,
    /// Show the most recently provided results while the query is empty.
    pub show_empty: bool,
    /// Clicking a result only sends a selection event to the plugin.
    pub selection_only: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            title: String::new(),
            placeholder: String::new(),
            visible_rows: 8,
            size: 0,
            position: 0,
            primary: false,
            display: None,
            preview: false,
            clock: 0,
            english_input: false,
            follow_material: true,
            show_empty: false,
            selection_only: false,
        }
    }
}

/// Registry entry returned by the host application catalog.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Application {
    /// Shell ID or installed shortcut path.
    pub id: String,
    /// Windows display name.
    pub label: String,
    /// Associated executable or shortcut location, if available.
    pub path: Option<PathBuf>,
}
