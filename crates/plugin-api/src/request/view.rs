//! Declarative workspace panels.

#![expect(
    missing_docs,
    reason = "v1 request fields and values are documented in docs/plugins.md"
)]

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Placement {
    Sidebar,
    Tab,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Content {
    pub title: String,
    pub rows: Vec<Row>,
}

#[derive(Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Row {
    Text { text: String },
    Button { label: String, command: String },
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Open {
    pub invocation: u64,
    pub placement: Placement,
    #[serde(flatten)]
    pub content: Content,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct Handle {
    pub window_id: u64,
    pub view_id: u64,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Update {
    #[serde(flatten)]
    pub handle: Handle,
    #[serde(flatten)]
    pub content: Content,
}

impl Update {
    pub fn same_view(&self, other: &Self) -> bool {
        self.handle == other.handle
    }
}
