//! Lightweight, zero-dependency, step-bounded regular expression engine shared by search queries
//! and batch rename.
//!
//! Supports literals, `.`, `^`, `$`, `\b`, `\B`, `\d`/`\D`/`\w`/`\W`/`\s`/`\S`, character classes
//! `[a-z]` / `[^...]`, alternation `a|b`, capturing `(...)` and non-capturing `(?:...)` groups,
//! and greedy or lazy quantifiers (`*`, `+`, `?`, `{m}`, `{m,}`, `{m,n}`). Every match attempt is
//! capped by [`MAX_REGEX_STEPS`] so pathological patterns never stall the UI.

use std::cell::Cell;

/// Maximum VM steps per match attempt so pathological regexes never stall the UI.
const MAX_REGEX_STEPS: usize = 50_000;
/// Maximum group nesting depth accepted when compiling a regex.
const MAX_REGEX_DEPTH: usize = 64;
/// Maximum matcher call recursion depth per match attempt.
const MAX_MATCH_DEPTH: usize = 256;

#[derive(Clone, Debug)]
enum RegexNode {
    Seq(Vec<Self>),
    Alt(Vec<Self>),
    Group(usize, Box<Self>),
    Repeat {
        node: Box<Self>,
        min: usize,
        max: Option<usize>,
        lazy: bool,
    },
    Atom(Atom),
}

#[derive(Clone, Debug)]
enum Atom {
    Literal(char),
    Any,
    Start,
    End,
    WordBoundary {
        negated: bool,
    },
    Class {
        negated: bool,
        ranges: Vec<(char, char)>,
        specials: Vec<CharClass>,
    },
    Special(CharClass),
}

#[derive(Clone, Copy, Debug)]
enum CharClass {
    Digit,
    NonDigit,
    Word,
    NonWord,
    Space,
    NonSpace,
}

/// A compiled regular expression.
#[derive(Clone, Debug)]
pub struct CompiledRegex {
    root: RegexNode,
    groups: usize,
    case_sensitive: bool,
}

/// One regex match with byte offsets and capture group spans (`captures[0]` is the full match).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RegexMatch {
    /// Start byte offset in the input string.
    pub start: usize,
    /// End byte offset in the input string.
    pub end: usize,
    /// Capture group byte spans (`captures[0]` = full match, `captures[1..]` = groups `$1..`).
    pub captures: Vec<Option<(usize, usize)>>,
}

type CaptureSpan = Option<(usize, usize)>;
type MatchContinuation<'a> = dyn FnMut(usize, &[CaptureSpan]) -> bool + 'a;

struct RegexParser<'a> {
    chars: &'a [char],
    pos: usize,
    groups: usize,
    depth: usize,
}

/// Compiles `pattern` into a [`CompiledRegex`].
///
/// # Errors
/// Returns a human-readable syntax error message if `pattern` is malformed.
pub fn parse_regex(pattern: &str, case_sensitive: bool) -> Result<CompiledRegex, String> {
    let chars: Vec<char> = pattern.chars().collect();
    let mut parser = RegexParser {
        chars: &chars,
        pos: 0,
        groups: 0,
        depth: 0,
    };
    let root = parser.parse_alt()?;
    if parser.pos < parser.chars.len() {
        return Err(format!("Unexpected '{}'", parser.chars[parser.pos]));
    }
    Ok(CompiledRegex {
        root,
        groups: parser.groups,
        case_sensitive,
    })
}

/// Converts a shell-style glob (`*` = any chars, `?` = any single char) to a regex pattern string
/// that matches anywhere inside a filename.
pub fn glob_to_regex_pattern(glob: &str) -> String {
    let mut out = String::with_capacity(glob.len() * 2);
    for c in glob.chars() {
        match c {
            '*' => out.push_str(".*"),
            '?' => out.push('.'),
            '.' | '+' | '(' | ')' | '[' | ']' | '{' | '}' | '^' | '$' | '|' | '\\' => {
                out.push('\\');
                out.push(c);
            }
            other => out.push(other),
        }
    }
    out
}

