//! Preview results for a host-rendered rename form.

use serde::{Deserialize, Serialize};

/// Identifies one revision of the form that requested a preview.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, Eq, PartialEq)]
pub struct PreviewId {
    /// ID of the form window.
    pub window_id: u64,
    /// Revision of its draft values.
    pub revision: u64,
}

/// One proposed name in the captured selection order.
#[derive(Debug, Deserialize, Serialize)]
pub struct Row {
    /// Proposed leaf name, with the extension if applicable.
    pub name: Option<String>,
    /// Validation issue for this proposal.
    pub issue: Option<Issue>,
}

/// Reasons a proposed name cannot be applied.
#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Issue {
    /// Invalid Windows filename.
    Invalid,
    /// Conflicts with one of the selected files or another proposed name.
    Conflict,
    /// Filename is unchanged.
    Unchanged,
}

/// Preview result for a draft. Applying the preview is a host action.
#[derive(Debug, Deserialize, Serialize)]
pub struct Preview {
    /// Preview revision supplied with the file command.
    #[serde(flatten)]
    pub id: PreviewId,
    /// Rows in the same order as the captured selection.
    pub rows: Vec<Row>,
    /// Localized reason the preview could not be completed.
    pub message: Option<String>,
}
