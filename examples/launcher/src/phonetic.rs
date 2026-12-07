//! Search keys for command labels. Cache them across popup opens, never for files.
use std::{collections::HashMap, sync::Arc};

#[derive(Default)]
pub(super) struct Cache {
    scheme: u8,
    labels: HashMap<String, Option<Arc<Keys>>>,
}

impl Cache {
    pub(super) fn get(&mut self, label: &str, scheme: u8) -> Option<Arc<Keys>> {
        if label.is_ascii() {
            return None;
        }
        if self.scheme != scheme {
            self.labels.clear();
            self.scheme = scheme;
        }
        if let Some(existing) = self.labels.get(label) {
            return existing.clone();
        }
        let keys = Keys::new(label, scheme).map(Arc::new);
        self.labels.insert(label.to_owned(), keys.clone());
        keys
    }
}

#[derive(Default)]
pub(super) struct Keys {
    spellings: Vec<String>,
    double: String,
    // Alternative physical key at the same byte offset, zero when absent.
    alternate: Vec<u8>,
}

// The character dictionary gives the first reading. These common names and
// system verbs use another reading in context, in both Chinese scripts.
const PHRASES: &[(&str, &[&str])] = &[
    ("长城", &["chang", "cheng"]),
    ("長城", &["chang", "cheng"]),
    ("长江", &["chang", "jiang"]),
    ("長江", &["chang", "jiang"]),
    ("行长", &["hang", "zhang"]),
    ("行長", &["hang", "zhang"]),
    ("出行", &["chu", "xing"]),
    ("乐谱", &["yue", "pu"]),
    ("樂譜", &["yue", "pu"]),
    ("重启", &["chong", "qi"]),
    ("重啟", &["chong", "qi"]),
    ("重新", &["chong", "xin"]),
    ("重复", &["chong", "fu"]),
    ("重複", &["chong", "fu"]),
    ("重庆", &["chong", "qing"]),
    ("重慶", &["chong", "qing"]),
    ("音乐", &["yin", "yue"]),
    ("音樂", &["yin", "yue"]),
    ("银行", &["yin", "hang"]),
    ("銀行", &["yin", "hang"]),
    ("行业", &["hang", "ye"]),
    ("行業", &["hang", "ye"]),
    ("长安", &["chang", "an"]),
    ("長安", &["chang", "an"]),
];

impl Keys {
    fn new(label: &str, scheme: u8) -> Option<Self> {
        let spellings = iris_core::pinyin_spellings(label);
        if spellings.is_empty() {
            return None;
        }
        let mut keys = Self {
            spellings: spellings
                .into_iter()
                .map(|text| {
                    text.to_ascii_lowercase()
                        .chars()
                        .filter(char::is_ascii_alphanumeric)
                        .collect()
                })
                .collect(),
            ..Self::default()
        };
        if (2..=6).contains(&scheme) {
            keys.encode_double(label, scheme);
        }
        Some(keys)
    }

    fn encode_double(&mut self, mut label: &str, scheme: u8) {
        while let Some(c) = label.chars().next() {
            if let Some((phrase, readings)) = PHRASES.iter().find(|(p, _)| label.starts_with(p)) {
                for reading in *readings {
                    self.push_syllable(reading, scheme);
                }
                label = &label[phrase.len()..];
                continue;
            }
            if let Some(reading) = iris_core::pinyin_reading(c) {
                self.push_syllable(reading, scheme);
            } else if c.is_ascii_alphanumeric() {
                self.double.push(c.to_ascii_lowercase());
                self.alternate.push(0);
            }
            label = &label[c.len_utf8()..];
        }
        if self.alternate.iter().all(|&b| b == 0) {
            self.alternate.clear();
        }
    }

