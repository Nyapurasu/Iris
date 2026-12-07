use std::ffi::c_void;
use std::sync::Arc;

use super::mailbox;
use iris_plugin_api as api;

#[repr(C)]
pub(crate) struct TestHost {
    size: u32,
    context: *const c_void,
    request: unsafe extern "C" fn(*const c_void, *const u8, usize) -> i32,
}

pub(crate) type TestEntry = unsafe extern "C" fn(*const TestHost, u32, *const u8, usize) -> i32;

/// Owns stable callback context for the life of a loaded plugin. Only used by in-process host tests.
pub(super) struct TestNative {
    entry: TestEntry,
    host: TestHost,
    _mailbox: Arc<mailbox::Sender>,
}

impl TestNative {
    pub(super) fn with_entry(entry: TestEntry, requests: mailbox::Sender) -> Self {
        let mailbox = Arc::new(requests);
        let host = TestHost {
            size: size_of::<TestHost>() as u32,
            context: Arc::as_ptr(&mailbox).cast(),
            request,
        };
        Self {
            entry,
            host,
            _mailbox: mailbox,
        }
    }

    pub(super) fn event_bytes(&self, event: u32, bytes: &[u8]) -> i32 {
        // SAFETY: the resolved export conforms to the plugin ABI, the table and
        // its context are owned by self, and bytes lives until the call returns.
        unsafe { (self.entry)(&raw const self.host, event, bytes.as_ptr(), bytes.len()) }
    }
}

unsafe extern "C" fn request(context: *const c_void, bytes: *const u8, len: usize) -> i32 {
    if context.is_null() || bytes.is_null() || len == 0 || len > api::MAX_REQUEST_BYTES {
        return api::INVALID;
    }
    // SAFETY: the caller passes the opaque context from the ABI table.
    let mailbox = unsafe { &*context.cast::<mailbox::Sender>() };
    // SAFETY: the caller supplies a readable buffer for the duration of this call.
    let bytes = unsafe { std::slice::from_raw_parts(bytes, len) };
    mailbox.submit(bytes)
}
