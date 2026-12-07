use super::command::setting_string;

#[derive(Debug)]
pub(super) enum Mode {
    Template,
    Number,
    Affix,
    Replace,
    Delete,
    Case,
    Whitespace,
}

#[derive(Debug)]
pub(super) enum Position {
    Prefix,
    Suffix,
    Replace,
}

#[derive(Debug)]
pub(super) enum DeleteMethod {
    First,
    Last,
    Text,
}

#[derive(Debug)]
pub(super) enum Case {
    Upper,
    Lower,
    Capitalize,
}

#[derive(Debug)]
pub struct Settings {
    mode: Mode,
    template: String,
    start: i32,
    step: i32,
    start_template: i32,
    step_template: i32,
    padding: usize,
    number_position: Position,
    prefix: String,
    suffix: String,
    find: String,
    replace: String,
    match_case: bool,
    replace_all: bool,
    delete_method: DeleteMethod,
    delete_count_first: usize,
    delete_count_last: usize,
    delete_text: String,
    letter_case: Case,
    lower_extension: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            mode: Mode::Template,
            template: "{n:3}_{name}".into(),
            start: 1,
            step: 1,
            start_template: 1,
            step_template: 1,
            padding: 3,
            number_position: Position::Prefix,
            prefix: String::new(),
            suffix: String::new(),
            find: String::new(),
            replace: String::new(),
            match_case: true,
            replace_all: true,
            delete_method: DeleteMethod::First,
            delete_count_first: 1,
            delete_count_last: 1,
            delete_text: String::new(),
            letter_case: Case::Upper,
            lower_extension: false,
        }
    }
}

#[derive(Clone, Copy)]
pub enum RuleError {
    InvalidTemplate,
    EmptyFind,
    EmptyDelete,
    TextLimit,
}

enum Part<'a> {
    Literal(&'a str),
    Name,
    Ext,
    Parent,
    Number(usize),
}

pub struct Rule<'a> {
    settings: &'a Settings,
    parts: Vec<Part<'a>>,
    includes_ext: bool,
    folded_find: String,
}

impl Settings {
    pub fn set(&mut self, key: &str, value: &str) {
        match key {
            "mode" => {
                self.mode = match value {
                    r#""template""# => Mode::Template,
                    r#""number""# => Mode::Number,
                    r#""affix""# => Mode::Affix,
                    r#""replace""# => Mode::Replace,
                    r#""delete""# => Mode::Delete,
                    r#""case""# => Mode::Case,
                    r#""whitespace""# => Mode::Whitespace,
                    _ => return,
                }
            }
            "number_position" => {
                self.number_position = match value {
                    r#""prefix""# => Position::Prefix,
                    r#""suffix""# => Position::Suffix,
                    r#""replace""# => Position::Replace,
                    _ => return,
                }
            }
            "delete_method" => {
                self.delete_method = match value {
                    r#""first""# => DeleteMethod::First,
                    r#""last""# => DeleteMethod::Last,
                    r#""text""# => DeleteMethod::Text,
                    _ => return,
                }
            }
            "letter_case" => {
                self.letter_case = match value {
                    r#""upper""# => Case::Upper,
                    r#""lower""# => Case::Lower,
                    r#""capitalize""# => Case::Capitalize,
                    _ => return,
                }
            }
            "start" => assign_number(&mut self.start, value),
            "step" => assign_number(&mut self.step, value),
            "start_template" => assign_number(&mut self.start_template, value),
            "step_template" => assign_number(&mut self.step_template, value),
            "padding" => assign_number(&mut self.padding, value),
            "delete_count_first" => assign_number(&mut self.delete_count_first, value),
            "delete_count_last" => assign_number(&mut self.delete_count_last, value),
            "match_case" => assign_number(&mut self.match_case, value),
            "replace_all" => assign_number(&mut self.replace_all, value),
            "lower_extension" => assign_number(&mut self.lower_extension, value),
            key => {
                let text = match key {
                    "template" => &mut self.template,
                    "prefix" => &mut self.prefix,
                    "suffix" => &mut self.suffix,
                    "find" => &mut self.find,
                    "replace" => &mut self.replace,
                    "delete_text" => &mut self.delete_text,
                    _ => return,
                };
                if let Some(value) = setting_string(value) {
                    *text = value;
                }
            }
        }
    }