impl RegexParser<'_> {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn next(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.pos += 1;
        Some(c)
    }

    fn parse_alt(&mut self) -> Result<RegexNode, String> {
        let mut branches = vec![self.parse_seq()?];
        while self.peek() == Some('|') {
            self.pos += 1;
            branches.push(self.parse_seq()?);
        }
        Ok(if branches.len() == 1 {
            branches.pop().unwrap_or(RegexNode::Seq(Vec::new()))
        } else {
            RegexNode::Alt(branches)
        })
    }

    fn parse_seq(&mut self) -> Result<RegexNode, String> {
        let mut items = Vec::new();
        while let Some(c) = self.peek() {
            if matches!(c, ')' | '|') {
                break;
            }
            let atom = self.parse_atom()?;
            let quantified = self.parse_quantifier(atom)?;
            items.push(quantified);
        }
        Ok(if items.len() == 1 {
            items.pop().unwrap_or(RegexNode::Seq(Vec::new()))
        } else {
            RegexNode::Seq(items)
        })
    }

    fn parse_atom(&mut self) -> Result<RegexNode, String> {
        let c = self
            .next()
            .ok_or_else(|| "Unexpected end of pattern".to_owned())?;
        match c {
            '(' => {
                if self.depth >= MAX_REGEX_DEPTH {
                    return Err("Regex nesting too deep".to_owned());
                }
                self.depth += 1;
                let non_capturing =
                    self.peek() == Some('?') && self.chars.get(self.pos + 1) == Some(&':');
                let id = if non_capturing {
                    self.pos += 2;
                    None
                } else {
                    self.groups += 1;
                    Some(self.groups)
                };
                let inner = self.parse_alt();
                self.depth -= 1;
                let inner = inner?;
                if self.next() != Some(')') {
                    return Err("Unclosed '('".to_owned());
                }
                Ok(match id {
                    Some(group) => RegexNode::Group(group, Box::new(inner)),
                    None => inner,
                })
            }
            '[' => self.parse_class(),
            '.' => Ok(RegexNode::Atom(Atom::Any)),
            '^' => Ok(RegexNode::Atom(Atom::Start)),
            '$' => Ok(RegexNode::Atom(Atom::End)),
            '\\' => Ok(RegexNode::Atom(self.parse_escape()?)),
            '*' | '+' | '?' => Err(format!("Nothing to repeat before '{c}'")),
            other => Ok(RegexNode::Atom(Atom::Literal(other))),
        }
    }

    fn parse_escape(&mut self) -> Result<Atom, String> {
        let c = self.next().ok_or_else(|| "Trailing '\\'".to_owned())?;
        Ok(match c {
            'd' => Atom::Special(CharClass::Digit),
            'D' => Atom::Special(CharClass::NonDigit),
            'w' => Atom::Special(CharClass::Word),
            'W' => Atom::Special(CharClass::NonWord),
            's' => Atom::Special(CharClass::Space),
            'S' => Atom::Special(CharClass::NonSpace),
            'b' => Atom::WordBoundary { negated: false },
            'B' => Atom::WordBoundary { negated: true },
            't' => Atom::Literal('\t'),
            'n' => Atom::Literal('\n'),
            'r' => Atom::Literal('\r'),
            other => Atom::Literal(other),
        })
    }

    fn parse_class(&mut self) -> Result<RegexNode, String> {
        let negated = if self.peek() == Some('^') {
            self.pos += 1;
            true
        } else {
            false
        };
        let mut ranges = Vec::new();
        let mut specials = Vec::new();
        let mut first = true;
        while let Some(c) = self.next() {
            if c == ']' && !first {
                return Ok(RegexNode::Atom(Atom::Class {
                    negated,
                    ranges,
                    specials,
                }));
            }
            first = false;
            if c == '\\' {
                match self.parse_escape()? {
                    Atom::Special(sc) => specials.push(sc),
                    Atom::Literal(ch) => ranges.push((ch, ch)),
                    _ => {}
                }
                continue;
            }
            if self.peek() == Some('-') && self.chars.get(self.pos + 1).is_some_and(|&n| n != ']') {
                self.pos += 1;
                let end = self.next().ok_or_else(|| "Unclosed '['".to_owned())?;
                if c > end {
                    return Err(format!("Invalid character range '{c}-{end}'"));
                }
                ranges.push((c, end));
            } else {
                ranges.push((c, c));
            }
        }
        Err("Unclosed '['".to_owned())
    }

    fn parse_quantifier(&mut self, node: RegexNode) -> Result<RegexNode, String> {
        let bounds = match self.peek() {
            Some('*') => {
                self.pos += 1;
                Some((0, None))
            }
            Some('+') => {
                self.pos += 1;
                Some((1, None))
            }
            Some('?') => {
                self.pos += 1;
                Some((0, Some(1)))
            }
            Some('{') => self.try_parse_brace_quantifier()?,
            _ => None,
        };
        let Some((min, max)) = bounds else {
            return Ok(node);
        };
        let lazy = if self.peek() == Some('?') {
            self.pos += 1;
            true
        } else {
            false
        };
        Ok(RegexNode::Repeat {
            node: Box::new(node),
            min,
            max,
            lazy,
        })
    }

    fn try_parse_brace_quantifier(&mut self) -> Result<Option<(usize, Option<usize>)>, String> {
        let saved = self.pos;
        self.pos += 1;
        let Some(min) = self.parse_uint() else {
            self.pos = saved;
            return Ok(None);
        };
        let max = if self.peek() == Some(',') {
            self.pos += 1;
            if self.peek() == Some('}') {
                None
            } else {
                let Some(upper) = self.parse_uint() else {
                    self.pos = saved;
                    return Ok(None);
                };
                if upper < min {
                    return Err(format!("Invalid quantifier '{{{min},{upper}}}'"));
                }
                Some(upper)
            }
        } else {
            Some(min)
        };
        if self.peek() != Some('}') {
            self.pos = saved;
            return Ok(None);
        }
        self.pos += 1;
        Ok(Some((min, max)))
    }

    fn parse_uint(&mut self) -> Option<usize> {
        let start = self.pos;
        while self.peek().is_some_and(|c| c.is_ascii_digit()) {
            self.pos += 1;
        }
        if self.pos == start {
            return None;
        }
        let s: String = self.chars[start..self.pos].iter().collect();
        s.parse::<usize>().ok()
    }
}

