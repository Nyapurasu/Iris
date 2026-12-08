//! Host side of the official archive component.

pub(crate) mod edit_cleanup;

use std::path::Path;
use std::sync::atomic::AtomicBool;

use gpui::App;
use iris_core::archive::ArchiveKind;
use rust_i18n::t;

use crate::extensions::{self, Component};

pub(crate) use iris_core::archive::{
    ArchiveError, CompressOptions, CompressSummary, ExtractOptions, ExtractProgress,
    ExtractSummary, archive_kind, folder_name_for,
};

#[cfg(test)]
pub(crate) use iris_archive_component::engine::{
    add_files, compress, delete_members as core_delete_members, extract, list, list_path,
    list_path_with_password, move_members,
};
#[cfg(not(test))]
pub(crate) use native::{
    add_files, compress, delete_members, extract, list, list_path, list_path_with_password,
    move_members,
};

/// The system RAR backend reports encryption but cannot accept a password.
pub(crate) fn password_error(kind: ArchiveKind, error: ArchiveError) -> ArchiveError {
    if kind == ArchiveKind::Rar
        && matches!(error, ArchiveError::Encrypted | ArchiveError::WrongPassword)
    {
        ArchiveError::Component {
            message: t!("archive.rar_encryption").into_owned(),
            unsupported: true,
        }
    } else {
        error
    }
}

pub(crate) fn available(cx: &App) -> bool {
    let local = extensions::status(Component::ArchiveTools, cx).local;
    cfg!(test)
        || (!local.damaged
            && local
                .installed
                .is_some_and(|r| r.compatible(Component::ArchiveTools)))
}

pub(crate) fn can_browse(path: &Path) -> bool {
    !iris_core::remote::is_remote(path)
        && path
            .file_name()
            .and_then(|name| archive_kind(&name.to_string_lossy()))
            .is_some()
        && Component::ArchiveTools
            .payload()
            .is_ok_and(|path| path.is_some())
}

/// Check before opening a remote stream, which can download data even if no decoder is loaded.
pub(crate) fn remote_preview_ready() -> bool {
    cfg!(test)
        || Component::ArchiveTools
            .payload()
            .is_ok_and(|path| path.is_some())
}

pub(crate) fn reset() {
    #[cfg(not(test))]
    native::reset();
}

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub(crate) struct NameEncoding(pub(crate) u32);

impl NameEncoding {
    // Code pages shown by WinRAR's Name encoding menu.
    pub(crate) const OPTIONS: &[(u32, &str)] = &[
        (0, "System"),
        (65001, "UTF-8"),
        (1252, "1252 · Western European"),
        (437, "437 · United States"),
        (866, "866 · Russian"),
        (874, "874 · Thai"),
        (932, "932 · Shift JIS"),
        (936, "936 · GBK"),
        (949, "949 · Korean"),
        (950, "950 · Big5"),
        (1250, "1250 · Central European"),
        (1251, "1251 · Cyrillic"),
        (1253, "1253 · Greek"),
        (1254, "1254 · Turkish"),
        (1255, "1255 · Hebrew"),
        (1256, "1256 · Arabic"),
        (1257, "1257 · Baltic"),
        (1258, "1258 · Vietnamese"),
    ];
    pub(crate) fn decode(self, shell: &dyn crate::shell::Shell, bytes: &[u8]) -> String {
        if self.0 == 0 {
            shell.decode_ansi(bytes)
        } else {
            crate::platform::sys::decode_code_page(bytes, self.0)
        }
    }
}

#[cfg(not(test))]
pub(super) use native::Editor;
#[cfg(test)]
pub(crate) struct Editor;
#[cfg(test)]
#[expect(
    clippy::unnecessary_wraps,
    clippy::unused_self,
    reason = "the test editor has the same interface as the component handle"
)]
impl Editor {
    fn acquire() -> Result<Self, ArchiveError> {
        Ok(Self)
    }
    fn maintenance() -> Result<Self, ArchiveError> {
        Ok(Self)
    }
    pub(crate) fn call(
        &self,
        r: EditRequest,
        c: &AtomicBool,
        d: &(dyn Fn(&[u8]) -> String + Sync),
    ) -> Result<EditReply, ArchiveError> {
        iris_archive_component::editor_operation(r, c, d)
    }
}
use iris_core::archive::wire::{EditReply, EditRequest, path_to_wire as wire_path};

