//! Windows exposes several built-in commands again through AppsFolder and Start menu links.
//! Only merge matching results, so an app's alternate name can still find it on its own.
use super::{Row, Target};
use std::collections::HashMap;
use std::sync::Arc;

/// Filled on the catalog worker. A path alone cannot distinguish shortcuts to different
/// tools hosted by cmd.exe, PowerShell, MMC, Python or the same application.
#[derive(Default)]
pub(super) struct Commands {
    by_id: HashMap<String, String>,
}

impl Commands {
    pub(super) fn index_names(&mut self, rows: &[Row]) {
        for row in rows {
            if let Target::App(id) = &row.target
                && !self.by_id.contains_key(id)
                && let Some(key) = self.key(row).map(str::to_owned)
            {
                self.by_id.insert(id.clone(), key);
            }
        }
    }
    fn identity(path: &str, args: &str) -> String {
        system_tool(path, args).map_or_else(|| format!("{path}\0{args}"), str::to_owned)
    }

    /// A matching name alone is insufficient when both launch targets are known.
    pub(super) fn compatible(&self, id: &str, path: &str, args: &str) -> bool {
        self.by_id
            .get(id)
            .is_none_or(|key| *key == Self::identity(path, args.trim()))
    }

    pub(super) fn record(&mut self, id: &str, target: &str, args: &str) {
        if target.is_empty() {
            return;
        }
        let args = args.trim();
        let path = iris_core::path::key(std::path::Path::new(target));
        let key = Self::identity(&path, args);
        self.by_id.insert(id.to_owned(), key);
    }

    fn key<'a>(&'a self, row: &Row) -> Option<&'a str> {
        match &row.target {
            Target::System(key) => Some(*key),
            Target::App(id) => {
                if id.eq_ignore_ascii_case("Microsoft.Windows.ControlPanel") {
                    return Some("control");
                }
                if id.eq_ignore_ascii_case("windows.immersivecontrolpanel_cw5n1h2txyewy!microsoft.windows.immersivecontrolpanel") {
                    return Some("settings");
                }
                if let Some(key) = self.by_id.get(id) {
                    return Some(key);
                }
                // No link metadata (some packaged apps). Use only exact Windows names,
                // never broad search aliases like "terminal", "power" or "audio".
                match row.label.trim().to_ascii_lowercase().as_str() {
                    "task manager" | "taskmgr.exe" | "taskmgr" | "任务管理器" | "工作管理員" => {
                        Some("taskmgr")
                    }
                    "windows powershell" | "powershell.exe" => Some("powershell"),
                    "command prompt" | "cmd" | "命令提示符" | "命令提示字元" => {
                        Some("cmd")
                    }
                    "control panel" | "控制面板" | "控制台" => Some("control"),
                    "registry editor" | "regedit" | "注册表编辑器" | "登錄編輯程式" => {
                        Some("regedit")
                    }
                    "services" | "服务" | "服務" => Some("services"),
                    "device manager" | "devmgmt" | "设备管理器" | "裝置管理員" => {
                        Some("devmgmt")
                    }
                    "settings" | "windows settings" | "设置" | "設定" => Some("settings"),
                    "recycle bin" | "回收站" | "資源回收筒" => Some("recycle"),
                    _ => None,
                }
            }
            Target::File(_) | Target::SearchSettings => None,
        }
    }
}

fn system_tool(path: &str, args: &str) -> Option<&'static str> {
    static ROOT: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    let windows = ROOT.get_or_init(|| {
        let root = std::env::var_os("SystemRoot").map_or_else(
            || std::path::PathBuf::from(r"C:\Windows"),
            std::path::PathBuf::from,
        );
        iris_core::path::key(&root)
    });
    let path = path
        .strip_prefix(windows)
        .and_then(|p| p.strip_prefix('\\'))
        .unwrap_or(path);
    if path == r"system32\taskmgr.exe" && matches!(args, "" | "/7") {
        return Some("taskmgr");
    }
    if !args.is_empty() {
        return None;
    }
    Some(match path {
        r"system32\control.exe" | "::{5399e694-6ce5-4d6c-8fce-1d8870fdcba0}" => "control",
        r"system32\cmd.exe" => "cmd",
        r"system32\windowspowershell\v1.0\powershell.exe" => "powershell",
        r"system32\devmgmt.msc" => "devmgmt",
        r"system32\services.msc" => "services",
        "regedit.exe" => "regedit",
        "shell:recyclebinfolder" => "recycle",
        "ms-settings:" => "settings",
        "ms-settings:appsfeatures" => "appsfeatures",
        "ms-settings:network" => "network",
        "ms-settings:display" => "display",
        "ms-settings:sound" => "sound",
        "ms-settings:bluetooth" => "bluetooth",
        "ms-settings:windowsupdate" => "update",
        "ms-settings:personalization" => "personalization",
        "ms-settings:privacy" => "privacy",
        "ms-settings:storagesense" => "storage",
        "ms-settings:dateandtime" => "time",
        "ms-settings:powersleep" => "power",
        _ => return None,
    })
}

