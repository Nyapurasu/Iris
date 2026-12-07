use std::{fs, path::PathBuf};

use iris_plugin_api as api;
use serde_json::{Value, json};
use wasmi::{
    Caller, Config, EnforcedLimits, Engine, Instance, Linker, Memory, Module, Store, StoreLimits,
    StoreLimitsBuilder,
};

const FUEL: u64 = 500_000;

struct Host {
    limits: StoreLimits,
    requests: Vec<Value>,
    requests_left: u8,
}

struct Plugin {
    store: Store<Host>,
    instance: Instance,
    memory: Memory,
}

fn with_defaults(mut settings: Value) -> Value {
    let manifest: Value = serde_json::from_str(include_str!("../plugin.json")).unwrap();
    for setting in manifest["settings"].as_array().unwrap() {
        settings
            .as_object_mut()
            .unwrap()
            .entry(setting["id"].as_str().unwrap())
            .or_insert_with(|| setting["default"].clone());
    }
    settings
}

impl Plugin {
    fn load(settings: Value) -> Self {
        let settings = with_defaults(settings);
        let path = std::env::var_os("ARKE_RENAME_WASM")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                    .join("target/wasm32-unknown-unknown/release/iris_batch_rename.wasm")
            });
        let bytes = fs::read(&path).unwrap_or_else(|error| {
            panic!(
                "Build the release wasm32-unknown-unknown target first ({}): {error}",
                path.display()
            )
        });
        assert!(bytes.len() <= 1024 * 1024);
        let mut config = Config::default();
        config
            .consume_fuel(true)
            .enforced_limits(EnforcedLimits::strict())
            .wasm_memory64(false);
        let engine = Engine::new(&config);
        let module = Module::new(&engine, &bytes[..]).unwrap();
        let mut linker = Linker::new(&engine);
        linker
            .func_wrap("arke", "request", collect_request)
            .unwrap();
        let mut store = Store::new(
            &engine,
            Host {
                limits: StoreLimitsBuilder::new()
                    .memory_size(8 * 1024 * 1024)
                    .memories(1)
                    .tables(1)
                    .table_elements(4096)
                    .instances(1)
                    .build(),
                requests: Vec::new(),
                requests_left: 0,
            },
        );
        store.limiter(|host| &mut host.limits);
        store.set_fuel(FUEL).unwrap();
        let instance = linker.instantiate_and_start(&mut store, &module).unwrap();
        let memory = instance.get_memory(&store, "memory").unwrap();
        let mut plugin = Self {
            store,
            instance,
            memory,
        };
        plugin.event(
            api::INIT,
            json!({
                "id":"org.arke.batch-rename", "settings":settings,
                "preferences":{"language":"zh-CN","appearance":{"effective_material":"acrylic"}}
            }),
            8,
        );
        plugin
    }

    fn event(&mut self, code: u32, value: Value, budget: u8) -> Vec<Value> {
        let data = serde_json::to_vec(&value).unwrap();
        self.store.set_fuel(FUEL).unwrap();
        let alloc = self
            .instance
            .get_typed_func::<i32, i32>(&self.store, "arke_plugin_alloc_v1")
            .unwrap();
        let free = self
            .instance
            .get_typed_func::<(i32, i32), ()>(&self.store, "arke_plugin_free_v1")
            .unwrap();
        let event = self
            .instance
            .get_typed_func::<(u32, i32, i32), i32>(&self.store, "arke_plugin_event_v1")
            .unwrap();
        let len = data.len() as i32;
        let ptr = alloc.call(&mut self.store, len).unwrap();
        self.memory
            .write(&mut self.store, ptr as usize, &data)
            .unwrap();
        self.store.data_mut().requests_left = budget;
        let status = event
            .call(&mut self.store, (code, ptr, len))
            .unwrap_or_else(|err| panic!("event {code}, {} bytes: {err}", data.len()));
        self.store.data_mut().requests_left = 0;
        assert_eq!(status, api::OK);
        free.call(&mut self.store, (ptr, len)).unwrap();
        eprintln!(
            "event {code}, {} bytes, {} fuel",
            data.len(),
            FUEL - self.store.get_fuel().unwrap()
        );
        std::mem::take(&mut self.store.data_mut().requests)
    }
}

fn collect_request(mut caller: Caller<'_, Host>, ptr: u32, len: u32) -> i32 {
    if caller.data().requests_left == 0 {
        return api::BUSY;
    }
    caller.data_mut().requests_left -= 1;
    let memory = caller
        .get_export("memory")
        .and_then(wasmi::Extern::into_memory)
        .unwrap();
    assert!(len as usize <= api::MAX_REQUEST_BYTES);
    let bytes = &memory.data(&caller)[ptr as usize..(ptr + len) as usize];
    let value: Value = serde_json::from_slice(bytes).unwrap();
    let _: api::request::Request = serde_json::from_value(value.clone()).unwrap();
    caller.data_mut().requests.push(value);
    api::OK
}

fn command(revision: u64, names: &[String], settings: Value) -> Value {
    let entries: Vec<_> = names
        .iter()
        .map(|name| {
            json!({
                "path": format!("C:\\照片\\{name}"),
                "directory": false
            })
        })
        .collect();
    json!({
        "id":"rename", "source":"context_menu",
        "context":{"window_id":418, "directory":"C:\\照片","selection":entries},
        "form_values":with_defaults(settings),
        "rename_preview":{"window_id":99,"revision":revision}
    })
}

