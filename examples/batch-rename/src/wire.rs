//! Compact encoding of the preview request for the interpreter's fuel budget.

use std::fmt::Write as _;

use iris_plugin_api::request::form::{Issue, Preview};

pub fn encode(id: u64, preview: &Preview) -> String {
    let mut json = format!(
        r#"{{"id":{id},"op":"rename_form_preview","window_id":{},"revision":{},"rows":["#,
        preview.id.window_id, preview.id.revision,
    );
    for (index, row) in preview.rows.iter().enumerate() {
        if index != 0 {
            json.push(',');
        }
        json.push('{');
        if let Some(name) = &row.name {
            json.push_str(r#""name":"#);
            quote(&mut json, name);
        } else {
            json.push_str(r#""name":null"#);
        }
        if let Some(issue) = &row.issue {
            json.push_str(r#","issue":"#);
            quote(
                &mut json,
                match issue {
                    Issue::Invalid => "invalid",
                    Issue::Conflict => "conflict",
                    Issue::Unchanged => "unchanged",
                },
            );
        }
        json.push('}');
    }
    json.push(']');
    if let Some(message) = &preview.message {
        json.push_str(r#","message":"#);
        quote(&mut json, message);
    }
    json.push('}');
    json
}

fn quote(json: &mut String, text: &str) {
    json.push('"');
    let mut start = 0;
    for (at, byte) in text.bytes().enumerate() {
        if !matches!(byte, b'"' | b'\\' | 0..=31) {
            continue;
        }
        json.push_str(&text[start..at]);
        match byte {
            b'"' => json.push_str(r#"\""#),
            b'\\' => json.push_str(r#"\\"#),
            _ => {
                let _ = write!(json, "\\u{byte:04x}");
            }
        }
        start = at + 1;
    }
    json.push_str(&text[start..]);
    json.push('"');
}