pub(super) fn collapse(rows: &mut Vec<Arc<Row>>, pinned: usize, commands: &Commands) {
    // Keep the highest ranked slot. Prefer an explicit pin, then the built-in command.
    let mut slots = HashMap::new();
    let mut write = 0;
    for read in 0..rows.len() {
        let row = &rows[read];
        let key = commands.key(row);
        if let Some(key) = key {
            if let Some(&first) = slots.get(key) {
                if first >= pinned && matches!(row.target, Target::System(_)) {
                    rows.swap(first, read);
                }
                continue;
            }
            slots.insert(key, write);
        }
        rows.swap(write, read);
        write += 1;
    }
    rows.truncate(write);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(label: &str, target: Target) -> Arc<Row> {
        Arc::new(Row {
            label: label.into(),
            target,
            file: None,
            detail: String::new(),
        })
    }

    #[test]
    fn keeps_the_best_slot_and_prefers_a_pin_then_system() {
        let app = row(
            "Task Manager",
            Target::App("Microsoft.AutoGenerated.{123}".into()),
        );
        let system = row("任务管理器", Target::System("taskmgr"));
        let file = row("Task Manager", Target::File("Task Manager".into()));
        for pinned in [0, 1] {
            let mut rows = vec![
                Arc::clone(&app),
                Arc::clone(&file),
                Arc::clone(&system),
                row("Taskmgr.exe", Target::App("taskmgr.exe".into())),
            ];
            collapse(&mut rows, pinned, &Commands::default());
            assert_eq!(rows.len(), 2);
            assert!(Arc::ptr_eq(
                &rows[0],
                if pinned == 0 { &system } else { &app }
            ));
            assert!(Arc::ptr_eq(&rows[1], &file));
        }
    }

    #[test]
    fn merges_application_aliases_without_merging_profiles_or_versions() {
        let mut commands = Commands::default();
        let mut rows = Vec::new();
        for (id, path, args) in [
            ("first", r"C:\Tools\App.exe", ""),
            ("alias", r"c:\tools\app.EXE", ""),
            ("profile", r"C:\Tools\App.exe", "--profile A"),
            ("profile-copy", r"C:\Tools\App.exe", "--profile A"),
            ("other", r"C:\Tools\App.exe", "--profile B"),
            ("other-version", r"C:\Tools2\App.exe", ""),
        ] {
            commands.record(id, path, args);
            rows.push(row(id, Target::App(id.into())));
        }
        collapse(&mut rows, 0, &commands);
        assert_eq!(
            rows.iter().map(|r| r.label.as_str()).collect::<Vec<_>>(),
            ["first", "profile", "other", "other-version"]
        );
    }

    #[test]
    #[ignore = "reads the current Windows application catalog"]
    fn audit_launcher_catalog() {
        use std::io::Write as _;
        let (apps, _, commands) = crate::launcher::platform::catalog();
        let mut rows: Vec<_> = apps.into_iter().map(Arc::new).collect();
        for (key, label) in super::super::system_commands() {
            rows.push(row(&label, Target::System(key)));
        }
        let before = rows.len();
        let mut groups = HashMap::<_, Vec<_>>::new();
        for r in &rows {
            if let Some(key) = commands.key(r) {
                groups.entry(key).or_default().push(r.label.clone());
            }
        }
        let duplicates: Vec<_> = groups
            .into_values()
            .filter(|labels| labels.len() > 1)
            .collect();
        collapse(&mut rows, 0, &commands);
        let mut seen = std::collections::HashSet::new();
        assert!(
            rows.iter()
                .filter_map(|r| commands.key(r))
                .all(|k| seen.insert(k))
        );
        let mut labels = std::collections::HashSet::new();
        let repeated: Vec<_> = rows
            .iter()
            .filter(|r| !labels.insert(r.label.to_lowercase()))
            .map(|r| &r.label)
            .collect();
        writeln!(
            std::io::stdout(),
            "{before} -> {} {duplicates:?}, remaining repeated labels: {repeated:?}",
            rows.len()
        )
        .unwrap();
    }

    #[test]
    fn keeps_distinct_shells_and_the_only_available_app() {
        let mut rows = vec![
            row("Windows PowerShell", Target::App("powershell.exe".into())),
            row("Windows PowerShell", Target::System("powershell")),
            row("PowerShell", Target::App("pwsh.exe".into())),
            row(
                "Windows PowerShell (x86)",
                Target::App("powershell32".into()),
            ),
            row(
                "Windows PowerShell ISE",
                Target::App("powershell_ise".into()),
            ),
            row("Developer PowerShell for VS", Target::App("dev".into())),
            row("Terminal", Target::App("terminal".into())),
            row("Command Prompt", Target::App("cmd".into())),
        ];
        collapse(&mut rows, 0, &Commands::default());
        assert_eq!(rows.len(), 7);
        assert!(matches!(rows[0].target, Target::System("powershell")));
        assert!(matches!(rows[6].target, Target::App(_)));
    }
}