pub(crate) struct EditCopy {
    pub(crate) engine: Editor,
    _cache_use: Option<std::fs::File>,
    _editing: Option<std::os::windows::io::OwnedHandle>,
    pub(crate) root: std::path::PathBuf,
    pub(crate) watch: edit_cleanup::EditWatch,
    pub(crate) editor: Option<std::os::windows::io::OwnedHandle>,
    pub(crate) path: std::path::PathBuf,
    pub(crate) member: String,
    pub(crate) archive_stamp: Option<(u64, std::time::SystemTime)>,
    pub(crate) original_stamp: (u64, std::time::SystemTime),
    pub(crate) original_digest: [u8; 32],
}

#[expect(
    clippy::too_many_arguments,
    reason = "keeps initialization and its callbacks together"
)]
pub(crate) fn open_member(
    shell: &dyn crate::shell::Shell,
    source: &Path,
    kind: ArchiveKind,
    member: &str,
    encoding: NameEncoding,
    password: Option<&str>,
    writable: bool,
    cancel: &AtomicBool,
    progress: &(dyn Fn(ExtractProgress) + Sync),
) -> Result<Option<EditCopy>, ArchiveError> {
    let invalid = || ArchiveError::Component {
        message: t!("archive.member_unavailable").into_owned(),
        unsupported: false,
    };
    let relative = iris_core::archive::safe_relative_path(member.as_bytes(), &|_| String::new())
        .ok_or_else(invalid)?;
    let stamp = if writable {
        std::fs::metadata(source)
            .ok()
            .and_then(|m| Some((m.len(), m.modified().ok()?)))
    } else {
        None
    };
    let cache_use = use_cache()?;
    let editing = crate::uninstall::busy::Work::Editor.hold();
    let temp = temp_directory("edit-")?;
    let outcome = extract(
        source,
        temp.path(),
        kind,
        &ExtractOptions {
            test_only: false,
            selection: None,
            cancel,
            progress,
            decode_legacy: &|bytes| encoding.decode(shell, bytes),
            password,
            workers: 1,
            member: Some(member),
        },
    )?;
    if outcome.cancelled {
        return Ok(None);
    }
    if outcome.files == 0 {
        return Err(invalid());
    }
    let path = temp.path().join(relative);
    // ShellExecute may hand the path to an existing process and return no process handle.
    let engine = Editor::acquire()?;
    let meta = std::fs::metadata(&path).map_err(|source| ArchiveError::Open {
        path: path.clone(),
        source,
    })?;
    let original_stamp = (
        meta.len(),
        meta.modified().map_err(|source| ArchiveError::Open {
            path: path.clone(),
            source,
        })?,
    );
    let original_digest = outcome
        .member_digest
        .ok_or_else(|| ArchiveError::Component {
            message: t!("extensions.incompatible").into_owned(),
            unsupported: true,
        })?;
    crate::platform::windows::copy_zone(source, &path);
    let EditReply::Watch(names) = engine.call(
        EditRequest::Record(wire_path(temp.path()), member.into(), original_digest),
        cancel,
        &|_| String::new(),
    )?
    else {
        return Err(invalid());
    };
    let watch = edit_cleanup::EditWatch::start(&path, names);
    let editor = shell.open_tracked(&path).map_err(|error| {
        let _ = std::fs::remove_file(temp.path().with_extension("baseline"));
        ArchiveError::Component {
            message: error.to_string(),
            unsupported: false,
        }
    })?;
    let root = temp.keep();
    Ok(Some(EditCopy {
        engine,
        _cache_use: cache_use,
        _editing: editing,
        root,
        watch,
        editor,
        path,
        member: member.to_owned(),
        archive_stamp: stamp,
        original_stamp,
        original_digest,
    }))
}

