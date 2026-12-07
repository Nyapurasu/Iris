//! Opt-in name aliases shared by the on-demand matcher, typeahead and the file-name index.

use std::sync::atomic::{AtomicU8, Ordering};

use nucleo::pattern::Pattern;
use nucleo::{Matcher, Utf32Str};
use unicode_normalization::UnicodeNormalization as _;

use crate::SearchSpelling;

const NO_CHINESE: u8 = 6;
const JAPANESE: u8 = 8;
const KOREAN: u8 = 16;
const POLICY_BITS: u8 = 31;
static ACTIVE: AtomicU8 = AtomicU8::new(NO_CHINESE);

#[cfg(test)]
thread_local! {
    static TEST_POLICY: std::cell::Cell<Option<Transliteration>> = const { std::cell::Cell::new(None) };
}

/// Compact index fingerprint. Codes 0–5 still mean the same Chinese scheme as in older caches.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Transliteration(u8);

impl Default for Transliteration {
    fn default() -> Self {
        Self::new(None, false, false)
    }
}

impl Transliteration {
    /// Selects the language aliases to compute for names.
    pub const fn new(chinese: Option<SearchSpelling>, japanese: bool, korean: bool) -> Self {
        let chinese = match chinese {
            Some(scheme) => scheme as u8,
            None => NO_CHINESE,
        };
        Self(chinese | (japanese as u8 * JAPANESE) | (korean as u8 * KOREAN))
    }

    /// Sets the policy for interactive filtering, typeahead and new folder searches.
    pub fn set_active(self) {
        ACTIVE.store(self.0, Ordering::Relaxed);
    }

    pub(crate) fn active() -> Self {
        #[cfg(test)]
        if let Some(policy) = TEST_POLICY.get() {
            return policy;
        }
        Self(ACTIVE.load(Ordering::Relaxed))
    }

    #[cfg(test)]
    pub(crate) fn pinyin_for_test() -> impl Drop {
        struct Restore(Option<Transliteration>);
        impl Drop for Restore {
            fn drop(&mut self) {
                TEST_POLICY.set(self.0);
            }
        }
        Restore(TEST_POLICY.replace(Some(Self::new(Some(SearchSpelling::Pinyin), false, false))))
    }

    pub(crate) const fn byte(self) -> u8 {
        self.0
    }

    pub(crate) const fn from_byte(value: u8) -> Option<Self> {
        if value & !POLICY_BITS != 0 || value & 7 > NO_CHINESE {
            None
        } else {
            Some(Self(value))
        }
    }

    fn chinese(self) -> Option<SearchSpelling> {
        SearchSpelling::from_byte(self.0 & 7)
    }

    pub(crate) fn has_aliases(self, name: &str) -> bool {
        self != Self::default() && !name.is_ascii()
    }

    pub(crate) fn spellings(self, name: &str) -> Vec<String> {
        if !self.has_aliases(name) {
            return Vec::new();
        }
        let mut aliases = self.chinese().map_or_else(Vec::new, |s| s.spellings(name));
        if self.0 & JAPANESE != 0 && name.chars().any(is_kana) {
            japanese(name, &mut aliases);
        }
        if self.0 & KOREAN != 0 && name.chars().any(is_hangul) {
            korean(name, &mut aliases);
        }
        aliases
    }

    pub(crate) fn score(
        self,
        pattern: &Pattern,
        name: &str,
        matcher: &mut Matcher,
        buf: &mut Vec<char>,
    ) -> Option<u32> {
        pattern
            .score(Utf32Str::new(name, buf), matcher)
            .or_else(|| {
                crate::pinyin::best_spelled(
                    pattern,
                    self.spellings(name).iter().map(String::as_str),
                    matcher,
                    buf,
                )
            })
    }

    pub(crate) fn indices(
        self,
        pattern: &Pattern,
        name: &str,
        matcher: &mut Matcher,
        buf: &mut Vec<char>,
        indices: &mut Vec<u32>,
    ) -> Option<u32> {
        let before = indices.len();
        if let Some(score) = pattern.indices(Utf32Str::new(name, buf), matcher, indices) {
            return Some(score);
        }
        indices.truncate(before);
        if let Some(score) = self
            .chinese()
            .and_then(|s| s.indices(pattern, name, matcher, buf, indices))
        {
            return Some(score);
        }
        let mut aliases = Vec::new();
        if self.0 & JAPANESE != 0 && name.chars().any(is_kana) {
            japanese(name, &mut aliases);
        }
        if self.0 & KOREAN != 0 && name.chars().any(is_hangul) {
            korean(name, &mut aliases);
        }
        let score =
            crate::pinyin::best_spelled(pattern, aliases.iter().map(String::as_str), matcher, buf)?;
        indices.extend(
            name.chars()
                .enumerate()
                .filter_map(|(ix, ch)| (is_kana(ch) || is_hangul(ch)).then_some(ix as u32)),
        );
        Some(score)
    }
}