impl CompiledRegex {
    /// Returns `true` if this regex matches anywhere within `text`.
    pub fn is_match(&self, text: &str) -> bool {
        let chars: Vec<(usize, char)> = text.char_indices().collect();
        let max_start = if starts_with_anchor(&self.root) {
            0
        } else {
            chars.len()
        };
        let steps = Cell::new(0usize);
        let mut no_caps = [];
        for index in 0..=max_start {
            if steps.get() > MAX_REGEX_STEPS {
                break;
            }
            if self.match_node(
                &self.root,
                &chars,
                index,
                &mut no_caps,
                &steps,
                0,
                &mut |_, _| true,
            ) {
                return true;
            }
        }
        false
    }

    /// Finds the first match (`match_all = false`) or all non-overlapping matches (`match_all = true`).
    pub fn find_all(&self, text: &str, match_all: bool) -> Vec<RegexMatch> {
        let chars: Vec<(usize, char)> = text.char_indices().collect();
        let max_start = if starts_with_anchor(&self.root) {
            0
        } else {
            chars.len()
        };
        let steps = Cell::new(0usize);
        let mut results = Vec::new();
        let mut index = 0;
        let mut caps = vec![None; self.groups + 1];
        while index <= max_start {
            if steps.get() > MAX_REGEX_STEPS {
                break;
            }
            let mut best = None;
            caps.fill(None);
            self.match_node(
                &self.root,
                &chars,
                index,
                &mut caps,
                &steps,
                0,
                &mut |end, caps| {
                    best = Some((end, caps.to_vec()));
                    true
                },
            );
            if let Some((end, mut caps)) = best {
                let start_byte = byte_at(&chars, index, text.len());
                let end_byte = byte_at(&chars, end, text.len());
                caps[0] = Some((start_byte, end_byte));
                let byte_caps = caps
                    .into_iter()
                    .enumerate()
                    .map(|(i, span)| {
                        if i == 0 {
                            span
                        } else {
                            span.map(|(s, e)| {
                                (
                                    byte_at(&chars, s, text.len()),
                                    byte_at(&chars, e, text.len()),
                                )
                            })
                        }
                    })
                    .collect();
                results.push(RegexMatch {
                    start: start_byte,
                    end: end_byte,
                    captures: byte_caps,
                });
                if !match_all {
                    break;
                }
                index = if end > index { end } else { index + 1 };
            } else {
                index += 1;
            }
        }
        results
    }