#[test]
fn each_preview_is_tied_to_the_form_revision_and_has_no_write_request() {
    let mut plugin = Plugin::load(json!({}));
    let names: Vec<_> = (0..32)
        .map(|i| format!("旅行照片_{i:03}_原图.JPG"))
        .collect();
    let output = plugin.event(api::COMMAND, command(1, &names, json!({})), 8);
    assert_eq!(output.len(), 1);
    assert_eq!(output[0]["op"], "rename_form_preview");
    assert_eq!(output[0]["window_id"], 99);
    assert_eq!(output[0]["revision"], 1);
    assert_eq!(output[0]["rows"].as_array().unwrap().len(), 32);
    assert_eq!(output[0]["rows"][0]["name"], "001_旅行照片_000_原图.JPG");
    let output = plugin.event(
        api::COMMAND,
        command(
            2,
            &names,
            json!({
                "mode":"case", "letter_case":"lower","lower_extension":true
            }),
        ),
        8,
    );
    assert_eq!(output[0]["op"], "rename_form_preview");
    assert_eq!(output[0]["revision"], 2);
    assert_eq!(output[0]["rows"][0]["name"], "旅行照片_000_原图.jpg");
}

#[test]
fn conflicting_invalid_and_unchanged_names_are_marked() {
    let mut plugin = Plugin::load(json!({}));
    let names = ["A.txt".into(), "B.TXT".into()];
    for (template, status) in [
        ("same", "conflict"),
        ("NUL", "invalid"),
        ("{name}", "unchanged"),
    ] {
        let output = plugin.event(
            api::COMMAND,
            command(4, &names, json!({"template":template})),
            8,
        );
        assert_eq!(output[0]["rows"][0]["issue"], status);
        assert_eq!(output[0]["rows"][1]["issue"], status);
    }
}

#[test]
fn more_than_32_files_and_long_names_have_actionable_errors() {
    let mut plugin = Plugin::load(json!({}));
    let names: Vec<_> = (0..64).map(|i| format!("Image_{i:03}.png")).collect();
    let output = plugin.event(api::COMMAND, command(1, &names, json!({})), 8);
    assert!(output[0]["message"].as_str().unwrap().contains("32"));
    let names: Vec<_> = (0..32)
        .map(|i| format!("File_{i:03}_{}.png", "project".repeat(9)))
        .collect();
    let output = plugin.event(api::COMMAND, command(2, &names, json!({})), 8);
    assert!(
        output[0]["message"]
            .as_str()
            .unwrap()
            .contains("较小的批次")
    );
    assert!(output[0]["rows"].as_array().unwrap().len() < 32);
    let names: Vec<_> = (0..32)
        .map(|i| format!("File_{i:03}_{}.png", "project".repeat(100)))
        .collect();
    let output = plugin.event(api::COMMAND, command(3, &names, json!({})), 8);
    assert!(
        output[0]["message"]
            .as_str()
            .unwrap()
            .contains("选区数据过大")
    );
}

#[test]
fn rules_cover_path_templates_and_text_edits() {
    let cases = [
        (
            json!({"template":"{{{parent}}}_{n:4}_{name}{ext}", "start_template":3}),
            "a{b}.JPG",
            "{照片}_0003_a{b}.JPG",
        ),
        (
            json!({"mode":"number", "number_position":"replace", "start":8, "padding":4}),
            "a.JPG",
            "0008.JPG",
        ),
        (
            json!({"mode":"number", "number_position":"suffix", "start":8, "padding":2}),
            "a.JPG",
            "a08.JPG",
        ),
        (
            json!({"mode":"affix", "prefix":"存档_", "suffix":"_2026"}),
            "报告.DOCX",
            "存档_报告_2026.DOCX",
        ),
        (
            json!({"mode":"replace","find":"aBc","replace":"X","match_case":false,"replace_all":false}),
            "ABCabc.jpg",
            "Xabc.jpg",
        ),
        (
            json!({"mode":"replace","find":"稿","replace":"","replace_all":true}),
            "初稿修改稿.txt",
            "初修改.txt",
        ),
        (
            json!({"mode":"delete","delete_method":"first","delete_count_first":2}),
            "😀档案.md",
            "案.md",
        ),
        (
            json!({"mode":"delete","delete_method":"last","delete_count_last":1}),
            "档😀.md",
            "档.md",
        ),
        (
            json!({"mode":"delete","delete_method":"text","delete_text":"草稿"}),
            "草稿照片草稿.png",
            "照片.png",
        ),
        (
            json!({"mode":"case","letter_case":"capitalize","lower_extension":true}),
            "pHOTO.JPG",
            "Photo.jpg",
        ),
        (json!({"mode":"whitespace"}), " a　 b  .txt", "a b.txt"),
    ];
    for (settings, old, new) in cases {
        let mut plugin = Plugin::load(settings.clone());
        let output = plugin.event(api::COMMAND, command(1, &[old.into()], settings), 8);
        assert_eq!(output[0]["rows"][0]["name"], new);
    }
}