fn is_kana(ch: char) -> bool {
    matches!(ch, '\u{3040}'..='\u{30ff}' | '\u{ff66}'..='\u{ff9f}')
}

fn is_hangul(ch: char) -> bool {
    matches!(ch, '가'..='힣')
}

fn japanese(name: &str, aliases: &mut Vec<String>) {
    const HALF_WIDTH: &str = "｡｢｣､･ｦｧｨｩｪｫｬｭｮｯｰｱｲｳｴｵｶｷｸｹｺｻｼｽｾｿﾀﾁﾂﾃﾄﾅﾆﾇﾈﾉﾊﾋﾌﾍﾎﾏﾐﾑﾒﾓﾔﾕﾖﾗﾘﾙﾚﾛﾜﾝﾞﾟ";
    const FULL_WIDTH: &str = "。「」、・ヲァィゥェォャュョッーアイウエオカキクケコサシスセソタチツテトナニヌネノハヒフヘホマミムメモヤユヨラリルレロワン\u{3099}\u{309a}";
    let hiragana: String = name
        .nfkc()
        .map(|ch| match ch {
            'ァ'..='ヶ' => char::from_u32(u32::from(ch) - 0x60).unwrap_or(ch),
            _ => ch,
        })
        .collect();
    let katakana: String = hiragana
        .chars()
        .map(|ch| match ch {
            'ぁ'..='ゖ' => char::from_u32(u32::from(ch) + 0x60).unwrap_or(ch),
            _ => ch,
        })
        .collect();
    let half: String = katakana
        .nfd()
        .map(|ch| {
            FULL_WIDTH
                .chars()
                .position(|c| c == ch)
                .and_then(|index| HALF_WIDTH.chars().nth(index))
                .unwrap_or(ch)
        })
        .collect();
    for text in [
        half,
        katakana,
        romaji(&hiragana, false, false),
        romaji(&hiragana, true, false),
        romaji(&hiragana, false, true),
        romaji(&hiragana, true, true),
        hiragana,
    ] {
        if text != name && !aliases.contains(&text) {
            aliases.push(text);
        }
    }
}

fn romaji(hiragana: &str, kunrei: bool, doubled_n: bool) -> String {
    let mut chars = hiragana.chars().peekable();
    let mut out = String::with_capacity(hiragana.len());
    let mut geminate = false;
    while let Some(ch) = chars.next() {
        if doubled_n && ch == 'ん' {
            out.push_str("nn");
            continue;
        }
        if ch == 'っ' {
            geminate = true;
            continue;
        }
        if ch == 'ー' {
            if let Some(vowel) = out.chars().next_back().filter(|ch| "aeiou".contains(*ch)) {
                out.push(vowel);
            }
            continue;
        }
        let mut syllable = kana(ch, kunrei);
        let yoon = chars
            .peek()
            .copied()
            .filter(|c| matches!(c, 'ゃ' | 'ゅ' | 'ょ'));
        let ending = yoon.filter(|_| {
            ch != 'ぃ' && !syllable.is_empty() && syllable.ends_with('i') && syllable.len() > 1
        });
        if ending.is_some() {
            syllable = &syllable[..syllable.len() - 1];
        }
        if geminate {
            if syllable.starts_with("ch") {
                out.push('t');
            } else if let Some(c) = syllable.chars().next() {
                out.push(c);
            }
            geminate = false;
        }
        if syllable.is_empty() {
            out.push(ch);
        } else {
            out.push_str(syllable);
        }
        if let Some(ending) = ending {
            chars.next();
            if kunrei || !matches!(syllable, "sh" | "ch" | "j") {
                out.push('y');
            }
            out.push(match ending {
                'ゃ' => 'a',
                'ゅ' => 'u',
                _ => 'o',
            });
        }
    }
    out
}