pub(crate) fn reap_previous_logons() {
    let root = crate::paths::scratch_dir().join("archive-open");
    if crate::paths::portable_dir().is_some_and(|dir| {
        std::fs::symlink_metadata(dir).map_or(true, |m| {
            use std::os::windows::fs::MetadataExt as _;
            m.file_attributes() & 0x400 != 0
        })
    }) {
        return;
    }
    if std::fs::read_dir(&root).is_ok_and(|mut entries| {
        entries.any(|entry| {
            entry.is_ok_and(|e| {
                let name = e.file_name();
                ["edit-", "member-"].iter().any(|prefix| {
                    iris_core::session_cache::random_suffix(&name.to_string_lossy(), prefix)
                })
            })
        })
    }) && let Ok(_lease) = use_cache()
        && let Ok(engine) = Editor::maintenance()
    {
        let _ = engine.call(EditRequest::Sweep(wire_path(&root)), &false.into(), &|_| {
            String::new()
        });
    }
}

pub(crate) fn purge_cache(
    root: &Path,
    docs: Option<&Path>,
    discard: bool,
) -> std::io::Result<Option<std::path::PathBuf>> {
    use iris_core::archive::wire;
    let Ok(engine) = Editor::maintenance() else {
        // Missing or older component: preserve every unclassified editor document.
        return wire::CACHE.purge(root, docs, discard, |_| Ok(()));
    };
    match engine
        .call(
            EditRequest::Purge(wire_path(root), docs.map(wire_path), discard),
            &false.into(),
            &|_| String::new(),
        )
        .map_err(std::io::Error::other)?
    {
        EditReply::Purged(folder) => Ok(folder.as_deref().map(wire::path_from_wire)),
        _ => Err(std::io::Error::other("Unexpected component reply")),
    }
}

/// Resolves an existing archive file and the member path typed after it.
pub(crate) fn address_archive(
    path: &Path,
    exists_file: impl Fn(&Path) -> bool,
) -> Option<(std::path::PathBuf, String)> {
    for ancestor in path.ancestors() {
        let Some(name) = ancestor.file_name() else {
            continue;
        };
        if archive_kind(&name.to_string_lossy()).is_none() || !exists_file(ancestor) {
            continue;
        }
        let member = path
            .strip_prefix(ancestor)
            .ok()?
            .to_string_lossy()
            .replace('\\', "/");
        if !member.is_empty()
            && iris_core::archive::safe_relative_path(member.as_bytes(), &|_| String::new())
                .is_none()
        {
            return None;
        }
        return Some((ancestor.to_owned(), member));
    }
    None
}

pub(crate) fn use_cache() -> Result<Option<std::fs::File>, ArchiveError> {
    Component::ArchiveTools
        .cache_use()
        .map_err(|e| ArchiveError::Component {
            message: e.to_string(),
            unsupported: false,
        })
}

pub(crate) fn member_directory() -> Result<tempfile::TempDir, ArchiveError> {
    temp_directory("member-")
}

fn temp_directory(prefix: &str) -> Result<tempfile::TempDir, ArchiveError> {
    let temp_root = crate::paths::remote_cache_dir().with_file_name("archive-open");
    std::fs::create_dir_all(&temp_root).map_err(|source| ArchiveError::Create {
        path: temp_root.clone(),
        source,
    })?;
    let temp = tempfile::Builder::new()
        .prefix(prefix)
        .tempdir_in(&temp_root)
        .map_err(|source| ArchiveError::Create {
            path: temp_root,
            source,
        })?;
    Ok(temp)
}

#[cfg(test)]
pub(crate) fn delete_members(
    path: &Path,
    roots: std::collections::HashSet<String>,
    stamp: (u64, std::time::SystemTime),
    cancel: &AtomicBool,
    decode: &(dyn Fn(&[u8]) -> String + Sync),
) -> Result<(), ArchiveError> {
    core_delete_members(path, &roots, stamp, cancel, decode)
}

#[cfg(not(test))]
mod native;
