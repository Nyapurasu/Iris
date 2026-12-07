//! Icon and thumbnail requests.

use serde::{Deserialize, Serialize};

/// Parameters for the host request.
#[derive(Debug, Deserialize, Serialize)]
pub struct Request {
    /// Kind of image to return.
    pub kind: Kind,
    /// Item to render.
    pub target: Target,
    /// Requested size in pixels, or bytes for a transform commit.
    pub size: u32,
}

/// The requested bitmap type.
#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Icon,
    Thumbnail,
}

/// Operating-system object to resolve.
#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Target {
    /// Absolute file path.
    Path {
        /// Path to the selected item.
        path: String,
    },
    /// Windows shell item.
    Shell {
        /// Output filename or shell item name.
        name: String,
    },
}
