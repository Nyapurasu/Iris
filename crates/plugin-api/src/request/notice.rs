//! Host notification parameters.

use serde::{Deserialize, Serialize};

/// Parameters for the host request.
#[derive(Debug, Deserialize, Serialize)]
pub struct Request {
    /// Notice text displayed by the host.
    pub message: String,
}