    pub fn compile(&self) -> Result<Rule<'_>, RuleError> {
        let mut rule = Rule {
            settings: self,
            parts: Vec::new(),
            includes_ext: false,
            folded_find: String::new(),
        };
        match self.mode {
            Mode::Template => {
                check_text(&self.template)?;
                rule.parts = parse_template(&self.template)?;
                rule.includes_ext = rule.parts.iter().any(|part| matches!(part, Part::Ext));
            }
            Mode::Affix => {
                check_text(&self.prefix)?;
                check_text(&self.suffix)?;
            }
            Mode::Replace => {
                check_text(&self.find)?;
                check_text(&self.replace)?;
                if self.find.is_empty() {
                    return Err(RuleError::EmptyFind);
                }
                if !self.match_case {
                    rule.folded_find = self.find.to_ascii_lowercase();
                }
            }
            Mode::Delete if matches!(self.delete_method, DeleteMethod::Text) => {
                check_text(&self.delete_text)?;
                if self.delete_text.is_empty() {
                    return Err(RuleError::EmptyDelete);
                }
            }
            _ => {}
        }
        Ok(rule)
    }
}

fn assign_number<T: std::str::FromStr>(target: &mut T, value: &str) {
    if let Ok(value) = value.parse() {
        *target = value;
    }
}

fn check_text(text: &str) -> Result<(), RuleError> {
    if text.len() <= 512 {
        Ok(())
    } else {
        Err(RuleError::TextLimit)
    }
}

fn parse_template(mut text: &str) -> Result<Vec<Part<'_>>, RuleError> {
    let mut parts = Vec::new();
    while !text.is_empty() {
        let end = text.find(['{', '}']).unwrap_or(text.len());
        if end != 0 {
            parts.push(Part::Literal(&text[..end]));
            text = &text[end..];
            continue;
        }
        if let Some(rest) = text.strip_prefix("{{") {
            parts.push(Part::Literal("{"));
            text = rest;
        } else if let Some(rest) = text.strip_prefix("}}") {
            parts.push(Part::Literal("}"));
            text = rest;
        } else {
            let (key, rest) = text
                .strip_prefix('{')
                .and_then(|tail| tail.split_once('}'))
                .ok_or(RuleError::InvalidTemplate)?;
            parts.push(match key {
                "name" => Part::Name,
                "ext" => Part::Ext,
                "parent" => Part::Parent,
                "n" => Part::Number(0),
                _ => {
                    let width = key
                        .strip_prefix("n:")
                        .and_then(|width| width.parse::<usize>().ok())
                        .filter(|width| (1..=12).contains(width))
                        .ok_or(RuleError::InvalidTemplate)?;
                    Part::Number(width)
                }
            });
            text = rest;
        }
        if parts.len() > 24 {
            return Err(RuleError::InvalidTemplate);
        }
    }
    Ok(parts)
}