fn kana(ch: char, kunrei: bool) -> &'static str {
    const HEPBURN: [&str; 86] = [
        "a", "a", "i", "i", "u", "u", "e", "e", "o", "o", "ka", "ga", "ki", "gi", "ku", "gu", "ke",
        "ge", "ko", "go", "sa", "za", "shi", "ji", "su", "zu", "se", "ze", "so", "zo", "ta", "da",
        "chi", "ji", "", "tsu", "zu", "te", "de", "to", "do", "na", "ni", "nu", "ne", "no", "ha",
        "ba", "pa", "hi", "bi", "pi", "fu", "bu", "pu", "he", "be", "pe", "ho", "bo", "po", "ma",
        "mi", "mu", "me", "mo", "ya", "ya", "yu", "yu", "yo", "yo", "ra", "ri", "ru", "re", "ro",
        "wa", "wa", "wi", "we", "o", "n", "vu", "ka", "ke",
    ];
    if kunrei {
        match ch {
            'し' => return "si",
            'じ' | 'ぢ' => return "zi",
            'ち' => return "ti",
            'つ' => return "tu",
            'ふ' => return "hu",
            'を' => return "wo",
            _ => {}
        }
    }
    u32::from(ch)
        .checked_sub(0x3041)
        .and_then(|ix| HEPBURN.get(ix as usize))
        .copied()
        .unwrap_or("")
}

fn korean(name: &str, aliases: &mut Vec<String>) {
    const LEADS: [char; 19] = [
        'ㄱ', 'ㄲ', 'ㄴ', 'ㄷ', 'ㄸ', 'ㄹ', 'ㅁ', 'ㅂ', 'ㅃ', 'ㅅ', 'ㅆ', 'ㅇ', 'ㅈ', 'ㅉ', 'ㅊ',
        'ㅋ', 'ㅌ', 'ㅍ', 'ㅎ',
    ];
    const VOWELS: [char; 21] = [
        'ㅏ', 'ㅐ', 'ㅑ', 'ㅒ', 'ㅓ', 'ㅔ', 'ㅕ', 'ㅖ', 'ㅗ', 'ㅘ', 'ㅙ', 'ㅚ', 'ㅛ', 'ㅜ', 'ㅝ',
        'ㅞ', 'ㅟ', 'ㅠ', 'ㅡ', 'ㅢ', 'ㅣ',
    ];
    const TAILS: [char; 28] = [
        '\0', 'ㄱ', 'ㄲ', 'ㄳ', 'ㄴ', 'ㄵ', 'ㄶ', 'ㄷ', 'ㄹ', 'ㄺ', 'ㄻ', 'ㄼ', 'ㄽ', 'ㄾ', 'ㄿ',
        'ㅀ', 'ㅁ', 'ㅂ', 'ㅄ', 'ㅅ', 'ㅆ', 'ㅇ', 'ㅈ', 'ㅊ', 'ㅋ', 'ㅌ', 'ㅍ', 'ㅎ',
    ];
    const L: [&str; 19] = [
        "g", "kk", "n", "d", "tt", "r", "m", "b", "pp", "s", "ss", "", "j", "jj", "ch", "k", "t",
        "p", "h",
    ];
    const V: [&str; 21] = [
        "a", "ae", "ya", "yae", "eo", "e", "yeo", "ye", "o", "wa", "wae", "oe", "yo", "u", "wo",
        "we", "wi", "yu", "eu", "ui", "i",
    ];
    const T: [&str; 28] = [
        "", "k", "k", "k", "n", "n", "n", "t", "l", "k", "m", "l", "l", "l", "p", "l", "m", "p",
        "p", "t", "t", "ng", "t", "t", "k", "t", "p", "t",
    ];
    let mut initials = String::new();
    let mut jamo = String::new();
    let mut roman = String::new();
    let mut spoken = String::new();
    let mut carried_onset = None;
    let mut chars = name.chars().peekable();
    while let Some(ch) = chars.next() {
        if is_hangul(ch) {
            let code = (u32::from(ch) - 0xac00) as usize;
            let (lead, vowel, tail) = (code / 588, code / 28 % 21, code % 28);
            initials.push(LEADS[lead]);
            jamo.push(LEADS[lead]);
            jamo.push(VOWELS[vowel]);
            if tail != 0 {
                jamo.push(TAILS[tail]);
            }
            roman.push_str(L[lead]);
            roman.push_str(V[vowel]);
            roman.push_str(T[tail]);
            spoken.push_str(carried_onset.take().unwrap_or(L[lead]));
            spoken.push_str(V[vowel]);
            let next = chars.peek().copied().filter(|ch| is_hangul(*ch));
            let (final_sound, onset) = next.map_or((T[tail], None), |next| {
                let code = (u32::from(next) - 0xac00) as usize;
                korean_boundary(tail, T[tail], code / 588, code / 28 % 21)
            });
            spoken.push_str(final_sound);
            carried_onset = onset;
        } else {
            initials.push(ch);
            jamo.push(ch);
            roman.push(ch);
            spoken.push(ch);
        }
    }
    if spoken != roman {
        aliases.push(spoken);
    }
    aliases.extend([initials, jamo, name.nfd().collect(), roman]);
}

