//! User programs are launched directly. File names are individual OS arguments,
//! never interpolated into a shell command line.
use crate::explorer::Explorer;
use gpui::{Context, Window};
use rust_i18n::t;
use serde::{Deserialize, Serialize};
use std::ffi::OsString;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default)]
#[derive(Default)]
pub(crate) struct Command {
    pub(crate) name: String,
    pub(crate) program: PathBuf,
    pub(crate) arguments: String,
    pub(crate) types: String,
    pub(crate) group: String,
}
impl Command {
    pub(crate) fn valid(&self) -> bool {
        !self.name.trim().is_empty()
            && self.program.is_absolute()
            && self
                .program
                .extension()
                .is_some_and(|x| x.eq_ignore_ascii_case("exe"))
            && !iris_core::fs::is_network_path(&self.program)
            && self.arguments.len() <= 4096
            && !self.arguments.contains(['\r', '\n', '\0'])
    }
    pub(crate) fn key(&self) -> u64 {
        let mut hash = std::collections::hash_map::DefaultHasher::new();
        self.hash(&mut hash);
        hash.finish()
    }
    pub(crate) fn applies(&self, files: &[(PathBuf, bool)]) -> bool {
        self.valid()
            && !files.is_empty()
            && files.len() <= 256
            && (files.len() == 1 || !self.arguments.split('|').any(|a| a.trim() == "{path}"))
            && files.iter().all(|(p, dir)| {
                p.is_absolute()
                    && !iris_core::remote::is_remote(p)
                    && (self.types.trim().is_empty()
                        || self.types.split([',', ' ', ';']).any(|kind| {
                            kind == "*"
                                || if *dir {
                                    kind == "folder"
                                } else {
                                    kind == "file"
                                        || p.extension().is_some_and(|e| {
                                            e.eq_ignore_ascii_case(kind.trim_start_matches('.'))
                                        })
                                }
                        }))
            })
    }
    fn args(&self, files: &[(PathBuf, bool)]) -> Vec<OsString> {
        let mut args = Vec::new();
        let mut paths = false;
        for arg in self.arguments.split('|').map(str::trim) {
            match arg {
                "" => {}
                "{paths}" | "{path}" => {
                    paths = true;
                    args.extend(files.iter().map(|(p, _)| p.as_os_str().to_owned()));
                }
                "{folder}" => {
                    paths = true;
                    if let Some((p, dir)) = files.first() {
                        args.push(
                            if *dir {
                                p.as_path()
                            } else {
                                p.parent().unwrap_or_else(|| Path::new(""))
                            }
                            .as_os_str()
                            .to_owned(),
                        );
                    }
                }
                value => args.push(value.into()),
            }
        }
        if !paths {
            args.extend(files.iter().map(|(p, _)| p.as_os_str().to_owned()));
        }
        args
    }
    pub(crate) fn description(&self) -> String {
        format!(
            "{} · {}  {}",
            self.name,
            self.program.display(),
            self.arguments
        )
    }
}

pub(crate) fn confirm(
    key: u64,
    files: Vec<(PathBuf, bool)>,
    window: &mut Window,
    cx: &mut Context<Explorer>,
) {
    let Some(command) = crate::settings::SettingsStore::global(cx)
        .read(cx)
        .settings
        .own_commands
        .iter()
        .find(|c| c.key() == key && c.applies(&files))
        .cloned()
    else {
        return;
    };
    let args = command.args(&files);
    let detail = format!(
        "{}\n{}",
        command.program.display(),
        args.iter()
            .map(|a| a.to_string_lossy())
            .collect::<Vec<_>>()
            .join("\n")
    );
    let answer = window.prompt(
        gpui::PromptLevel::Warning,
        &command.name,
        Some(&detail),
        &[
            gpui::PromptButton::ok(t!("menu.open").into_owned()),
            gpui::PromptButton::cancel(t!("confirm.cancel").into_owned()),
        ],
        cx,
    );
    cx.spawn(async move |this, cx| {
        if answer.await != Ok(0) {
            return;
        }
        let (tx, rx) = flume::bounded(1);
        crate::explorer::spawn_thread("own-command", move || {
            let result = std::process::Command::new(command.program)
                .args(args)
                .spawn()
                .map(|_| ());
            let _ = tx.send(result);
        });
        if let Ok(Err(e)) = rx.recv_async().await {
            let _ = this.update(cx, |view, cx| {
                view.notice.text = Some(e.to_string());
                cx.notify();
            });
        }
    })
    .detach();
}

#[test]
fn user_program_receives_separate_arguments_and_respects_filters() {
    let mut cmd = Command {
        name: "Open".into(),
        program: r"C:\tools\viewer.exe".into(),
        arguments: "--open|{paths}".into(),
        types: "png".into(),
        ..Command::default()
    };
    let files = vec![
        (PathBuf::from(r"C:\a & b.PNG"), false),
        (PathBuf::from(r"C:\c.png"), false),
    ];
    assert!(cmd.applies(&files));
    assert_eq!(
        cmd.args(&files),
        vec![
            OsString::from("--open"),
            files[0].0.clone().into_os_string(),
            files[1].0.clone().into_os_string()
        ]
    );
    cmd.arguments = "{path}".into();
    assert!(!cmd.applies(&files));
    cmd.program = "relative.exe".into();
    assert!(!cmd.valid());
}

#[test]
fn placement_import_requires_explicit_program_selection() {
    let current = crate::settings::Settings::default();
    let mut imported = current.clone();
    let command = Command {
        name: "Open".to_owned(),
        program: PathBuf::from(r"C:\Tools\viewer.exe"),
        ..Command::default()
    };
    imported.own_commands.push(command.clone());
    let offered = current.offered_by(&imported);
    let mut settings = current.imported(imported);
    assert!(settings.own_commands.is_empty());
    settings.take_programs(offered);
    assert_eq!(settings.own_commands, [command]);
}