impl Rule<'_> {
    /// A name without a usable stem or an oversized expansion has no target.
    pub fn render(&self, name: &str, parent: &str, index: usize) -> Option<String> {
        let (stem, extension) = split_name(name);
        let settings = self.settings;
        let ext = if settings.lower_extension {
            std::borrow::Cow::Owned(extension.to_ascii_lowercase())
        } else {
            std::borrow::Cow::Borrowed(extension)
        };
        let number = |start: i32, step: i32| i64::from(start) + i64::from(step) * index as i64;
        let mut result = match settings.mode {
            Mode::Template => self.render_template(
                stem,
                &ext,
                parent,
                number(settings.start_template, settings.step_template),
            )?,
            Mode::Number => {
                let width = settings.padding.min(12);
                let mut serial = String::with_capacity(16);
                push_number(&mut serial, number(settings.start, settings.step), width);
                match settings.number_position {
                    Position::Prefix => serial + stem,
                    Position::Suffix => stem.to_owned() + &serial,
                    Position::Replace => serial,
                }
            }
            Mode::Affix => settings.prefix.clone() + stem + &settings.suffix,
            Mode::Replace => self.replace(stem)?,
            Mode::Delete => match settings.delete_method {
                DeleteMethod::First => stem
                    .char_indices()
                    .nth(settings.delete_count_first)
                    .map_or("", |(at, _)| &stem[at..])
                    .to_owned(),
                DeleteMethod::Last => {
                    if settings.delete_count_last == 0 {
                        stem.to_owned()
                    } else {
                        stem.char_indices()
                            .rev()
                            .nth(settings.delete_count_last - 1)
                            .map_or("", |(at, _)| &stem[..at])
                            .to_owned()
                    }
                }
                DeleteMethod::Text => stem.replace(&settings.delete_text, ""),
            },
            Mode::Case => match settings.letter_case {
                Case::Upper => stem.to_ascii_uppercase(),
                Case::Lower => stem.to_ascii_lowercase(),
                Case::Capitalize => {
                    let mut result = stem.to_ascii_lowercase();
                    if let Some(first) = result.get_mut(..1) {
                        first.make_ascii_uppercase();
                    }
                    result
                }
            },
            Mode::Whitespace => {
                let mut result = String::new();
                for word in stem.split_whitespace() {
                    if !result.is_empty() {
                        result.push(' ');
                    }
                    result.push_str(word);
                }
                result
            }
        };
        if result.trim().is_empty() || result == *ext && self.includes_ext {
            return None;
        }
        if !self.includes_ext {
            result.push_str(&ext);
        }
        Some(result)
    }

    #[inline(never)]
    fn render_template(&self, stem: &str, ext: &str, parent: &str, number: i64) -> Option<String> {
        let mut result = String::with_capacity(stem.len() + 32);
        for part in &self.parts {
            match part {
                Part::Literal(value) => result.push_str(value),
                Part::Name => result.push_str(stem),
                Part::Ext => result.push_str(ext),
                Part::Parent => result.push_str(parent),
                Part::Number(width) => push_number(&mut result, number, *width),
            }
            if result.len() > 765 {
                return None;
            }
        }
        Some(result)
    }

    #[inline(never)]
    fn replace(&self, stem: &str) -> Option<String> {
        let settings = self.settings;
        let mut value = String::with_capacity(stem.len());
        let mut offset = 0;
        let folded;
        let (source, find) = if settings.match_case {
            (stem, settings.find.as_str())
        } else {
            folded = stem.to_ascii_lowercase();
            (folded.as_str(), self.folded_find.as_str())
        };
        for (at, _) in source.match_indices(find) {
            value.push_str(&stem[offset..at]);
            value.push_str(&settings.replace);
            if value.len() > 765 {
                return None;
            }
            offset = at + find.len();
            if !settings.replace_all {
                break;
            }
        }
        value.push_str(&stem[offset..]);
        Some(value)
    }
}

fn split_name(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(dot) if dot != 0 => name.split_at(dot),
        _ => (name, ""),
    }
}

fn push_number(output: &mut String, number: i64, width: usize) {
    let mut buffer = itoa::Buffer::new();
    let digits = buffer.format(number.unsigned_abs());
    let negative = number < 0;
    if negative {
        output.push('-');
    }
    for _ in digits.len() + usize::from(negative)..width {
        output.push('0');
    }
    output.push_str(digits);
}

pub fn blocked_character(ch: char) -> bool {
    ch.is_control()
        || matches!(ch, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

pub fn valid_name(name: &str) -> bool {
    if name.is_empty()
        || name.trim() != name
        || name.ends_with('.')
        || name.bytes().any(|byte| {
            matches!(
                byte,
                0..=31 | 127 | b'<' | b'>' | b':' | b'"' | b'/' | b'\\' | b'|' | b'?' | b'*'
            )
        })
        || (name.len() > 255 && name.encode_utf16().nth(255).is_some())
        || (name.bytes().any(|byte| matches!(byte, 0xc2 | 0xd8 | 0xe2))
            && name.chars().any(blocked_character))
    {
        return false;
    }
    let device = name.split('.').next().unwrap_or_default().trim_end();
    match device.len() {
        3 => {
            return !["CON", "PRN", "AUX", "NUL"]
                .iter()
                .any(|reserved| device.eq_ignore_ascii_case(reserved));
        }
        6 => return !device.eq_ignore_ascii_case("CONIN$"),
        7 => return !device.eq_ignore_ascii_case("CONOUT$"),
        4 | 5 => {}
        _ => return true,
    }
    let prefix = device.get(..3).unwrap_or_default();
    let suffix = device.get(3..).unwrap_or_default();
    !(prefix.eq_ignore_ascii_case("COM") || prefix.eq_ignore_ascii_case("LPT"))
        || !matches!(
            suffix,
            "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
        )
}
