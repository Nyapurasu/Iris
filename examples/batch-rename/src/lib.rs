#![cfg(target_arch = "wasm32")]

mod command;
mod rules;
mod wire;

use std::cell::RefCell;

use iris_plugin_api as api;
use iris_plugin_api::request::form::{Issue as Problem, Preview, PreviewId, Row as Target};
use command::Selection;

const MAX_BATCH: usize = 32;
const MAX_COMMAND_BYTES: usize = 8 * 1024;
// Bound text work before calculating or encoding a full result in Wasmi.
const MAX_SOURCE_BYTES: usize = 960;
const MAX_TARGET_BYTES: usize = 1100;

#[derive(Default)]
struct Guest {
    settings: rules::Settings,
    saved_settings: String,
    chinese: bool,
    next_id: u64,
}

fn plan(
    settings: &rules::Settings,
    selection: &Selection,
) -> Result<Vec<Target>, rules::RuleError> {
    let rule = settings.compile()?;
    let mut source_bytes = 0;
    let bounded = selection
        .names()
        .take_while(|name| {
            source_bytes += name.len();
            source_bytes <= MAX_SOURCE_BYTES
        })
        .count();
    let originals: Vec<_> = selection.names().take(bounded).map(name_key).collect();
    let mut destinations = Vec::<(u64, usize)>::with_capacity(bounded);
    let mut targets: Vec<Target> = Vec::with_capacity(bounded);
    let mut target_bytes = 0;
    for (index, old) in selection.names().take(bounded).enumerate() {
        let name = rule.render(old, &selection.parent, index);
        target_bytes += name.as_ref().map_or(80, String::len);
        if target_bytes > MAX_TARGET_BYTES {
            break;
        }
        let issue = match name.as_deref() {
            Some(new) if rules::valid_name(new) => {
                let key = name_key(new);
                let existing = originals.iter().enumerate().any(|(other, fingerprint)| {
                    *fingerprint == key && other != index && same_name(selection.name(other), new)
                });
                let duplicate = destinations.iter().find_map(|&(fingerprint, other)| {
                    (fingerprint == key
                        && targets[other]
                            .name
                            .as_deref()
                            .is_some_and(|name| same_name(name, new)))
                    .then_some(other)
                });
                if let Some(other) = duplicate {
                    targets[other].issue = Some(Problem::Conflict);
                } else {
                    destinations.push((key, index));
                }
                if existing || duplicate.is_some() {
                    Some(Problem::Conflict)
                } else if new == old {
                    Some(Problem::Unchanged)
                } else {
                    None
                }
            }
            _ => Some(Problem::Invalid),
        };
        targets.push(Target { name, issue });
    }
    Ok(targets)
}

fn name_key(name: &str) -> u64 {
    const SEED: u64 = 0xcbf29ce484222325;
    const MULTIPLIER: u64 = 0x100000001b3;
    let mut hash = SEED;
    for byte in name.bytes() {
        if byte >= 0xc0 && !(0xe3..=0xe9).contains(&byte) {
            return name.to_lowercase().bytes().fold(SEED, |hash, byte| {
                (hash ^ u64::from(byte)).wrapping_mul(MULTIPLIER)
            });
        }
        hash = (hash ^ u64::from(byte.to_ascii_lowercase())).wrapping_mul(MULTIPLIER);
    }
    hash
}

fn has_only_ascii_case(name: &str) -> bool {
    // UTF-8 leading bytes E3–E9 cover U+3000–U+9FFF. These characters
    // have no case, so folding ASCII is sufficient for mixed CJK names.
    name.bytes()
        .all(|byte| byte < 0xc0 || (0xe3..=0xe9).contains(&byte))
}

fn same_name(a: &str, b: &str) -> bool {
    if has_only_ascii_case(a) && has_only_ascii_case(b) {
        a.eq_ignore_ascii_case(b)
    } else {
        a.to_lowercase() == b.to_lowercase()
    }
}

