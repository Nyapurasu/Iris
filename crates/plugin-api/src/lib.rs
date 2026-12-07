//! Message types for Arke's plugin runtimes. See docs/plugins.md for payloads.

pub mod popup;
pub mod process;
pub mod request;

/// Version of the WebAssembly interface.
pub const ABI_VERSION: u32 = 1;
/// The host loaded the plugin. The payload contains configuration and paths.
pub const INIT: u32 = 1;
/// A command registered in the manifest was invoked.
pub const COMMAND: u32 = 2;
/// A user changed an option through the settings UI.
pub const SETTINGS_CHANGED: u32 = 3;
/// Reply to a request submitted through the host API.
pub const RESPONSE: u32 = 4;
/// Arke is exiting. Release resources and stop outstanding work.
pub const SHUTDOWN: u32 = 5;
/// Successful media response. Decode the binary payload with [MediaResponse::decode].
pub const MEDIA_RESPONSE: u32 = 6;
/// State of an embedded preview selection, delivered as UTF-8 JSON.
pub const PREVIEW_STATUS: u32 = 7;
/// The active workspace changed after a plugin subscribed to workspace updates.
pub const WORKSPACE_CHANGED: u32 = 8;
/// Search popup input, navigation or activation.
pub const POPUP_EVENT: u32 = 9;

/// Little-endian request ID (u64), width (u32), and height (u32).
pub const MEDIA_HEADER_BYTES: usize = 16;

/// A borrowed bitmap response. Copy the pixels if they are needed after the callback.
pub struct MediaResponse<'a> {
    /// ID of the original media request.
    pub id: u64,
    /// Bitmap width in physical pixels.
    pub width: u32,
    /// Bitmap height in physical pixels.
    pub height: u32,
    /// Tightly packed BGRA8, straight alpha, top row first.
    pub pixels: &'a [u8],
}

impl<'a> MediaResponse<'a> {
    /// Decode a [MEDIA_RESPONSE] payload, rejecting malformed sizes and byte counts.
    pub fn decode(bytes: &'a [u8]) -> Option<Self> {
        let (header, pixels) = bytes.split_at_checked(MEDIA_HEADER_BYTES)?;
        let id = u64::from_le_bytes(header[..8].try_into().ok()?);
        let width = u32::from_le_bytes(header[8..12].try_into().ok()?);
        let height = u32::from_le_bytes(header[12..16].try_into().ok()?);
        let size = (width as usize)
            .checked_mul(height as usize)?
            .checked_mul(4)?;
        (size != 0 && size == pixels.len()).then_some(Self {
            id,
            width,
            height,
            pixels,
        })
    }
}

/// An operation or request succeeded.
pub const OK: i32 = 0;
/// Invalid request or a host instance that has shut down.
pub const INVALID: i32 = 1;
/// The host request queue is full.
pub const BUSY: i32 = 2;

/// Maximum size of a JSON request in bytes.
pub const MAX_REQUEST_BYTES: usize = 64 * 1024;

/// Largest decoded chunk in a file transform read or write request.
pub const MAX_TRANSFORM_CHUNK: usize = 24 * 1024;
