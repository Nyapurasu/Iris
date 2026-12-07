//! Version-one JSON requests shared by native plugins, Wasm plugins and the host.

#![expect(
    missing_docs,
    reason = "v1 request fields and values are documented in docs/plugins.md"
)]

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub mod dialog;
pub mod form;
pub mod media;
pub mod notice;
pub mod picker;
pub mod popup;
pub mod transform;
pub mod view;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, Eq, Ord, PartialEq, PartialOrd)]
#[serde(rename_all = "snake_case")]
pub enum Permission {
    Selection,
    Search,
    EnableIndex,
    OpenSearchSettings,
    FileMedia,
    EmbeddedPreview,
    WorkspaceState,
    FileRename,
    FileCopy,
    FileMove,
    ShowConfirmation,
    PromptText,
    ShowNotification,
    PluginViews,
    IndexPicker,
    GlobalShortcut,
    SearchPopup,
    ApplicationCatalog,
    OpenTarget,
    DesktopActions,
    FileRead,
    FileExport,
    #[serde(other)]
    Unknown,
}

impl Permission {
    pub fn supported(self, runtime: Runtime) -> bool {
        match self {
            Self::EmbeddedPreview | Self::Unknown => false,
            Self::FileMedia => runtime == Runtime::Native,
            _ => true,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Runtime {
    #[default]
    Native,
    Wasm,
}

impl Runtime {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Native => "exe",
            Self::Wasm => "wasm",
        }
    }

    pub fn byte_limit(self) -> u64 {
        match self {
            Self::Native => 256 * 1024 * 1024,
            Self::Wasm => 1024 * 1024,
        }
    }
}

#[derive(Debug, Deserialize, Serialize)]
pub struct SearchQuery {
    pub query: String,
    pub limit: usize,
    #[serde(default)]
    pub similar: bool,
    pub use_history: Option<bool>,
}

/// Caller-assigned request ID and operation.
#[derive(Debug, Serialize, Deserialize)]
pub struct Request {
    pub id: u64,
    #[serde(default)]
    pub replace_pending: bool,
    #[serde(flatten)]
    pub operation: Operation,
}

/// Final JSON reply. Operation-specific error codes may grow within v1.
#[derive(Debug, Serialize, Deserialize)]
pub struct Response<T> {
    pub id: u64,
    #[serde(flatten)]
    pub outcome: Outcome<T>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Outcome<T> {
    Success { result: T },
    Failure { error: ErrorCode },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ErrorCode(pub String);

/// Required permissions and alternative grants used by file operations.
#[derive(Clone, Copy, Debug)]
pub struct Access {
    pub required: &'static [Permission],
    pub any_of: &'static [Permission],
}

impl Access {
    pub fn granted(self, mut allows: impl FnMut(Permission) -> bool) -> bool {
        self.required.iter().copied().all(&mut allows)
            && (self.any_of.is_empty() || self.any_of.iter().copied().any(allows))
    }

    pub fn supported(self, runtime: Runtime) -> bool {
        self.granted(|p| p.supported(runtime))
    }
}

macro_rules! operations {
    ($($name:ident $(($payload:ty))? $({$($(#[$attr:meta])* $field:ident : $ty:ty),* $(,)?})?
        => $wire:literal [$($grant:ident),*] $([$($alternative:ident),*])?;)+) => {
        /// Request body with a tagged operation name.
        #[derive(Debug, Deserialize, Serialize)]
        #[serde(tag = "op")]
        pub enum Operation {
            $(#[serde(rename = $wire)] $name $(($payload))? $({$($(#[$attr])* $field: $ty),*})?,)+
        }

        /// Stable identifiers returned by capability discovery.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
        pub enum OperationName { $(#[serde(rename = $wire)] $name,)+ }

        impl Operation {
            pub fn name(&self) -> OperationName {
                match self { $(Self::$name { .. } => OperationName::$name,)+ }
            }
        }

        impl OperationName {
            pub const ALL: &'static [Self] = &[$(Self::$name,)+];
            pub const fn access(self) -> Access {
                match self {
                    $(Self::$name => Access {
                        required: &[$(Permission::$grant),*],
                        any_of: &[$($(Permission::$alternative),*)?],
                    },)+
                }
            }
        }
    };
}

operations! {
    Capabilities => "capabilities" [];
    UiDispatch => "ui_dispatch" [];
    Preferences => "preferences" [];
    IndexStatus => "index_status" [];
    IndexEnable => "index_enable" [EnableIndex];
    OpenSearchSettings => "open_search_settings" [OpenSearchSettings];
    Search(SearchQuery) => "search" [Search];
    CancelSearch {
        request_id: u64,
    } => "cancel_search" [Search];
    Media(media::Request) => "media" [FileMedia];
    PreviewAttach {
        parent_hwnd: String,
    } => "preview_attach" [EmbeddedPreview];
    PreviewSet {
        preview_id: u64,
        path: Option<String>,
    } => "preview_set" [EmbeddedPreview];
    PreviewResize {
        preview_id: u64,
    } => "preview_resize" [EmbeddedPreview];
    PreviewClose {
        preview_id: u64,
    } => "preview_close" [EmbeddedPreview];
    WorkspaceState => "workspace_state" [WorkspaceState];
    WorkspaceSubscribe => "workspace_subscribe" [WorkspaceState];
    WorkspaceUnsubscribe => "workspace_unsubscribe" [WorkspaceState];
    ShowConfirmation(dialog::ConfirmationRequest) => "show_confirmation" [ShowConfirmation];
    PromptText(dialog::TextRequest) => "prompt_text" [PromptText];
    RenameFormPreview(form::Preview) => "rename_form_preview" [Selection, FileRename];
    ShowNotification(notice::Request) => "show_notification" [ShowNotification];
    OpenView(view::Open) => "open_view" [PluginViews];
    UpdateView(view::Update) => "update_view" [PluginViews];
    CloseView(view::Handle) => "close_view" [PluginViews];
    OpenIndexPicker(picker::Open) => "open_index_picker" [IndexPicker];
    Applications => "applications" [ApplicationCatalog];
    Displays => "displays" [SearchPopup];
    OpenPopup(popup::Open) => "open_popup" [SearchPopup];
    UpdatePopup(popup::Update) => "update_popup" [SearchPopup];
    ClosePopup(popup::Handle) => "close_popup" [SearchPopup];
    GetState => "get_state" [];
    SetState {
        state: Value,
    } => "set_state" [];
    RunFileCommand {
        invocation: u64,
        operation_id: Option<String>,
        new_name: Option<String>,
        new_names: Option<Vec<String>>,
    } => "file_operation" [Selection] [FileRename, FileCopy, FileMove];
    FileOperationStatus {
        operation_id: String,
    } => "file_operation_status" [Selection] [FileRename, FileCopy, FileMove, FileExport];
    FileTransformBegin {
        invocation: u64,
    } => "file_transform_begin" [Selection, FileRead, FileExport];
    FileTransform {
        session: u64,
        #[serde(flatten)]
        command: transform::Command,
    } => "file_transform" [Selection, FileRead, FileExport];
    FileTransformClose {
        session: u64,
    } => "file_transform_close" [Selection, FileRead, FileExport];
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn v1_operations_keep_wire_format_and_describe_runtime_access() -> serde_json::Result<()> {
        let data = json!({"id":5,"replace_pending":false,"op":"file_transform","session":7,
            "action":"read","source":0,"offset":0,"length":42});
        let request: Request = serde_json::from_value(data.clone())?;
        assert_eq!(serde_json::to_value(request)?, data);
        assert!(OperationName::Media.access().supported(Runtime::Native));
        assert!(!OperationName::Media.access().supported(Runtime::Wasm));
        assert!(
            !OperationName::PreviewAttach
                .access()
                .supported(Runtime::Native)
        );
        assert!(
            !OperationName::PreviewAttach
                .access()
                .supported(Runtime::Wasm)
        );
        assert!(
            !OperationName::FileTransformBegin
                .access()
                .granted(|p| p != Permission::FileRead)
        );
        assert!(
            OperationName::RunFileCommand
                .access()
                .granted(|p| matches!(p, Permission::Selection | Permission::FileRename))
        );
        Ok(())
    }
}