    fn match_node(
        &self,
        node: &RegexNode,
        chars: &[(usize, char)],
        pos: usize,
        caps: &mut [CaptureSpan],
        steps: &Cell<usize>,
        depth: usize,
        next_match: &mut MatchContinuation<'_>,
    ) -> bool {
        let next_step = steps.get() + 1;
        steps.set(next_step);
        if next_step > MAX_REGEX_STEPS || depth > MAX_MATCH_DEPTH {
            return false;
        }
        match node {
            RegexNode::Atom(atom) => self
                .match_atom(atom, chars, pos)
                .is_some_and(|next| next_match(next, caps)),
            RegexNode::Seq(items) => {
                self.match_seq(items, chars, pos, caps, steps, depth + 1, next_match)
            }
            RegexNode::Alt(branches) => {
                if caps.is_empty() {
                    return branches.iter().any(|branch| {
                        self.match_node(branch, chars, pos, caps, steps, depth + 1, next_match)
                    });
                }
                for branch in branches {
                    let saved = caps.to_owned();
                    if self.match_node(branch, chars, pos, caps, steps, depth + 1, next_match) {
                        return true;
                    }
                    caps.copy_from_slice(&saved);
                }
                false
            }
            RegexNode::Group(id, inner) => {
                if caps.is_empty() {
                    return self.match_node(inner, chars, pos, caps, steps, depth + 1, next_match);
                }
                let prev = caps[*id];
                let ok = self.match_node(
                    inner,
                    chars,
                    pos,
                    caps,
                    steps,
                    depth + 1,
                    &mut |end, inner_caps| {
                        with_caps_copy(inner_caps, |updated| {
                            if let Some(slot) = updated.get_mut(*id) {
                                *slot = Some((pos, end));
                            }
                            next_match(end, updated)
                        })
                    },
                );
                if !ok {
                    caps[*id] = prev;
                }
                ok
            }
            RegexNode::Repeat {
                node: inner,
                min,
                max,
                lazy,
            } => self.match_repeat(
                inner,
                (*min, *max, *lazy),
                0,
                chars,
                pos,
                caps,
                steps,
                depth + 1,
                next_match,
            ),
        }
    }

    fn match_seq(
        &self,
        items: &[RegexNode],
        chars: &[(usize, char)],
        pos: usize,
        caps: &mut [CaptureSpan],
        steps: &Cell<usize>,
        depth: usize,
        next_match: &mut MatchContinuation<'_>,
    ) -> bool {
        if depth > MAX_MATCH_DEPTH {
            return false;
        }
        let Some((first, rest)) = items.split_first() else {
            return next_match(pos, caps);
        };
        with_caps_copy(caps, |next_caps| {
            self.match_node(
                first,
                chars,
                pos,
                next_caps,
                steps,
                depth + 1,
                &mut |next_pos, mid_caps| {
                    with_caps_copy(mid_caps, |rest_caps| {
                        self.match_seq(
                            rest,
                            chars,
                            next_pos,
                            rest_caps,
                            steps,
                            depth + 1,
                            next_match,
                        )
                    })
                },
            )
        })
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "backtracking regex repeat needs cursor, bounds, captures, shared step budget, and depth"
    )]
    fn match_repeat(
        &self,
        inner: &RegexNode,
        (min, max, lazy): (usize, Option<usize>, bool),
        count: usize,
        chars: &[(usize, char)],
        pos: usize,
        caps: &mut [CaptureSpan],
        steps: &Cell<usize>,
        depth: usize,
        next_match: &mut MatchContinuation<'_>,
    ) -> bool {
        let next_step = steps.get() + 1;
        steps.set(next_step);
        if next_step > MAX_REGEX_STEPS || depth > MAX_MATCH_DEPTH {
            return false;
        }
        let can_more = max.is_none_or(|m| count < m);
        if lazy && count >= min && next_match(pos, caps) {
            return true;
        }
        if can_more {
            let matched = with_caps_copy(caps, |next_caps| {
                self.match_node(
                    inner,
                    chars,
                    pos,
                    next_caps,
                    steps,
                    depth + 1,
                    &mut |next_pos, mid_caps| {
                        // Prevent infinite loop on empty matches once `min` is satisfied.
                        if next_pos == pos && count >= min {
                            return false;
                        }
                        with_caps_copy(mid_caps, |rec_caps| {
                            self.match_repeat(
                                inner,
                                (min, max, lazy),
                                count + 1,
                                chars,
                                next_pos,
                                rec_caps,
                                steps,
                                depth + 1,
                                next_match,
                            )
                        })
                    },
                )
            });
            if matched {
                return true;
            }
        }
        if !lazy && count >= min {
            return next_match(pos, caps);
        }
        false
    }

    fn match_atom(&self, atom: &Atom, chars: &[(usize, char)], pos: usize) -> Option<usize> {
        match atom {
            Atom::Start => (pos == 0).then_some(pos),
            Atom::End => (pos == chars.len()).then_some(pos),
            Atom::WordBoundary { negated } => {
                let prev_word = pos
                    .checked_sub(1)
                    .and_then(|i| chars.get(i))
                    .is_some_and(|&(_, c)| is_word(c));
                let next_word = chars.get(pos).is_some_and(|&(_, c)| is_word(c));
                let boundary = prev_word != next_word;
                (boundary != *negated).then_some(pos)
            }
            Atom::Any => chars.get(pos).map(|_| pos + 1),
            Atom::Literal(expected) => {
                let &(_, actual) = chars.get(pos)?;
                chars_equal(actual, *expected, self.case_sensitive).then_some(pos + 1)
            }
            Atom::Special(sc) => {
                let &(_, actual) = chars.get(pos)?;
                match_special(*sc, actual).then_some(pos + 1)
            }
            Atom::Class {
                negated,
                ranges,
                specials,
            } => {
                let &(_, actual) = chars.get(pos)?;
                let in_range = ranges.iter().any(|&(lo, hi)| {
                    if self.case_sensitive {
                        actual >= lo && actual <= hi
                    } else {
                        let a = actual.to_lowercase().next().unwrap_or(actual);
                        let l = lo.to_lowercase().next().unwrap_or(lo);
                        let h = hi.to_lowercase().next().unwrap_or(hi);
                        a >= l && a <= h
                    }
                });
                let hit = in_range || specials.iter().any(|&sc| match_special(sc, actual));
                (hit != *negated).then_some(pos + 1)
            }
        }
    }
}

