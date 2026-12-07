//! Host confirmation dialogs and text prompts.

use serde::{Deserialize, Serialize};

/// Open a confirmation using a user invocation.
#[derive(Debug, Deserialize, Serialize)]
pub struct ConfirmationRequest {
    #[serde(flatten)]
    /// Shared dialog text and invocation.
    pub dialog: DialogRequest,
    #[serde(default)]
    /// Use the host style for destructive actions.
    pub danger: bool,
}

/// Open a text prompt using a user invocation.
#[derive(Debug, Deserialize, Serialize)]
pub struct TextRequest {
    #[serde(flatten)]
    /// Shared dialog text and invocation.
    pub dialog: DialogRequest,
    #[serde(default)]
    /// Initial editable text.
    pub initial_value: String,
    #[serde(default)]
    /// Hint displayed when the text input is empty.
    pub placeholder: String,
    /// Maximum accepted characters.
    pub max_length: Option<usize>,
}

/// Text shared by confirmation and input dialogs.
#[derive(Debug, Deserialize, Serialize)]
pub struct DialogRequest {
    /// One-use token from a user command.
    pub invocation: u64,
    /// Title displayed by the host.
    pub title: String,
    /// Message displayed by the host.
    pub body: String,
    #[serde(default)]
    /// Optional label for the accept button.
    pub confirm_label: Option<String>,
}