// Common adjacent-syllable pronunciation changes in Revised Romanization. Keep the spelling
// alias too, since name boundaries and irregular readings are not always inferable from a file name.
fn korean_boundary(
    tail: usize,
    coda: &'static str,
    next: usize,
    vowel: usize,
) -> (&'static str, Option<&'static str>) {
    const LIAISON: [(&str, &str); 28] = [
        ("", ""),
        ("", "g"),
        ("", "kk"),
        ("k", "s"),
        ("", "n"),
        ("n", "j"),
        ("", "n"),
        ("", "d"),
        ("", "r"),
        ("l", "g"),
        ("l", "m"),
        ("l", "b"),
        ("l", "s"),
        ("l", "t"),
        ("l", "p"),
        ("", "r"),
        ("", "m"),
        ("", "b"),
        ("p", "s"),
        ("", "s"),
        ("", "ss"),
        ("ng", ""),
        ("", "j"),
        ("", "ch"),
        ("", "k"),
        ("", "t"),
        ("", "p"),
        ("", ""),
    ];
    match (tail, coda, next) {
        (0, _, _) => ("", None),
        (7, _, 11) if vowel == 20 => ("", Some("j")),
        (25, _, 11) | (7 | 25, _, 18) if vowel == 20 => ("", Some("ch")),
        (_, _, 11) => (LIAISON[tail].0, Some(LIAISON[tail].1)),
        (_, "n", 5) | (_, "l", 2 | 5) => ("l", Some("l")),
        (_, "k", 2 | 6) => ("ng", None),
        (_, "t", 2 | 6) => ("n", None),
        (_, "p", 2 | 6) => ("m", None),
        (_, "k" | "ng", 5) => ("ng", Some("n")),
        (_, "t", 5) => ("n", Some("n")),
        (_, "p" | "m", 5) => ("m", Some("n")),
        (_, "k", 18) => ("", Some("k")),
        (_, "t", 18) => ("", Some("t")),
        (_, "p", 18) => ("", Some("p")),
        _ => (coda, None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nucleo::{
        Config,
        pattern::{CaseMatching, Normalization},
    };

    fn finds(policy: Transliteration, name: &str, query: &str) -> bool {
        let pattern = Pattern::parse(query, CaseMatching::Ignore, Normalization::Smart);
        policy
            .score(
                &pattern,
                name,
                &mut Matcher::new(Config::DEFAULT),
                &mut Vec::new(),
            )
            .is_some()
    }

    #[test]
    fn disabled_policies_do_not_generate_aliases() {
        let off = Transliteration::default();
        for (name, alias) in [("你好", "nihao"), ("ｶﾀｶﾅ", "katakana"), ("한글", "hangul")]
        {
            assert!(off.spellings(name).is_empty());
            assert!(finds(off, name, name));
            assert!(!finds(off, name, alias));
        }
    }

    #[test]
    fn enabled_policies_match_each_language_independently() {
        let chinese = Transliteration::new(Some(SearchSpelling::Pinyin), false, false);
        let japanese = Transliteration::new(None, true, false);
        let korean = Transliteration::new(None, false, true);
        assert!(finds(chinese, "你好", "nihao"));
        assert!(finds(chinese, "你好", "nh"));
        assert!(!finds(chinese, "ｶﾀｶﾅ", "katakana"));
        for query in ["shashin", "syasin", "shashinn", "しゃしん", "シャシン"] {
            assert!(finds(japanese, "ｼｬｼﾝ", query), "{query}");
        }
        assert!(finds(japanese, "しゃしん", "ｼｬｼﾝ"));
        assert!(finds(japanese, "サクラ", "sakura"));
        for query in ["ㅎㄱ", "ㅎㅏㄴㄱ", "\u{1112}\u{1161}\u{11ab}", "hangul"] {
            assert!(finds(korean, "한글", query), "{query}");
        }
        for (name, roman) in [
            ("한국어", "hangugeo"),
            ("국물", "gungmul"),
            ("신라", "silla"),
            ("같이", "gachi"),
        ] {
            assert!(finds(korean, name, roman), "{name}: {roman}");
        }
        assert!(!finds(korean, "你好", "nihao"));
    }

    #[test]
    fn on_disk_fingerprint_preserves_legacy_schemes_and_distinguishes_flags() {
        for value in 0..=5 {
            assert_eq!(
                Transliteration::from_byte(value).and_then(Transliteration::chinese),
                SearchSpelling::from_byte(value)
            );
        }
        let policy = Transliteration::new(None, true, true);
        assert_eq!(Transliteration::from_byte(policy.byte()), Some(policy));
        assert_ne!(Transliteration::default(), policy);
        assert_eq!(Transliteration::from_byte(0xff), None);
    }
}