impl Guest {
    fn text(&self, english: &'static str, chinese: &'static str) -> &'static str {
        if self.chinese { chinese } else { english }
    }

    fn preview(&self, id: PreviewId, selection: &Selection) -> Preview {
        let error = |message: &str| Preview {
            id,
            rows: Vec::new(),
            message: Some(message.into()),
        };
        if selection.total == 0 || !selection.supported {
            return error(self.text(
                "Select files from one drive folder",
                "请选择同一盘符目录下的普通文件",
            ));
        }
        if selection.total > MAX_BATCH {
            return error(self.text("Select at most 32 files", "每次最多可重命名 32 个文件"));
        }
        match plan(&self.settings, selection) {
            Ok(rows) => {
                let message = (rows.len() != selection.total).then(|| {
                    self.text(
                        "These names exceed the preview budget. Use a smaller batch",
                        "文件名较长，超过预览处理额度，请分成较小的批次",
                    )
                    .to_owned()
                });
                Preview { id, rows, message }
            }
            Err(problem) => error(match problem {
                rules::RuleError::InvalidTemplate => self.text(
                    "Check the template variables and braces",
                    "请检查模板变量和花括号",
                ),
                rules::RuleError::EmptyFind => self.text("Enter text to find", "请输入查找文本"),
                rules::RuleError::EmptyDelete => {
                    self.text("Enter text to delete", "请输入要删除的文本")
                }
                rules::RuleError::TextLimit => self.text(
                    "Rule text is limited to 512 UTF-8 bytes",
                    "规则文本最多 512 字节（UTF-8）",
                ),
            }),
        }
    }

    fn read_settings(&mut self, text: &str) -> bool {
        let mut settings = rules::Settings::default();
        let Some(saved) = command::parse_settings(text, |key, value| settings.set(key, value))
        else {
            return false;
        };
        self.settings = settings;
        self.saved_settings.clear();
        self.saved_settings.push_str(saved);
        true
    }

    fn event(&mut self, event: u32, payload: &[u8]) -> i32 {
        match event {
            api::INIT => {
                let Some((chinese, settings)) = std::str::from_utf8(payload)
                    .ok()
                    .and_then(command::settings_in)
                else {
                    return api::INVALID;
                };
                if !self.read_settings(settings) {
                    return api::INVALID;
                }
                self.chinese = chinese;
                // Prime Wasmi's lazy translation on a small, side-effect-free preview.
                let preview = self.preview(
                    PreviewId {
                        window_id: 0,
                        revision: 0,
                    },
                    &Selection::example(),
                );
                std::hint::black_box(wire::encode(0, &preview));
            }
            api::COMMAND => {
                let preview = if payload.len() > MAX_COMMAND_BYTES {
                    let tail = &payload[payload.len() - 512..];
                    let end = String::from_utf8_lossy(tail);
                    let Some(id) = command::preview_id(&end) else {
                        return api::OK;
                    };
                    Preview {
                        id,
                        rows: Vec::new(),
                        message: Some(
                            self.text(
                                "Selection data is too large. Use a smaller batch",
                                "选区数据过大，请分成较小的批次",
                            )
                            .into(),
                        ),
                    }
                } else {
                    let Some(command) = std::str::from_utf8(payload)
                        .ok()
                        .and_then(command::Command::parse)
                    else {
                        return api::OK;
                    };
                    if !command.form_values.starts_with(&self.saved_settings)
                        && !self.read_settings(command.form_values)
                    {
                        return api::INVALID;
                    }
                    self.preview(command.id, &command.selection)
                };
                self.next_id = self.next_id.wrapping_add(1);
                let message = wire::encode(self.next_id, &preview);
                return submit(message.as_bytes());
            }
            api::SHUTDOWN => *self = Self::default(),
            _ => {}
        }
        api::OK
    }
}

thread_local! {
    static GUEST: RefCell<Guest> = RefCell::new(Guest::default());
}

#[link(wasm_import_module = "arke")]
unsafe extern "C" {
    fn request(ptr: *const u8, len: usize) -> i32;
}

fn submit(bytes: &[u8]) -> i32 {
    // The host copies the borrowed bytes before this import returns.
    unsafe { request(bytes.as_ptr(), bytes.len()) }
}

#[unsafe(no_mangle)]
extern "C" fn arke_plugin_alloc_v1(len: usize) -> *mut u8 {
    let layout = std::alloc::Layout::array::<u8>(len.max(1)).unwrap();
    // Arke pairs this buffer with a free call of the same size.
    unsafe { std::alloc::alloc(layout) }
}

#[unsafe(no_mangle)]
extern "C" fn arke_plugin_free_v1(ptr: *mut u8, len: usize) {
    let layout = std::alloc::Layout::array::<u8>(len.max(1)).unwrap();
    if !ptr.is_null() {
        // This pointer and length come from arke_plugin_alloc_v1.
        unsafe { std::alloc::dealloc(ptr, layout) };
    }
}

#[unsafe(no_mangle)]
extern "C" fn arke_plugin_event_v1(event: u32, ptr: *const u8, len: usize) -> i32 {
    if ptr.is_null() {
        return api::INVALID;
    }
    // Arke owns the allocated input and keeps it live throughout this callback.
    let payload = unsafe { std::slice::from_raw_parts(ptr, len) };
    GUEST.with(|guest| guest.borrow_mut().event(event, payload))
}