    fn push_syllable(&mut self, syllable: &str, scheme: u8) {
        let start = self.double.len();
        double_pinyin(syllable, usize::from(scheme - 2), &mut self.double);
        self.alternate.resize(self.double.len(), 0);
        if self.double.len() != start + 2 {
            return;
        }
        if scheme == 4 && (syllable.ends_with("ue") || syllable.ends_with("ve")) {
            self.alternate[start + 1] = b'v';
        }
        if matches!(syllable, "ju" | "qu" | "xu" | "yu") {
            self.alternate[start + 1] = if scheme == 4 { b'y' } else { b'v' };
        }
        if matches!(scheme, 4 | 6) && syllable.starts_with(['a', 'e']) {
            self.alternate[start] = syllable.as_bytes()[0];
        }
    }

    pub(super) fn tier(&self, query: &str) -> Option<u8> {
        let literal = self
            .spellings
            .iter()
            .chain(std::iter::once(&self.double))
            .filter_map(|key| {
                if key == query {
                    Some(0)
                } else if key.starts_with(query) {
                    Some(1)
                } else if key.contains(query) {
                    Some(2)
                } else {
                    None
                }
            })
            .min();
        if literal == Some(0) || query.is_empty() || self.alternate.is_empty() {
            return literal;
        }
        let bytes = query.as_bytes();
        let alternate = self
            .double
            .as_bytes()
            .windows(bytes.len())
            .enumerate()
            .find_map(|(offset, window)| {
                bytes
                    .iter()
                    .enumerate()
                    .all(|(i, &b)| window[i] == b || self.alternate.get(offset + i) == Some(&b))
                    .then_some(if bytes.len() == self.double.len() {
                        0
                    } else if offset == 0 {
                        1
                    } else {
                        2
                    })
            });
        literal.into_iter().chain(alternate).min()
    }
}

pub(super) fn query(text: &str) -> Option<String> {
    let compact: String = text
        .chars()
        .map(|c| if c == 'ü' { 'v' } else { c })
        .filter(|c| !c.is_whitespace() && *c != '\'')
        .collect();
    (!compact.is_empty()
        && compact
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b';'))
    .then_some(compact)
}

// Columns follow the Rime double-pinyin layouts: Xiaohe, Ziranma, Microsoft,
// Intelligent ABC, Pinyin Jiajia. Each final maps to one physical key.
fn double_pinyin(syllable: &str, scheme: usize, out: &mut String) {
    let first = syllable.as_bytes()[0];
    let zero = matches!(first, b'a' | b'e' | b'o');
    if zero && scheme <= 1 && syllable.len() == 2 {
        out.push_str(syllable);
        return;
    }
    let (initial, ending) = if zero {
        (if scheme <= 1 { first } else { b'o' }, syllable)
    } else if let Some(ending) = syllable.strip_prefix("zh") {
        (b"vvvav"[scheme], ending)
    } else if let Some(ending) = syllable.strip_prefix("ch") {
        (b"iiieu"[scheme], ending)
    } else if let Some(ending) = syllable.strip_prefix("sh") {
        (b"uuuvi"[scheme], ending)
    } else {
        (first, &syllable[1..])
    };
    let keys: &[u8; 5] = match ending {
        "iu" => b"qqqrn",
        "ia" | "ua" => b"xwwdb",
        "uan" | "van" => b"rrrpc",
        "ue" | "ve" => b"tttmx",
        "ing" => b"ky;yq",
        "uai" => b"kyycx",
        "uo" => b"ooooo",
        "ie" => b"pxxxm",
        "ong" | "iong" => b"ssssy",
        "un" | "vn" => b"yppnz",
        "iang" | "uang" => b"lddth",
        "an" => b"jjjjf",
        "en" => b"ffffr",
        "eng" => b"ggggt",
        "ang" => b"hhhhg",
        "ian" => b"mmmwj",
        "iao" => b"ncczk",
        "ao" => b"ckkkd",
        "ai" => b"dllls",
        "ei" => b"wzzqw",
        "ui" => b"vvvmv",
        "ou" => b"zbbbp",
        "in" => b"bnncl",
        "er" => b"rrrrq",
        "v" => b"vvyvv",
        _ => {
            out.push(char::from(initial));
            out.push_str(ending);
            return;
        }
    };
    out.push(char::from(initial));
    out.push(char::from(keys[scheme]));
}
