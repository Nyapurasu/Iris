use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::{env, io};

use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::permissions::Permission;
pub(super) use crate::platform::plugins::plain;

pub(super) const MANIFEST: &str = "plugin.json";
pub(super) const MAX_MANIFEST: u64 = 256 * 1024;
pub(super) const MAX_SETTING_PATHS: usize = 64;
const MAX_FILE_COMMANDS: usize = 32;

#[derive(Clone, Debug, Deserialize)]
pub(super) struct Manifest {
    pub id: String,
    pub name: LocalizedText,
    pub version: String,
    #[serde(default)]
    pub author: String,
    pub architecture: String,
    pub api_version: u32,
    pub library: String,
    #[serde(default)]
    pub runtime: Runtime,
    #[serde(default)]
    pub permissions: BTreeSet<Permission>,
    #[serde(default)]
    pub commands: Vec<Command>,
    #[serde(default)]
    pub global_shortcut: Option<GlobalShortcut>,
    #[serde(default)]
    pub settings: Vec<Setting>,
    #[serde(default)]
    pub settings_groups: Vec<SettingsGroup>,
    pub command_form: Option<CommandForm>,
}

#[derive(Clone, Debug, Deserialize)]
pub(super) struct CommandForm {
    pub command: String,
    pub title: LocalizedText,
    pub submit: LocalizedText,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(untagged)]
pub(super) enum LocalizedText {
    Plain(String),
    Translations(BTreeMap<String, String>),
}

impl From<String> for LocalizedText {
    fn from(value: String) -> Self {
        Self::Plain(value)
    }
}

#[cfg(test)]
impl From<&str> for LocalizedText {
    fn from(value: &str) -> Self {
        Self::Plain(value.to_owned())
    }
}

impl LocalizedText {
    pub(super) fn current(&self) -> &str {
        self.resolve(&rust_i18n::locale())
    }

    fn resolve(&self, locale: &str) -> &str {
        match self {
            Self::Plain(text) => text,
            Self::Translations(text) => text
                .get(locale)
                .or_else(|| locale.split_once('-').and_then(|(base, _)| text.get(base)))
                .or_else(|| text.get("en"))
                .map_or("", String::as_str),
        }
    }

