//! The launcher's result sources, exclusions, matching and history.

use iris_plugin_api::popup::{Application, FileFacts, MenuAction, Row, Target};
use nucleo::{
    Config, Matcher, Utf32Str,
    pattern::{CaseMatching, Normalization, Pattern},
};
use rust_i18n::t;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    cmp::Reverse,
    collections::{BTreeMap, HashMap, HashSet},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Mode {
    #[default]
    Search,
    ExcludeApps,
    Restore,
}

#[derive(Clone, Deserialize)]
pub(super) struct Hit {
    path: PathBuf,
    directory: bool,
    size: u64,
    modified_unix_seconds: Option<f64>,
    #[serde(default)]
    attributes: u32,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Saved {
    pub excluded: Vec<Exclusion>,
    pub history: HashMap<String, Visit>,
}

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Exclusion {
    pub target: Target,
    pub folder: bool,
    pub label: String,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
pub(super) struct Visit {
    score: f64,
    time: u64,
}

impl Visit {
    fn value(self, now: u64) -> f64 {
        self.score * 0.5_f64.powf(now.saturating_sub(self.time) as f64 / (14. * 86_400.))
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

pub(super) fn identity(target: &Target) -> String {
    match target {
        Target::File(path) => path_key(path),
        Target::App(id) => format!("app:{}", id.to_lowercase()),
        Target::System(id) => format!("system:{id}"),
        Target::Callback => String::new(),
    }
}

fn path_key(path: &Path) -> String {
    path.to_string_lossy()
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_lowercase()
}

fn visit_id(identity: &str, query: &str) -> String {
    use sha2::{Digest, Sha256};
    use std::fmt::Write as _;
    let mut digest = Sha256::new();
    digest.update(query.as_bytes());
    digest.update([0]);
    digest.update(identity.as_bytes());
    let mut text = String::with_capacity(64);
    for byte in digest.finalize() {
        let _ = write!(&mut text, "{byte:02x}");
    }
    text
}

impl Saved {
    pub(super) fn remember(&mut self, row: &Row, query: &str) {
        let identity = identity(&row.target);
        let time = now();
        let mut keys = vec![visit_id(&identity, "")];
        if matches!(row.target, Target::File(_)) && !query.trim().is_empty() {
            keys.push(visit_id(&identity, &query.trim().to_lowercase()));
        }
        for key in keys {
            let score = self.history.get(&key).map_or(0., |visit| visit.value(time));
            self.history.insert(
                key,
                Visit {
                    score: score + 1.,
                    time,
                },
            );
        }
        while self.history.len() > 192 {
            if let Some(old) = self
                .history
                .iter()
                .min_by_key(|(_, visit)| visit.time)
                .map(|(key, _)| key.clone())
            {
                self.history.remove(&old);
            }
        }
    }

    pub(super) fn exclude(&mut self, row: &Row) {
        if self.excluded.len() < 64 && !self.excluded.iter().any(|rule| rule.target == row.target) {
            self.excluded.push(Exclusion {
                target: row.target.clone(),
                folder: row.file.is_some_and(|file| file.folder),
                label: row.label.clone(),
            });
        }
    }

    fn hidden(&self, target: &Target) -> bool {
        self.excluded.iter().any(|rule| {
            rule.target == *target
                || (rule.folder
                    && matches!((&rule.target, target),
                (Target::File(folder), Target::File(path)) if under(path, folder)))
        })
    }
}

fn under(path: &Path, parent: &Path) -> bool {
    let base = path_key(parent);
    let name = path_key(path);
    name == base
        || name
            .strip_prefix(&base)
            .is_some_and(|rest| rest.starts_with('\\'))
}

pub(super) struct Preferences(pub BTreeMap<String, Value>);

impl Preferences {
    pub(super) fn flag(&self, key: &str, default: bool) -> bool {
        self.0.get(key).and_then(Value::as_bool).unwrap_or(default)
    }

    pub(super) fn value<'a>(&'a self, key: &str, default: &'a str) -> &'a str {
        self.0.get(key).and_then(Value::as_str).unwrap_or(default)
    }

    pub(super) fn number<T: std::str::FromStr>(&self, key: &str, default: T) -> T {
        self.value(key, "").parse().ok().unwrap_or(default)
    }

    fn excluded_paths(&self, key: &str) -> impl Iterator<Item = &Path> {
        self.0
            .get(key)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(Path::new)
    }

    fn double_pinyin_scheme(&self) -> u8 {
        if self.flag("double_pinyin", false) {
            self.number("pinyin_layout", 2)
        } else {
            0
        }
    }

    pub(super) fn max_results(&self) -> usize {
        self.number("max_results", 0)
    }
}

pub(super) struct Search<'a> {
    pub mode: Mode,
    pub preferences: &'a Preferences,
    pub saved: &'a Saved,
    pub apps: &'a [Application],
    pub hits: &'a [Hit],
    pub query: &'a str,
    pub index_status: &'a str,
}

impl Search<'_> {
    pub(super) fn rows(&self, phonetics: &mut super::phonetic::Cache) -> Vec<Row> {
        let term = self.query.trim();
        if term.is_empty() && self.mode == Mode::Search {
            return Vec::new();
        }
        if self.mode == Mode::Restore {
            return self
                .saved
                .excluded
                .iter()
                .filter(|item| item.label.to_lowercase().contains(&term.to_lowercase()))
                .map(|item| Row {
                    id: 0,
                    label: item.label.clone(),
                    detail: t!("launcher.restore").into_owned(),
                    target: item.target.clone(),
                    file: None,
                    actions: Vec::new(),
                })
                .collect();
        }
        let mut commands = self.command_rows(phonetics, term);
        if self.mode == Mode::Search {
            let mut registered = HashSet::new();
            if self.preferences.flag("apps", true) {
                for app in self.apps {
                    registered.extend(app.path.iter().map(|path| path_key(path)));
                    if Path::new(&app.id).is_absolute() {
                        registered.insert(path_key(Path::new(&app.id)));
                    }
                }
            }
            commands.extend(
                self.hits
                    .iter()
                    .filter_map(|hit| self.file(hit, &registered).map(|row| (row, None))),
            );
        }
        let lower = term.to_lowercase();
        let time = now();
        commands.sort_by_cached_key(|(row, phonetic)| self.priority(row, &lower, time, *phonetic));
        let mut rows: Vec<Row> = commands.into_iter().map(|(row, _)| row).collect();
        let mut seen = HashSet::new();
        rows.retain(|row| seen.insert(identity(&row.target)));
        if self.preferences.max_results() > 0 {
            rows.truncate(self.preferences.max_results());
        }
        if self.mode == Mode::Search
            && self.preferences.flag("files", true)
            && self.index_status == "disabled"
        {
            rows.push(row(
                t!("launcher.enable").into_owned(),
                "",
                Target::Callback,
            ));
        }
        rows
    }

    fn command_rows(
        &self,
        phonetics: &mut super::phonetic::Cache,
        term: &str,
    ) -> Vec<(Row, Option<u8>)> {
        let mut rows = Vec::new();
        if self.mode == Mode::ExcludeApps || self.preferences.flag("apps", true) {
            rows.extend(self.apps.iter().map(|app| {
                row(
                    app.label.clone(),
                    &t!("launcher.app"),
                    Target::App(app.id.clone()),
                )
            }));
        }
        if self.mode == Mode::Search {
            rows.extend(system_rows().into_iter().filter(|row| {
                let Target::System(id) = &row.target else {
                    return false;
                };
                let key = if matches!(
                    id.as_str(),
                    "lock" | "sleep" | "hibernate" | "signout" | "restart" | "shutdown"
                ) {
                    "actions"
                } else {
                    "system_tools"
                };
                self.preferences.flag(key, true)
            }));
        }
        let lower = term.to_lowercase();
        let query = super::phonetic::query(&lower);
        let scheme = self.preferences.double_pinyin_scheme();
        let pattern = Pattern::parse(term, CaseMatching::Ignore, Normalization::Smart);
        let mut matcher = Matcher::new(Config::DEFAULT);
        let mut chars = Vec::new();
        rows.into_iter()
            .filter(|row| !self.saved.hidden(&row.target))
            .filter_map(|row| {
                let phonetic = phonetic_tier(phonetics, &row, query.as_deref(), scheme);
                let accepted = term.is_empty()
                    || phonetic.is_some()
                    || alias_tier(&row, &lower).is_some()
                    || pattern
                        .score(Utf32Str::new(&row.label, &mut chars), &mut matcher)
                        .is_some();
                accepted.then_some((row, phonetic))
            })
            .collect()
    }

    fn file(&self, hit: &Hit, registered: &HashSet<String>) -> Option<Row> {
        let canonical = path_key(&hit.path);
        let target = Target::File(hit.path.clone());
        if self.saved.hidden(&target)
            || self
                .preferences
                .excluded_paths("excluded_files")
                .any(|path| path_key(path) == canonical)
            || self
                .preferences
                .excluded_paths("excluded_folders")
                .any(|folder| under(&hit.path, folder))
            || self.preferences.flag("hide_system", false)
                && (hit.attributes & 4 != 0
                    || std::env::var_os("SystemRoot")
                        .is_some_and(|root| under(&hit.path, Path::new(&root))))
            || registered.contains(&canonical)
        {
            return None;
        }
        let label = hit
            .path
            .file_name()
            .unwrap_or(hit.path.as_os_str())
            .to_string_lossy()
            .into_owned();
        let detail = hit.path.parent().unwrap_or(&hit.path).to_string_lossy();
        let mut row = row(label, &detail, target);
        row.file = Some(FileFacts {
            folder: hit.directory,
            bytes: hit.size,
            modified: hit.modified_unix_seconds,
        });
        Some(row)
    }

    fn priority(
        &self,
        row: &Row,
        query: &str,
        time: u64,
        phonetic: Option<u8>,
    ) -> (bool, Reverse<i32>, u8, Reverse<u64>) {
        let name = row.label.to_lowercase();
        let tier = if name == query {
            0
        } else if name.starts_with(query) {
            1
        } else if name.contains(query) {
            2
        } else {
            3
        };
        let alias = alias_tier(row, query);
        let tier = tier.min(alias.unwrap_or(3)).min(phonetic.unwrap_or(3));
        let native = matches!(row.target, Target::App(_) | Target::System(_));
        let history = |text| {
            if self.preferences.flag("frequent", true) {
                self.saved
                    .history
                    .get(&visit_id(&identity(&row.target), text))
                    .map_or(0., |visit| visit.value(time))
            } else {
                0.
            }
        };
        let score = history("");
        let boost = if native {
            0
        } else {
            ((score * 12.).min(60.) + (history(query) * 24.).min(72.)) as i32
        };
        (
            !(matches!(row.target, Target::System(_)) && (name == query || alias == Some(0))),
            Reverse(i32::from(native) * 50 + [36, 26, 14, 0][usize::from(tier)] + boost),
            tier,
            Reverse(score.to_bits()),
        )
    }
}

fn row(label: String, detail: &str, target: Target) -> Row {
    let actions = if target == Target::Callback {
        Vec::new()
    } else {
        vec![MenuAction {
            id: "exclude".into(),
            label: t!("launcher.exclude").into_owned(),
        }]
    };
    Row {
        id: 0,
        label,
        detail: detail.to_owned(),
        file: None,
        target,
        actions,
    }
}

fn phonetic_tier(
    cache: &mut super::phonetic::Cache,
    row: &Row,
    query: Option<&str>,
    scheme: u8,
) -> Option<u8> {
    let query = query?;
    let aliases = if let Target::System(id) = &row.target {
        system_aliases(id)
    } else {
        ""
    };
    std::iter::once(row.label.as_str())
        .chain(aliases.split('|'))
        .filter_map(|label| cache.get(label, scheme)?.tier(query))
        .min()
}

fn alias_tier(row: &Row, query: &str) -> Option<u8> {
    match &row.target {
        Target::App(id) => {
            let stem = Path::new(id)
                .file_stem()
                .and_then(|stem| stem.to_str())
                .unwrap_or(id);
            let name = format!("{} {stem}", row.label).to_lowercase();
            name.split(|c: char| !c.is_alphanumeric())
                .filter(|part| part.starts_with(query))
                .map(|part| u8::from(part != query))
                .min()
        }
        Target::System(id) => system_aliases(id)
            .split('|')
            .filter(|alias| alias.starts_with(query))
            .map(|alias| u8::from(alias != query))
            .min(),
        _ => None,
    }
}

fn system_rows() -> Vec<Row> {
    let label = t!("launcher.system");
    [
        ("settings", t!("launcher.settings")),
        ("recycle", t!("recycle.title")),
        ("taskmgr", t!("launcher.taskmgr")),
        ("control", t!("launcher.control")),
        ("display", t!("launcher.display")),
        ("network", t!("launcher.network")),
        ("sound", t!("launcher.sound")),
        ("bluetooth", t!("launcher.bluetooth")),
        ("appsfeatures", t!("launcher.apps_features")),
        ("update", t!("launcher.windows_update")),
        ("personalization", t!("launcher.personalization")),
        ("privacy", t!("launcher.privacy")),
        ("storage", t!("launcher.storage")),
        ("time", t!("launcher.time_language")),
        ("power", t!("launcher.power_settings")),
        ("cmd", t!("launcher.cmd")),
        ("powershell", t!("launcher.powershell")),
        ("devmgmt", t!("launcher.devmgmt")),
        ("services", t!("launcher.services")),
        ("regedit", t!("launcher.regedit")),
        ("lock", t!("launcher.lock")),
        ("sleep", t!("launcher.sleep")),
        ("hibernate", t!("launcher.hibernate")),
        ("signout", t!("launcher.signout")),
        ("restart", t!("launcher.restart")),
        ("shutdown", t!("launcher.shutdown")),
    ]
    .into_iter()
    .map(|(id, name)| row(name.into_owned(), &label, Target::System(id.into())))
    .collect()
}

fn system_aliases(key: &str) -> &'static str {
    match key {
        "recycle" => "recycle bin|recycle|trash|回收站|資源回收筒",
        "shutdown" => "shutdown|shut down|power off|关机|關機",
        "restart" => "restart|reboot|重启|重新启动|重啟",
        "lock" => "lock|lock screen|锁屏|锁定|鎖定",
        "sleep" => "sleep|suspend|standby|睡眠|待机|待機",
        "hibernate" => "hibernate|休眠",
        "signout" => "sign out|signout|log off|logoff|logout|注销|登出",
        "sound" => "sound|audio|volume|声音|音量|音效",
        "taskmgr" => "taskmgr|task manager|任务管理器|工作管理員",
        "control" => "control|control panel|控制面板|控制台",
        "display" => "display|screen|resolution|显示|顯示",
        "network" => "network|wifi|ethernet|internet|网络|網路",
        "bluetooth" => "bluetooth|devices|蓝牙|藍牙",
        "appsfeatures" => "apps|programs|uninstall|features|应用和功能|应用程序|應用程式|卸载",
        "update" => "windows update|update|更新",
        "personalization" => "personalization|theme|wallpaper|background|个性化|個人化|主题",
        "privacy" => "privacy|security|隐私|隱私|安全",
        "storage" => "storage|disk|space|存储|儲存",
        "time" => "time|date|language|region|时间|日期|语言|語言",
        "power" => "power|battery|电源|電池|電源",
        "cmd" => "cmd|command prompt|命令提示符|命令提示字元",
        "powershell" => "powershell|terminal|终端|終端",
        "devmgmt" => "devmgmt|device manager|设备管理器|裝置管理員",
        "services" => "services|服务|服務",
        "regedit" => "regedit|registry|注册表|登錄檔",
        _ => "settings|windows settings|设置|設定",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn launcher_desktop_labels_resolve_in_supported_languages() {
        assert_eq!(t!("launcher.shutdown", locale = "zh-CN"), "关机");
        assert_eq!(t!("launcher.shutdown", locale = "zh-TW"), "關機");
        assert_eq!(t!("launcher.shutdown", locale = "en"), "Shut down");
        for row in system_rows() {
            assert!(!row.label.starts_with("launcher."), "{}", row.label);
            assert_ne!(row.label, "recycle.title");
        }
    }

    #[test]
    fn launcher_matches_chinese_apps_and_system_actions() {
        let saved = Saved::default();
        let apps = [Application {
            id: "music".into(),
            label: "QQ音乐".into(),
            path: None,
        }];
        let mut phonetics = super::super::phonetic::Cache::default();
        for double in [false, true] {
            let preferences = Preferences([("double_pinyin".into(), json!(double))].into());
            for (query, target, requires_double) in [
                ("qqyinyue", Target::App("music".into()), false),
                ("qqyy", Target::App("music".into()), false),
                ("chongqi", Target::System("restart".into()), false),
                ("qqyb yt", Target::App("music".into()), true),
                ("isqi", Target::System("restart".into()), true),
            ] {
                let search = Search {
                    mode: Mode::Search,
                    preferences: &preferences,
                    saved: &saved,
                    apps: &apps,
                    hits: &[],
                    query,
                    index_status: "ready",
                };
                assert_eq!(
                    search
                        .rows(&mut phonetics)
                        .iter()
                        .any(|row| row.target == target),
                    !requires_double || double,
                    "{query} with double pinyin {double}"
                );
            }
        }
    }

    #[test]
    fn launcher_exclusions_and_history_are_owned_by_the_plugin() -> serde_json::Result<()> {
        let prefs = Preferences(
            [
                ("excluded_folders".into(), json!([r"C:\No"])),
                ("system_tools".into(), json!(false)),
                ("actions".into(), json!(false)),
            ]
            .into(),
        );
        let mut saved = Saved::default();
        let item = |path: &str| Hit {
            path: PathBuf::from(path),
            directory: false,
            size: 0,
            modified_unix_seconds: None,
            attributes: 0,
        };
        let hits = [
            item(r"C:\No\note.txt"),
            item(r"C:\Good\note-1.txt"),
            item(r"C:\Good\note-2.txt"),
        ];
        let mut phonetics = super::super::phonetic::Cache::default();
        let row = row("note-2.txt".into(), "", Target::File(hits[2].path.clone()));
        saved.remember(&row, "note");
        let search = Search {
            mode: Mode::Search,
            preferences: &prefs,
            saved: &saved,
            apps: &[],
            hits: &hits,
            query: "note",
            index_status: "ready",
        };
        let results = search.rows(&mut phonetics);
        assert_eq!(results.len(), 2);
        assert_eq!(results[0].target, row.target);
        let saved: Saved = serde_json::from_value(serde_json::to_value(saved)?)?;
        assert_eq!(saved.history.len(), 2);
        Ok(())
    }
}
