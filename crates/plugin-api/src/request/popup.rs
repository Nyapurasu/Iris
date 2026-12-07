//! Search window requests.

#![expect(
    missing_docs,
    reason = "v1 request fields and values are documented in docs/plugins.md"
)]

use crate::popup::{Options, Row};
use serde::{Deserialize, Serialize};

#[derive(Debug, Deserialize, Serialize)]
pub struct Open {
    pub invocation: u64,
    #[serde(default)]
    pub options: Options,
    #[serde(default)]
    pub toggle: bool,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Update {
    pub view_id: u64,
    pub revision: u64,
    #[serde(default)]
    pub append: bool,
    #[serde(default)]
    pub rows: Vec<Row>,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub has_more: bool,
}

impl Update {
    pub fn replaces(&self, next: &Self) -> bool {
        !self.append && !next.append && self.view_id == next.view_id
    }
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Handle {
    pub view_id: u64,
}