fn starts_with_anchor(node: &RegexNode) -> bool {
    match node {
        RegexNode::Atom(Atom::Start) => true,
        RegexNode::Group(_, inner) => starts_with_anchor(inner),
        RegexNode::Seq(items) => items.first().is_some_and(starts_with_anchor),
        RegexNode::Alt(branches) => !branches.is_empty() && branches.iter().all(starts_with_anchor),
        RegexNode::Repeat { node, min, .. } => *min > 0 && starts_with_anchor(node),
        RegexNode::Atom(_) => false,
    }
}

fn with_caps_copy(caps: &[CaptureSpan], f: impl FnOnce(&mut [CaptureSpan]) -> bool) -> bool {
    if caps.is_empty() {
        f(&mut [])
    } else {
        let mut copy = caps.to_vec();
        f(&mut copy)
    }
}

fn byte_at(chars: &[(usize, char)], idx: usize, total: usize) -> usize {
    chars.get(idx).map_or(total, |&(b, _)| b)
}

fn chars_equal(a: char, b: char, case_sensitive: bool) -> bool {
    if case_sensitive {
        a == b
    } else {
        a.to_lowercase().eq(b.to_lowercase())
    }
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn match_special(sc: CharClass, c: char) -> bool {
    match sc {
        CharClass::Digit => c.is_ascii_digit(),
        CharClass::NonDigit => !c.is_ascii_digit(),
        CharClass::Word => is_word(c),
        CharClass::NonWord => !is_word(c),
        CharClass::Space => c.is_whitespace(),
        CharClass::NonSpace => !c.is_whitespace(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_groups_boundaries_and_globs() {
        let re = parse_regex(r"^IMG_(\d{4})\.(jpg|png)$", false).unwrap();
        assert!(re.is_match("img_2026.JPG"));
        assert!(!re.is_match("photo_2026.jpg"));
        let hits = re.find_all("IMG_0042.png", false);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].captures[1], Some((4, 8)));

        let boundary = parse_regex(r"\bcat\b", false).unwrap();
        assert!(boundary.is_match("my cat photo.jpg"));
        assert!(!boundary.is_match("catalog.pdf"));

        let glob = parse_regex(&glob_to_regex_pattern("report_202?.pdf"), false).unwrap();
        assert!(glob.is_match("report_2026.pdf"));
        assert!(!glob.is_match("report_20260.pdf"));
    }

    #[test]
    fn deep_nesting_and_redos_are_bounded() {
        let deep = format!("{}a{}", "(".repeat(100), ")".repeat(100));
        assert!(parse_regex(&deep, false).is_err());

        let evil = parse_regex("(a+)+b", false).unwrap();
        let long = "a".repeat(120);
        assert!(!evil.is_match(&long));
    }
}
