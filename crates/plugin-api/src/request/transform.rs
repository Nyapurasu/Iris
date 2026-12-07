//! Commands within a user-authorized file transform.

#![expect(
    missing_docs,
    reason = "v1 request fields and values are documented in docs/plugins.md"
)]

use serde::{Deserialize, Serialize};

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum Command {
    Read {
        source: usize,
        offset: u64,
        length: usize,
    },
    Output {
        source: usize,
        name: String,
    },
    Write {
        operation_id: String,
        offset: u64,
        hex: String,
    },
    Commit {
        operation_id: String,
        size: u64,
    },
    Discard {
        operation_id: String,
    },
}