    fn valid(&self, check: impl Fn(&str) -> bool) -> bool {
        match self {
            Self::Plain(text) => check(text),
            Self::Translations(text) => {
                text.contains_key("en")
                    && text.keys().all(|locale| {
                        !locale.is_empty()
                            && locale.len() <= 32
                            && locale
                                .bytes()
                                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
                    })
                    && text.values().all(|value| check(value))
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum SettingIcon {
    Bolt,
    Clock,
    EyeOff,
    File,
    Folder,
    Font,
    Open,
    Plus,
    Power,
    Preview,
    Restore,
    Search,
    #[default]
    Settings,
    Sort,
    Theme,
    ViewList,
    Window,
    WindowStart,
}

#[derive(Clone, Debug, Deserialize)]
pub(super) struct SettingsGroup {
    pub id: String,
    pub title: Option<LocalizedText>,
    pub rows: Vec<SettingsRow>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(untagged)]
pub(super) enum SettingsRow {
    Setting(String),
    Actions {
        label: LocalizedText,
        description: Option<LocalizedText>,
        #[serde(default)]
        icon: SettingIcon,
        actions: Vec<String>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub(super) struct GlobalShortcut {
    pub command: String,
    pub setting: String,
    #[serde(default)]
    pub enabled_setting: Option<String>,
}

pub(super) use iris_plugin_api::request::Runtime;

#[derive(Clone, Debug, Deserialize)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent manifest flags kept flat for compatibility"
)]
pub(super) struct Command {
    pub id: String,
    pub label: LocalizedText,
    #[serde(default)]
    pub tray: bool,
    #[serde(default)]
    pub context_menu: bool,
    #[serde(default)]
    pub toolbar: bool,
    #[serde(default)]
    pub file_operation: Option<super::file_operations::Kind>,
    #[serde(default)]
    pub batch: bool,
}

#[derive(Clone, Debug, Deserialize)]
pub(super) struct Setting {
    pub id: String,
    pub label: LocalizedText,
    #[serde(default)]
    pub description: Option<LocalizedText>,
    pub placeholder: Option<LocalizedText>,
    #[serde(default)]
    pub insertions: Vec<TextInsertion>,
    #[serde(default)]
    pub icon: SettingIcon,
    #[serde(default)]
    pub visible_when: BTreeMap<String, Value>,
    #[serde(flatten)]
    pub kind: SettingKind,
}

#[derive(Clone, Debug, Deserialize)]
pub(super) struct TextInsertion {
    pub label: LocalizedText,
    pub text: String,
}

impl Setting {
    pub(super) fn visible(&self, values: &BTreeMap<String, Value>) -> bool {
        self.visible_when
            .iter()
            .all(|(id, expected)| values.get(id) == Some(expected))
    }

    pub(super) fn description(&self) -> Option<&str> {
        self.description
            .as_ref()
            .map(LocalizedText::current)
            .filter(|text| !text.is_empty())
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum PathPicker {
    #[default]
    Any,
    File,
    Folder,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(super) enum SettingKind {
    Toggle {
        default: bool,
    },
    Choice {
        default: String,
        choices: Vec<Choice>,
    },
    Text {
        default: String,
    },
    Shortcut {
        default: String,
    },
    Display {
        default: String,
    },
    Integer {
        default: i32,
        min: i32,
        max: i32,
    },
    PathList {
        #[serde(default)]
        default: Vec<String>,
        #[serde(default)]
        picker: PathPicker,
        remove_label: Option<LocalizedText>,
    },
    Button {
        command: String,
        caption: Option<LocalizedText>,
    },
}

#[derive(Clone, Debug, Deserialize)]
pub(super) struct Choice {
    pub value: String,
    pub label: LocalizedText,
}

impl SettingKind {
    pub(super) fn default_value(&self) -> Option<Value> {
        match self {
            Self::Toggle { default } => Some(Value::Bool(*default)),
            Self::Choice { default, .. }
            | Self::Text { default }
            | Self::Shortcut { default }
            | Self::Display { default } => Some(Value::String(default.clone())),
            Self::Integer { default, .. } => Some(Value::from(*default)),
            Self::PathList { default, .. } => Some(serde_json::json!(default)),
            Self::Button { .. } => None,
        }
    }

    pub(super) fn accepts(&self, value: &Value) -> bool {
        match self {
            Self::Toggle { .. } => value.is_boolean(),
            Self::Choice { choices, .. } => value
                .as_str()
                .is_some_and(|value| choices.iter().any(|choice| choice.value == value)),
            Self::Text { .. } => value.as_str().is_some_and(|value| value.len() <= 4096),
            Self::Shortcut { .. } => value.as_str().is_some_and(super::hotkeys::valid_setting),
            Self::Display { .. } => value.as_str().is_some_and(|value| {
                !value.is_empty() && value.len() <= 512 && !value.contains('\0')
            }),
            Self::Integer { min, max, .. } => value
                .as_i64()
                .is_some_and(|value| (i64::from(*min)..=i64::from(*max)).contains(&value)),
            Self::PathList { .. } => value.as_array().is_some_and(|paths| {
                let mut keys = BTreeSet::new();
                paths.len() <= MAX_SETTING_PATHS
                    && paths.iter().all(|path| {
                        path.as_str()
                            .and_then(setting_path_key)
                            .is_some_and(|key| keys.insert(key))
                    })
            }),
            Self::Button { .. } => false,
        }
    }
}

pub(super) fn setting_path_key(value: &str) -> Option<String> {
    let path = Path::new(value);
    (value.len() <= 4096 && !value.contains('\0') && path.is_absolute())
        .then(|| iris_core::path::key(path))
}

impl Manifest {
    pub(super) fn read(dir: &Path) -> io::Result<Self> {
        Self::read_with_digest(dir).map(|(manifest, _)| manifest)
    }

    fn read_with_digest(dir: &Path) -> io::Result<(Self, [u8; 32])> {
        let path = dir.join(MANIFEST);
        plain(&path, false)?;
        let mut bytes = Vec::new();
        File::open(path)?
            .take(MAX_MANIFEST + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX_MANIFEST {
            return Err(invalid("plugin.json exceeds 256 KiB"));
        }
        let manifest: Self = serde_json::from_slice(&bytes)?;
        manifest.validate()?;
        Ok((manifest, Sha256::digest(&bytes).into()))
    }

    fn validate(&self) -> io::Result<()> {
        if !valid_id(&self.id)
            || !self.name.valid(valid_label)
            || self.version.trim().is_empty()
            || !valid_entry(&self.library, self.runtime)
        {
            return Err(invalid(
                "invalid plugin ID, name, version or entry filename",
            ));
        }
        let mut commands = BTreeSet::new();
        let mut file_commands = 0;
        for command in &self.commands {
            if !valid_id(&command.id)
                || !command.label.valid(valid_label)
                || !commands.insert(command.id.as_str())
            {
                return Err(invalid("invalid or duplicate command"));
            }
            if command.file_operation.is_some_and(|kind| {
                !(command.context_menu || command.toolbar)
                    || !self.permissions.contains(&Permission::Selection)
                    || !self.permissions.contains(&kind.permission())
                    || (kind == crate::plugins::file_operations::Kind::Transform
                        && !self.permissions.contains(&Permission::FileRead))
            }) {
                return Err(invalid(
                    "file command requires its operation and selection permissions",
                ));
            }
            if command.batch && command.file_operation.is_none() {
                return Err(invalid("a batch command requires a file operation"));
            }
            if command.context_menu || command.toolbar {
                file_commands += 1;
                if file_commands > MAX_FILE_COMMANDS
                    || !self.name.valid(valid_menu_label)
                    || !command.label.valid(valid_menu_label)
                {
                    return Err(invalid("invalid file command or label"));
                }
            }
        }
        if let Some(shortcut) = &self.global_shortcut
            && (!self.permissions.contains(&Permission::GlobalShortcut)
                || !commands.contains(shortcut.command.as_str())
                || !self.settings.iter().any(|setting| {
                    setting.id == shortcut.setting
                        && matches!(setting.kind, SettingKind::Shortcut { .. })
                })
                || shortcut.enabled_setting.as_ref().is_some_and(|id| {
                    !self.settings.iter().any(|setting| {
                        setting.id == *id && matches!(setting.kind, SettingKind::Toggle { .. })
                    })
                }))
        {
            return Err(invalid("invalid global shortcut command or setting"));
        }
        if let Some(form) = &self.command_form
            && (!form.title.valid(valid_label)
                || !form.submit.valid(valid_menu_label)
                || !self.commands.iter().any(|command| {
                    command.id == form.command
                        && !command.tray
                        && (command.context_menu || command.toolbar)
                        && (command.file_operation.is_none()
                            || (command.file_operation
                                == Some(super::file_operations::Kind::Rename)
                                && command.batch))
                })
                || self.settings.is_empty()
                || self.settings.iter().any(|setting| {
                    !matches!(
                        setting.kind,
                        SettingKind::Toggle { .. }
                            | SettingKind::Choice { .. }
                            | SettingKind::Text { .. }
                            | SettingKind::Integer { .. }
                    )
                }))
        {
            return Err(invalid("invalid plugin command form"));
        }
        self.validate_settings(&commands)
    }

    fn validate_settings(&self, commands: &BTreeSet<&str>) -> io::Result<()> {
        let mut settings = BTreeMap::new();
        for setting in &self.settings {
            if !valid_id(&setting.id)
                || !setting.label.valid(valid_label)
                || !valid_description(setting.description.as_ref())
                || settings.insert(setting.id.as_str(), setting).is_some()
            {
                return Err(invalid("invalid or duplicate setting"));
            }
            match &setting.kind {
                SettingKind::Button { command, caption }
                    if !commands.contains(command.as_str())
                        || caption
                            .as_ref()
                            .is_some_and(|label| !label.valid(valid_label)) =>
                {
                    return Err(invalid("invalid settings command or caption"));
                }
                SettingKind::PathList {
                    remove_label: Some(label),
                    ..
                } if !label.valid(valid_label) => {
                    return Err(invalid("invalid path removal label"));
                }
                SettingKind::Choice { default, choices } => {
                    let values = choices.iter().map(|c| &c.value).collect::<BTreeSet<_>>();
                    if values.len() != choices.len()
                        || !values.contains(default)
                        || choices
                            .iter()
                            .any(|choice| !choice.label.valid(valid_label))
                    {
                        return Err(invalid("invalid choice setting"));
                    }
                }
                SettingKind::Integer { .. }
                | SettingKind::PathList { .. }
                | SettingKind::Display { .. }
                    if !setting
                        .kind
                        .default_value()
                        .is_some_and(|value| setting.kind.accepts(&value)) =>
                {
                    return Err(invalid("invalid integer, path list or display default"));
                }
                SettingKind::Shortcut { default } if !super::hotkeys::valid_setting(default) => {
                    return Err(invalid("invalid default shortcut"));
                }
                _ => {}
            }
        }
        self.validate_layout(&settings)
    }

    fn validate_layout(&self, settings: &BTreeMap<&str, &Setting>) -> io::Result<()> {
        for setting in &self.settings {
            if setting.placeholder.as_ref().is_some_and(|text| {
                !matches!(
                    setting.kind,
                    SettingKind::Text { .. } | SettingKind::Integer { .. }
                ) || !text.valid(valid_menu_label)
            }) {
                return Err(invalid("invalid plugin field placeholder"));
            }
            if !setting.insertions.is_empty()
                && (!matches!(setting.kind, SettingKind::Text { .. })
                    || setting.insertions.len() > 8
                    || setting.insertions.iter().any(|insertion| {
                        !insertion.label.valid(valid_menu_label)
                            || !valid_menu_label(&insertion.text)
                    }))
            {
                return Err(invalid("invalid plugin text insertions"));
            }
            if setting.visible_when.iter().any(|(id, value)| {
                id == &setting.id
                    || !settings.get(id.as_str()).is_some_and(|other| {
                        (value.is_boolean() || value.is_string() || value.is_i64())
                            && other.kind.accepts(value)
                    })
            }) {
                return Err(invalid("invalid settings visibility condition"));
            }
        }

        let mut groups = BTreeSet::new();
        let mut placed = BTreeSet::new();
        for group in &self.settings_groups {
            if !valid_id(&group.id)
                || !groups.insert(group.id.as_str())
                || group.rows.is_empty()
                || group
                    .title
                    .as_ref()
                    .is_some_and(|title| !title.valid(valid_label))
            {
                return Err(invalid("invalid settings group"));
            }
            for row in &group.rows {
                let (ids, actions) = match row {
                    SettingsRow::Setting(id) => (std::slice::from_ref(id), false),
                    SettingsRow::Actions {
                        label,
                        description,
                        actions,
                        ..
                    } => {
                        if !label.valid(valid_label)
                            || !valid_description(description.as_ref())
                            || !(1..=3).contains(&actions.len())
                        {
                            return Err(invalid("invalid settings action row"));
                        }
                        (actions.as_slice(), true)
                    }
                };
                if ids.iter().any(|id| {
                    !placed.insert(id.as_str())
                        || !settings.get(id.as_str()).is_some_and(|setting| {
                            !actions
                                || matches!(
                                    setting.kind,
                                    SettingKind::Button { .. }
                                        | SettingKind::PathList {
                                            picker: PathPicker::File | PathPicker::Folder,
                                            ..
                                        }
                                )
                        })
                }) {
                    return Err(invalid("invalid or repeated setting in a group"));
                }
            }
        }
        Ok(())
    }

    pub(super) fn compatibility(&self) -> Result<(), String> {
        if self.permissions.contains(&Permission::Unknown) {
            return Err("This package requires an unsupported permission".into());
        }
        let version = match self.runtime {
            Runtime::Native => iris_plugin_api::process::VERSION,
            Runtime::Wasm => iris_plugin_api::ABI_VERSION,
        };
        if self.api_version != version {
            return Err(format!(
                "Plugin API v{} is required. This build provides v{}.",
                self.api_version, version
            ));
        }
        let architecture = match self.runtime {
            Runtime::Native => env::consts::ARCH,
            Runtime::Wasm => "wasm32",
        };
        if self.architecture != architecture {
            return Err(format!(
                "The plugin targets {}. This build targets {}.",
                self.architecture, architecture
            ));
        }
        Ok(())
    }
}

fn valid_label(value: &str) -> bool {
    !value.trim().is_empty() && value.len() <= 1024 && !value.chars().any(char::is_control)
}

fn valid_description(text: Option<&LocalizedText>) -> bool {
    text.is_none_or(|text| text.valid(|value| value.len() <= 4096 && !value.contains('\0')))
}

fn valid_menu_label(value: &str) -> bool {
    !value.trim().is_empty()
        && value.chars().count() <= 80
        && !value.chars().any(|ch| {
            ch.is_control() || matches!(ch, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
}

pub(super) fn valid_id(value: &str) -> bool {
    let bytes = value.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 96
        && bytes[0].is_ascii_lowercase()
        && bytes[bytes.len() - 1].is_ascii_alphanumeric()
        && bytes
            .iter()
            .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.'))
        && !bytes.split(|b| *b == b'.').any(<[u8]>::is_empty)
        && !reserved_name(value)
}

fn reserved_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or_default();
    let stem = stem.to_ascii_lowercase();
    matches!(stem.as_str(), "con" | "prn" | "aux" | "nul")
        || (stem.len() == 4
            && (stem.starts_with("com") || stem.starts_with("lpt"))
            && stem.as_bytes()[3].is_ascii_digit())
}

fn valid_entry(value: &str, runtime: Runtime) -> bool {
    value.len() <= 120
        && Path::new(value)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case(runtime.extension()))
        && value
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
        && !reserved_name(value)
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

#[derive(Clone)]
pub(super) struct Installed {
    pub directory: PathBuf,
    pub manifest: Manifest,
    pub package: String,
}

impl Installed {
    pub(super) fn inspect(directory: PathBuf, id: &str) -> io::Result<Self> {
        plain(&directory, true)?;
        let (manifest, digest) = Manifest::read_with_digest(&directory)?;
        if manifest.id != id {
            return Err(invalid("directory name must match plugin ID"));
        }
        let package = package_digest(&directory, &manifest, digest)?.0;
        Ok(Self {
            directory,
            manifest,
            package,
        })
    }

    pub(super) fn verified_entry(&self) -> io::Result<Vec<u8>> {
        plain(&self.directory, true)?;
        let (manifest, digest) = Manifest::read_with_digest(&self.directory)?;
        let (identity, bytes) = package_digest(&self.directory, &manifest, digest)?;
        if identity != self.package {
            return Err(invalid("plugin package changed since discovery"));
        }
        Ok(bytes)
    }
}

fn package_digest(
    dir: &Path,
    manifest: &Manifest,
    manifest_digest: [u8; 32],
) -> io::Result<(String, Vec<u8>)> {
    let path = dir.join(&manifest.library);
    plain(&path, false)?;
    let mut file = File::open(path)?.take(manifest.runtime.byte_limit() + 1);
    let mut digest = Sha256::new();
    digest.update(manifest_digest);
    let mut bytes = Vec::new();
    let length = match manifest.runtime {
        Runtime::Native => {
            let mut length = 0;
            let mut buffer = [0; 8192];
            loop {
                let count = file.read(&mut buffer)?;
                if count == 0 {
                    break;
                }
                digest.update(&buffer[..count]);
                length += count as u64;
            }
            length
        }
        Runtime::Wasm => {
            let length = file.read_to_end(&mut bytes)?;
            digest.update(&bytes);
            length as u64
        }
    };
    if length > manifest.runtime.byte_limit() {
        return Err(invalid("plugin entry exceeds the size limit"));
    }
    Ok((iris_core::format::hex(&digest.finalize()), bytes))
}

#[derive(Default)]
pub(super) struct Scan {
    pub plugins: Vec<Installed>,
    pub errors: Vec<(String, String)>,
    pub rollback: BTreeSet<String>,
}

pub(super) fn discover(root: &Path) -> io::Result<Scan> {
    let mut scan = Scan::default();
    let entries = match fs::read_dir(root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(scan),
        Err(error) => return Err(error),
    };
    plain(root, true)?;
    for entry in entries {
        let entry = entry?;
        let Some(id) = entry
            .file_name()
            .into_string()
            .ok()
            .filter(|name| valid_id(name))
        else {
            continue;
        };
        let folder = entry.path();
        if super::package::can_rollback(&folder) {
            scan.rollback.insert(id.clone());
        }
        match super::package::inspect(&folder, &id) {
            Ok(plugin) => scan.plugins.push(plugin),
            Err(error) => scan.errors.push((id, error.to_string())),
        }
    }
    scan.plugins
        .sort_by(|a, b| a.manifest.id.cmp(&b.manifest.id));
    scan.errors.sort();
    Ok(scan)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_and_libraries_cannot_escape_the_plugin_directory() {
        for bad in [
            "..", "../arke", "a/b", "a\\b", "a:", "ab.", "a..b", "con.data", "com1.x",
        ] {
            assert!(!valid_id(bad), "{bad}");
        }
        for bad in [
            "../iris.exe",
            "C:plugin.exe",
            "nul.exe",
            "fake.exe:stream",
            "fake.dll",
        ] {
            assert!(!valid_entry(bad, Runtime::Native), "{bad}");
        }
        assert!(valid_id("org.example-start"));
        assert!(valid_entry("arke_extension.exe", Runtime::Native));
    }

    #[test]
    fn native_plugin_requires_process_protocol_v1() {
        let mut manifest: Manifest = serde_json::from_value(serde_json::json!({
            "id": "org.arke.test", "name": "Test plugin", "version": "1.0.0",
            "runtime": "native", "architecture": env::consts::ARCH,
            "api_version": 1, "library": "test.exe"
        }))
        .unwrap();
        assert!(manifest.compatibility().is_ok());
        manifest.api_version = 2;
        assert!(manifest.compatibility().is_err());
    }

    #[test]
    fn plugin_manifest_checks_integer_and_path_list_defaults() {
        use serde_json::json;
        let mut manifest: Manifest = serde_json::from_value(json!({
            "id": "org.arke.test", "name": "Test plugin", "version": "1.0.0",
            "architecture": env::consts::ARCH, "api_version": iris_plugin_api::process::VERSION, "library": "test.exe"
        }))
        .unwrap();
        let setting = |mut data: Value| {
            data["id"] = json!("setting");
            data["label"] = json!("Test setting");
            serde_json::from_value::<Setting>(data).unwrap()
        };
        assert!(manifest.validate().is_ok(), "manifest without new settings");
        for invalid in [
            json!({"type":"integer", "min":1, "max":3, "default":4}),
            json!({"type":"integer", "min":3, "max":1, "default":2}),
            json!({"type":"path_list", "default":["relative.txt"]}),
            json!({"type":"path_list", "default":[r"C:\Work", "c:/work/"]}),
        ] {
            manifest.settings = vec![setting(invalid)];
            assert!(manifest.validate().is_err());
        }
        manifest.settings = vec![
            setting(json!({"type":"integer", "min":-1, "max":3, "default":0})),
            Setting {
                id: "paths".to_owned(),
                ..setting(json!({"type":"path_list", "default":[r"C:\Work"]}))
            },
        ];
        assert!(manifest.validate().is_ok());
    }

    #[test]
    fn command_form_requires_an_unprivileged_file_command_and_input_placeholders() {
        let mut manifest: Manifest = serde_json::from_str(include_str!(
            "../../../../examples/batch-rename/plugin.json"
        ))
        .unwrap();
        assert!(manifest.validate().is_ok());
        let form = manifest.command_form.as_mut().unwrap();
        let original = std::mem::replace(&mut form.command, "apply".into());
        assert!(manifest.validate().is_err());
        manifest.command_form.as_mut().unwrap().command = original;
        manifest
            .settings
            .iter_mut()
            .find(|setting| setting.id == "mode")
            .unwrap()
            .placeholder = Some("Choose a mode".into());
        assert!(manifest.validate().is_err());
    }

    #[test]
    fn only_text_fields_accept_bounded_single_line_insertions() {
        let mut manifest: Manifest = serde_json::from_str(include_str!(
            "../../../../examples/batch-rename/plugin.json"
        ))
        .unwrap();
        let template = manifest
            .settings
            .iter()
            .position(|setting| setting.id == "template")
            .unwrap();
        let first = manifest.settings[template].insertions[0].clone();
        manifest.settings[template].insertions = vec![first.clone(); 9];
        assert!(manifest.validate().is_err());
        manifest.settings[template].insertions = vec![TextInsertion {
            text: "\n".to_owned(),
            ..first.clone()
        }];
        assert!(manifest.validate().is_err());
        manifest.settings[template].insertions = vec![first.clone()];
        assert!(manifest.validate().is_ok());
        let number = manifest
            .settings
            .iter_mut()
            .find(|setting| setting.id == "start")
            .unwrap();
        number.insertions.push(first);
        assert!(manifest.validate().is_err());
    }

    #[test]
    fn launcher_settings_manifest_accepts_all_seven_languages_and_rejects_invalid_layout() {
        use serde_json::json;
        let launcher = include_str!("../../../../examples/launcher/plugin.json");
        let mut manifest: Manifest = serde_json::from_str(launcher).unwrap();
        manifest.validate().unwrap();
        assert!(manifest.global_shortcut.is_some());
        assert!(manifest.commands.iter().all(|command| !command.tray));
        assert_eq!(manifest.name.resolve("en"), "Iris Launcher");
        assert_eq!(manifest.name.resolve("zh-CN"), "Iris 启动台");
        assert_eq!(manifest.name.resolve("zh-TW"), "Iris 啟動台");
        assert_eq!(manifest.name.resolve("de-DE"), "Iris Starter");
        assert_eq!(manifest.name.resolve("fr-FR"), "Iris Launcher");
        for setting in &manifest.settings {
            let LocalizedText::Translations(label) = &setting.label else {
                panic!("missing localization for {}", setting.id);
            };
            for locale in ["en", "zh-CN", "zh-TW", "ja", "de", "es", "pt-BR"] {
                assert!(label.contains_key(locale), "{} lacks {locale}", setting.id);
            }
        }

        manifest.settings_groups[0]
            .rows
            .push(SettingsRow::Setting("enabled".into()));
        assert!(manifest.validate().is_err(), "a setting only appears once");
        manifest.settings_groups[0].rows.pop();
        let secondary = manifest
            .settings
            .iter_mut()
            .find(|s| s.id == "pinyin_layout")
            .unwrap();
        secondary
            .visible_when
            .insert("double_pinyin".into(), json!("true"));
        assert!(
            manifest.validate().is_err(),
            "visibility must reference a valid value"
        );
    }
}
