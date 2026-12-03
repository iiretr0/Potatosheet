//! A small backtracking regular-expression engine for REGEXTEST,
//! REGEXEXTRACT and REGEXREPLACE (PCRE-style syntax, as Excel uses).
//!
//! Supported: literals and escapes (`\d \w \s \D \W \S \b \B \n \t \r
//! \xhh \x{h…} \u{h…}`), `.`, classes (`[a-z]`, `[^…]`, `[[:alpha:]]`),
//! anchors `^ $ \A \z \Z`, groups (capturing, `(?:…)`, named `(?<n>…)` /
//! `(?P<n>…)`), alternation, greedy and lazy quantifiers (`* + ? {n,m}`),
//! lookahead and lookbehind (`(?=…) (?!…) (?<=…) (?<!…)`), backreferences
//! (`\1`, `\k<n>`) and flags `(?i) (?m) (?s) (?x)`, also scoped `(?i:…)`.
//!
//! Matching works on characters, not bytes. A step budget stops
//! catastrophic patterns (such as `(a*)*b` on long input) with an error
//! instead of hanging the spreadsheet.

use std::cell::Cell;

/// Upper bound on matcher steps for one search.
const STEP_BUDGET: u64 = 5_000_000;

#[derive(Debug, Clone)]
enum ClassItem {
    Range(char, char),
    Digit(bool),
    Word(bool),
    Space(bool),
}

#[derive(Debug, Clone)]
struct Class {
    items: Vec<ClassItem>,
    negated: bool,
}

impl Class {
    fn matches(&self, c: char, ci: bool) -> bool {
        let test = |c: char| {
            self.items.iter().any(|it| match *it {
                ClassItem::Range(a, b) => (a..=b).contains(&c),
                ClassItem::Digit(neg) => c.is_ascii_digit() != neg,
                ClassItem::Word(neg) => is_word(c) != neg,
                ClassItem::Space(neg) => c.is_whitespace() != neg,
            })
        };
        let hit = test(c) || (ci && (c.to_lowercase().any(test) || c.to_uppercase().any(test)));
        hit != self.negated
    }
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

#[derive(Debug, Clone)]
enum Node {
    Char(char, bool),
    Any(bool),
    Class(Class, bool),
    /// `^` (multiline when true).
    LineStart(bool),
    /// `$` (multiline when true).
    LineEnd(bool),
    TextStart,
    TextEnd,
    /// `\Z`: end, or before a final newline.
    TextEndNewline,
    WordBoundary(bool),
    Group(Box<Node>, Option<usize>),
    Concat(Vec<Node>),
    Alt(Vec<Node>),
    Repeat { node: Box<Node>, min: usize, max: Option<usize>, greedy: bool },
    Look { node: Box<Node>, ahead: bool, negate: bool },
    Backref(usize, bool),
}

#[derive(Clone, Copy, Default)]
struct Flags {
    ci: bool,
    multiline: bool,
    dotall: bool,
    extended: bool,
}

struct Parser {
    chars: Vec<char>,
    pos: usize,
    groups: usize,
    names: Vec<(String, usize)>,
}

type PResult<T> = Result<T, String>;

impl Parser {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn eat(&mut self, c: char) -> bool {
        if self.peek() == Some(c) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn skip_extended(&mut self, f: Flags) {
        if !f.extended {
            return;
        }
        loop {
            match self.peek() {
                Some(c) if c.is_whitespace() => self.pos += 1,
                Some('#') => {
                    while let Some(c) = self.peek() {
                        self.pos += 1;
                        if c == '\n' {
                            break;
                        }
                    }
                }
                _ => break,
            }
        }
    }

    fn alt(&mut self, f: &mut Flags) -> PResult<Node> {
        let mut branches = vec![self.concat(f)?];
        while self.eat('|') {
            branches.push(self.concat(f)?);
        }
        Ok(if branches.len() == 1 { branches.pop().expect("branch") } else { Node::Alt(branches) })
    }

    fn concat(&mut self, f: &mut Flags) -> PResult<Node> {
        let mut items = Vec::new();
        loop {
            self.skip_extended(*f);
            match self.peek() {
                None | Some('|') | Some(')') => break,
                _ => {}
            }
            // Inline flags `(?i)` change the flags for the rest of the group.
            if let Some(newf) = self.inline_flags(*f)? {
                *f = newf;
                continue;
            }
            let atom = self.atom(f)?;
            self.skip_extended(*f);
            let atom = self.quantifier(atom)?;
            items.push(atom);
        }
        Ok(if items.len() == 1 { items.pop().expect("item") } else { Node::Concat(items) })
    }

    /// `(?ims-ims)` on its own: the new flags.
    fn inline_flags(&mut self, f: Flags) -> PResult<Option<Flags>> {
        if self.peek() != Some('(') || self.chars.get(self.pos + 1) != Some(&'?') {
            return Ok(None);
        }
        let mut i = self.pos + 2;
        let mut nf = f;
        let mut on = true;
        let mut any = false;
        while let Some(&c) = self.chars.get(i) {
            match c {
                'i' => nf.ci = on,
                'm' => nf.multiline = on,
                's' => nf.dotall = on,
                'x' => nf.extended = on,
                '-' => on = false,
                ')' if any => {
                    self.pos = i + 1;
                    return Ok(Some(nf));
                }
                _ => return Ok(None),
            }
            any = true;
            i += 1;
        }
        Ok(None)
    }

    fn quantifier(&mut self, atom: Node) -> PResult<Node> {
        let (min, max) = match self.peek() {
            Some('*') => {
                self.pos += 1;
                (0, None)
            }
            Some('+') => {
                self.pos += 1;
                (1, None)
            }
            Some('?') => {
                self.pos += 1;
                (0, Some(1))
            }
            Some('{') => match self.braces() {
                Some(r) => r,
                None => return Ok(atom),
            },
            _ => return Ok(atom),
        };
        if matches!(atom, Node::LineStart(_) | Node::LineEnd(_) | Node::TextStart | Node::TextEnd | Node::WordBoundary(_)) {
            return Err("nothing to repeat".into());
        }
        if max.is_some_and(|m| m < min) {
            return Err("bad repetition range".into());
        }
        let greedy = !self.eat('?');
        // Possessive `+` is treated as greedy.
        self.eat('+');
        let r = Node::Repeat { node: Box::new(atom), min, max, greedy };
        if matches!(self.peek(), Some('*') | Some('+') | Some('?')) {
            return Err("nothing to repeat".into());
        }
        Ok(r)
    }

    /// `{n}`, `{n,}`, `{n,m}`; anything else is a literal brace.
    fn braces(&mut self) -> Option<(usize, Option<usize>)> {
        let start = self.pos;
        let rest: String = self.chars[self.pos + 1..].iter().take_while(|&&c| c != '}').collect();
        if self.pos + 1 + rest.chars().count() >= self.chars.len() {
            return None;
        }
        let parse = |s: &str| s.trim().parse::<usize>().ok();
        let r = match rest.split_once(',') {
            None => parse(&rest).map(|n| (n, Some(n))),
            Some((a, b)) if b.trim().is_empty() => parse(a).map(|n| (n, None)),
            Some((a, b)) => parse(a).zip(parse(b)).map(|(a, b)| (a, Some(b))),
        };
        match r {
            Some((min, max)) if min <= 100_000 && max.is_none_or(|m| m <= 100_000) => {
                self.pos = start + 1 + rest.chars().count() + 1;
                Some((min, max))
            }
            _ => None,
        }
    }

    fn atom(&mut self, f: &mut Flags) -> PResult<Node> {
        let c = self.peek().ok_or("unexpected end")?;
        self.pos += 1;
        Ok(match c {
            '.' => Node::Any(f.dotall),
            '^' => Node::LineStart(f.multiline),
            '$' => Node::LineEnd(f.multiline),
            '[' => Node::Class(self.class()?, f.ci),
            '(' => self.group(f)?,
            '\\' => self.escape(f, false)?,
            '*' | '+' | '?' => return Err("nothing to repeat".into()),
            c => Node::Char(c, f.ci),
        })
    }

    fn group(&mut self, f: &mut Flags) -> PResult<Node> {
        let mut inner_flags = *f;
        let capture = if self.eat('?') {
            match self.peek() {
                Some(':') => {
                    self.pos += 1;
                    None
                }
                Some('=') | Some('!') => {
                    let negate = self.peek() == Some('!');
                    self.pos += 1;
                    let node = self.alt(&mut inner_flags)?;
                    self.close()?;
                    return Ok(Node::Look { node: Box::new(node), ahead: true, negate });
                }
                Some('<') if matches!(self.chars.get(self.pos + 1), Some('=') | Some('!')) => {
                    let negate = self.chars[self.pos + 1] == '!';
                    self.pos += 2;
                    let node = self.alt(&mut inner_flags)?;
                    self.close()?;
                    return Ok(Node::Look { node: Box::new(node), ahead: false, negate });
                }
                Some('<') | Some('P') | Some('\'') => {
                    if self.peek() == Some('P') {
                        self.pos += 1;
                    }
                    let close = if self.eat('\'') {
                        '\''
                    } else if self.eat('<') {
                        '>'
                    } else {
                        return Err("bad group".into());
                    };
                    let name: String = self.chars[self.pos..].iter().take_while(|&&c| c != close).collect();
                    if name.is_empty() || !name.chars().all(is_word) {
                        return Err("bad group name".into());
                    }
                    self.pos += name.chars().count() + 1;
                    self.groups += 1;
                    self.names.push((name, self.groups));
                    Some(self.groups)
                }
                _ => {
                    // Scoped flags `(?i:…)`.
                    let mut on = true;
                    loop {
                        match self.peek() {
                            Some('i') => inner_flags.ci = on,
                            Some('m') => inner_flags.multiline = on,
                            Some('s') => inner_flags.dotall = on,
                            Some('x') => inner_flags.extended = on,
                            Some('-') => on = false,
                            Some(':') => {
                                self.pos += 1;
                                break;
                            }
                            _ => return Err("unknown group type".into()),
                        }
                        self.pos += 1;
                    }
                    None
                }
            }
        } else {
            self.groups += 1;
            Some(self.groups)
        };
        let node = self.alt(&mut inner_flags)?;
        self.close()?;
        Ok(Node::Group(Box::new(node), capture))
    }

    fn close(&mut self) -> PResult<()> {
        if self.eat(')') { Ok(()) } else { Err("missing )".into()) }
    }

    fn hex(&mut self) -> PResult<char> {
        let digits: String = if self.eat('{') {
            let d: String = self.chars[self.pos..].iter().take_while(|&&c| c != '}').collect();
            self.pos += d.chars().count() + 1;
            d
        } else {
            let d: String = self.chars[self.pos..].iter().take(2).collect();
            self.pos += d.chars().count();
            d
        };
        u32::from_str_radix(&digits, 16).ok().and_then(char::from_u32).ok_or_else(|| "bad hex escape".to_string())
    }

    fn escape(&mut self, f: &Flags, in_class: bool) -> PResult<Node> {
        let c = self.peek().ok_or("trailing backslash")?;
        self.pos += 1;
        let class = |item| Node::Class(Class { items: vec![item], negated: false }, false);
        Ok(match c {
            'd' => class(ClassItem::Digit(false)),
            'D' => class(ClassItem::Digit(true)),
            'w' => class(ClassItem::Word(false)),
            'W' => class(ClassItem::Word(true)),
            's' => class(ClassItem::Space(false)),
            'S' => class(ClassItem::Space(true)),
            'b' if in_class => Node::Char('\u{8}', false),
            'b' => Node::WordBoundary(false),
            'B' => Node::WordBoundary(true),
            'A' => Node::TextStart,
            'z' => Node::TextEnd,
            'Z' => Node::TextEndNewline,
            'n' => Node::Char('\n', false),
            'r' => Node::Char('\r', false),
            't' => Node::Char('\t', false),
            'f' => Node::Char('\u{c}', false),
            'v' => Node::Char('\u{b}', false),
            'e' => Node::Char('\u{1b}', false),
            '0' => Node::Char('\0', false),
            'x' | 'u' => Node::Char(self.hex()?, f.ci),
            'k' if !in_class => {
                let close = if self.eat('<') {
                    '>'
                } else if self.eat('{') {
                    '}'
                } else if self.eat('\'') {
                    '\''
                } else {
                    return Err("bad \\k".into());
                };
                let name: String = self.chars[self.pos..].iter().take_while(|&&c| c != close).collect();
                self.pos += name.chars().count() + 1;
                let idx = self.names.iter().find(|(n, _)| *n == name).map(|(_, i)| *i);
                match idx {
                    Some(i) => Node::Backref(i, f.ci),
                    None => return Err("unknown group name".into()),
                }
            }
            '1'..='9' if !in_class => {
                let mut n = c.to_digit(10).unwrap_or(0) as usize;
                while let Some(d) = self.peek().and_then(|c| c.to_digit(10)) {
                    if n * 10 + d as usize > self.groups.max(9) {
                        break;
                    }
                    n = n * 10 + d as usize;
                    self.pos += 1;
                }
                Node::Backref(n, f.ci)
            }
            c if c.is_alphanumeric() => return Err(format!("unknown escape \\{}", c)),
            c => Node::Char(c, f.ci),
        })
    }

    fn class(&mut self) -> PResult<Class> {
        let negated = self.eat('^');
        let mut items = Vec::new();
        let mut first = true;
        loop {
            let c = self.peek().ok_or("missing ]")?;
            if c == ']' && !first {
                self.pos += 1;
                break;
            }
            first = false;
            // POSIX classes.
            if c == '[' && self.chars.get(self.pos + 1) == Some(&':') {
                let rest: String = self.chars[self.pos + 2..].iter().collect();
                if let Some(end) = rest.find(":]") {
                    let name = &rest[..end];
                    let r = |a: char, b: char| ClassItem::Range(a, b);
                    let add: Vec<ClassItem> = match name {
                        "alpha" => vec![r('a', 'z'), r('A', 'Z')],
                        "digit" => vec![ClassItem::Digit(false)],
                        "alnum" => vec![r('a', 'z'), r('A', 'Z'), r('0', '9')],
                        "upper" => vec![r('A', 'Z')],
                        "lower" => vec![r('a', 'z')],
                        "space" => vec![ClassItem::Space(false)],
                        "word" => vec![ClassItem::Word(false)],
                        "xdigit" => vec![r('0', '9'), r('a', 'f'), r('A', 'F')],
                        "punct" => vec![r('!', '/'), r(':', '@'), r('[', '`'), r('{', '~')],
                        _ => return Err("unknown POSIX class".into()),
                    };
                    items.extend(add);
                    self.pos += 2 + name.chars().count() + 2;
                    continue;
                }
            }
            self.pos += 1;
            let lo = if c == '\\' {
                match self.escape(&Flags::default(), true)? {
                    Node::Char(ch, _) => ch,
                    Node::Class(cl, _) => {
                        items.extend(cl.items);
                        continue;
                    }
                    _ => return Err("bad escape in class".into()),
                }
            } else {
                c
            };
            if self.peek() == Some('-') && self.chars.get(self.pos + 1).is_some_and(|&n| n != ']') {
                self.pos += 1;
                let hc = self.peek().ok_or("missing ]")?;
                self.pos += 1;
                let hi = if hc == '\\' {
                    match self.escape(&Flags::default(), true)? {
                        Node::Char(ch, _) => ch,
                        _ => return Err("bad range".into()),
                    }
                } else {
                    hc
                };
                if hi < lo {
                    return Err("bad range".into());
                }
                items.push(ClassItem::Range(lo, hi));
            } else {
                items.push(ClassItem::Range(lo, lo));
            }
        }
        Ok(Class { items, negated })
    }
}

/// A compiled pattern.
#[derive(Debug, Clone)]
pub struct Regex {
    root: Node,
    groups: usize,
    names: Vec<(String, usize)>,
}

/// Capture positions (character indices); group 0 is the whole match.
pub type Captures = Vec<Option<(usize, usize)>>;

/// The search ran out of steps.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TooComplex;

struct Matcher<'r> {
    text: &'r [char],
    steps: Cell<u64>,
    out_of_steps: Cell<bool>,
}

type Cont<'k> = &'k mut dyn FnMut(usize, &mut Captures) -> bool;

impl Matcher<'_> {
    fn tick(&self) -> bool {
        let s = self.steps.get() + 1;
        self.steps.set(s);
        if s > STEP_BUDGET {
            self.out_of_steps.set(true);
            return false;
        }
        true
    }

    fn eq(a: char, b: char, ci: bool) -> bool {
        a == b || (ci && a.to_lowercase().eq(b.to_lowercase()))
    }

    fn m(&self, n: &Node, i: usize, caps: &mut Captures, k: Cont) -> bool {
        if !self.tick() || self.out_of_steps.get() {
            return false;
        }
        let t = self.text;
        match n {
            Node::Char(c, ci) => i < t.len() && Self::eq(t[i], *c, *ci) && k(i + 1, caps),
            Node::Any(dotall) => i < t.len() && (*dotall || t[i] != '\n') && k(i + 1, caps),
            Node::Class(cl, ci) => i < t.len() && cl.matches(t[i], *ci) && k(i + 1, caps),
            Node::LineStart(ml) => (i == 0 || (*ml && t[i - 1] == '\n')) && k(i, caps),
            Node::LineEnd(ml) => {
                (i == t.len() || (*ml && t[i] == '\n') || (!*ml && i + 1 == t.len() && t[i] == '\n')) && k(i, caps)
            }
            Node::TextStart => i == 0 && k(i, caps),
            Node::TextEnd => i == t.len() && k(i, caps),
            Node::TextEndNewline => (i == t.len() || (i + 1 == t.len() && t[i] == '\n')) && k(i, caps),
            Node::WordBoundary(neg) => {
                let before = i > 0 && is_word(t[i - 1]);
                let after = i < t.len() && is_word(t[i]);
                ((before != after) != *neg) && k(i, caps)
            }
            Node::Group(inner, None) => self.m(inner, i, caps, k),
            Node::Group(inner, Some(idx)) => {
                let idx = *idx;
                self.m(inner, i, caps, &mut |j, c: &mut Captures| {
                    let old = c[idx];
                    c[idx] = Some((i, j));
                    if k(j, c) {
                        return true;
                    }
                    c[idx] = old;
                    false
                })
            }
            Node::Concat(items) => self.seq(items, i, caps, k),
            Node::Alt(branches) => branches.iter().any(|b| self.m(b, i, caps, k)),
            Node::Repeat { node, min, max, greedy } => self.rep(node, *min, *max, *greedy, 0, i, caps, k),
            Node::Look { node, ahead, negate } => {
                let mut trial = caps.clone();
                let found = if *ahead {
                    self.m(node, i, &mut trial, &mut |_, _| true)
                } else {
                    (0..=i).rev().any(|s| self.m(node, s, &mut trial, &mut |j, _| j == i))
                };
                if *negate {
                    !found && k(i, caps)
                } else if found {
                    let saved = std::mem::replace(caps, trial);
                    if k(i, caps) {
                        return true;
                    }
                    *caps = saved;
                    false
                } else {
                    false
                }
            }
            Node::Backref(idx, ci) => match caps.get(*idx).copied().flatten() {
                Some((s, e)) => {
                    let len = e - s;
                    i + len <= t.len() && (0..len).all(|d| Self::eq(t[i + d], t[s + d], *ci)) && k(i + len, caps)
                }
                // An unset group matches the empty string (as in JavaScript).
                None => k(i, caps),
            },
        }
    }

    fn seq(&self, items: &[Node], i: usize, caps: &mut Captures, k: Cont) -> bool {
        match items.split_first() {
            None => k(i, caps),
            Some((first, rest)) => self.m(first, i, caps, &mut |j, c: &mut Captures| self.seq(rest, j, c, k)),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn rep(&self, node: &Node, min: usize, max: Option<usize>, greedy: bool, count: usize, i: usize, caps: &mut Captures, k: Cont) -> bool {
        if !self.tick() {
            return false;
        }
        let can_more = max.is_none_or(|m| count < m);
        let more = |caps: &mut Captures, k: Cont| {
            can_more
                && self.m(node, i, caps, &mut |j, c: &mut Captures| {
                    // Stop an empty iteration from looping forever.
                    if j == i && count >= min {
                        return false;
                    }
                    self.rep(node, min, max, greedy, count + 1, j, c, k)
                })
        };
        // Same alternatives, different order: that order is what makes a
        // quantifier greedy or lazy.
        #[allow(clippy::if_same_then_else)]
        if greedy {
            more(caps, k) || (count >= min && k(i, caps))
        } else {
            (count >= min && k(i, caps)) || more(caps, k)
        }
    }
}

impl Regex {
    /// Compile a pattern; `ignore_case` sets `(?i)` for the whole pattern.
    pub fn new(pattern: &str, ignore_case: bool) -> Result<Regex, String> {
        let mut p = Parser { chars: pattern.chars().collect(), pos: 0, groups: 0, names: Vec::new() };
        let mut flags = Flags { ci: ignore_case, ..Flags::default() };
        let root = p.alt(&mut flags)?;
        if p.pos < p.chars.len() {
            return Err("unmatched )".into());
        }
        // Backreferences must name an existing group.
        fn check(n: &Node, groups: usize) -> bool {
            match n {
                Node::Backref(i, _) => *i <= groups,
                Node::Group(x, _) | Node::Repeat { node: x, .. } | Node::Look { node: x, .. } => check(x, groups),
                Node::Concat(v) | Node::Alt(v) => v.iter().all(|x| check(x, groups)),
                _ => true,
            }
        }
        if !check(&root, p.groups) {
            return Err("reference to a group that does not exist".into());
        }
        Ok(Regex { root, groups: p.groups, names: p.names })
    }

    /// Number of capturing groups.
    pub fn group_count(&self) -> usize {
        self.groups
    }

    pub fn group_index(&self, name: &str) -> Option<usize> {
        self.names.iter().find(|(n, _)| n == name).map(|(_, i)| *i)
    }

    /// The first match starting at or after `start`.
    pub fn find_at(&self, text: &[char], start: usize) -> Result<Option<Captures>, TooComplex> {
        let m = Matcher { text, steps: Cell::new(0), out_of_steps: Cell::new(false) };
        for s in start..=text.len() {
            let mut caps: Captures = vec![None; self.groups + 1];
            let mut end = None;
            let mut result: Captures = Vec::new();
            let ok = m.m(&self.root, s, &mut caps, &mut |j, c: &mut Captures| {
                end = Some(j);
                result = c.clone();
                true
            });
            if m.out_of_steps.get() {
                return Err(TooComplex);
            }
            if ok {
                result[0] = Some((s, end.unwrap_or(s)));
                return Ok(Some(result));
            }
        }
        Ok(None)
    }

    /// All non-overlapping matches.
    pub fn find_all(&self, text: &[char]) -> Result<Vec<Captures>, TooComplex> {
        let mut out = Vec::new();
        let mut at = 0;
        while at <= text.len() {
            match self.find_at(text, at)? {
                Some(c) => {
                    let (s, e) = c[0].expect("whole match");
                    at = if e == s { e + 1 } else { e };
                    out.push(c);
                }
                None => break,
            }
        }
        Ok(out)
    }

    pub fn is_match(&self, text: &[char]) -> Result<bool, TooComplex> {
        Ok(self.find_at(text, 0)?.is_some())
    }

    /// Expand `$1`, `${name}`, `$0`/`$&` and `$$` in a replacement.
    pub fn expand(&self, replacement: &str, text: &[char], caps: &Captures) -> String {
        let group = |i: usize| caps.get(i).copied().flatten().map(|(s, e)| text[s..e].iter().collect::<String>()).unwrap_or_default();
        let r: Vec<char> = replacement.chars().collect();
        let mut out = String::new();
        let mut i = 0;
        while i < r.len() {
            if r[i] == '$' && i + 1 < r.len() {
                let n = r[i + 1];
                if n == '$' {
                    out.push('$');
                    i += 2;
                    continue;
                }
                if n == '&' {
                    out.push_str(&group(0));
                    i += 2;
                    continue;
                }
                if n == '{' {
                    let name: String = r[i + 2..].iter().take_while(|&&c| c != '}').collect();
                    if i + 2 + name.chars().count() < r.len() {
                        let idx = name.parse::<usize>().ok().or_else(|| self.group_index(&name));
                        if let Some(idx) = idx.filter(|&x| x <= self.groups) {
                            out.push_str(&group(idx));
                            i += 3 + name.chars().count();
                            continue;
                        }
                    }
                }
                if n.is_ascii_digit() {
                    let mut idx = n.to_digit(10).unwrap_or(0) as usize;
                    let mut j = i + 2;
                    if let Some(d) = r.get(j).and_then(|c| c.to_digit(10)) {
                        let two = idx * 10 + d as usize;
                        if two <= self.groups {
                            idx = two;
                            j += 1;
                        }
                    }
                    if idx <= self.groups {
                        out.push_str(&group(idx));
                        i = j;
                        continue;
                    }
                }
            }
            out.push(r[i]);
            i += 1;
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn find(p: &str, t: &str) -> Option<String> {
        let re = Regex::new(p, false).expect("pattern");
        let chars: Vec<char> = t.chars().collect();
        re.find_at(&chars, 0).expect("budget").map(|c| {
            let (s, e) = c[0].expect("match");
            chars[s..e].iter().collect()
        })
    }

    #[test]
    fn basics() {
        assert_eq!(find("b+", "abbbc").as_deref(), Some("bbb"));
        assert_eq!(find("b+?", "abbbc").as_deref(), Some("b"));
        assert_eq!(find("a.c", "xabcx").as_deref(), Some("abc"));
        assert_eq!(find("^abc$", "abc").as_deref(), Some("abc"));
        assert_eq!(find("^b", "abc"), None);
        assert_eq!(find("\\d{3}-\\d{4}", "call 555-1234 now").as_deref(), Some("555-1234"));
        assert_eq!(find("[A-Z][a-z]+", "hello World").as_deref(), Some("World"));
        assert_eq!(find("[^a-z ]+", "abc 123 def").as_deref(), Some("123"));
        assert_eq!(find("cat|dog", "hotdog").as_deref(), Some("dog"));
        assert_eq!(find("\\bis\\b", "this is").as_deref(), Some("is"));
        assert_eq!(find("x{2,3}", "xxxxx").as_deref(), Some("xxx"));
        assert_eq!(find("a{,2}", "a{,2}").as_deref(), Some("a{,2}"));
        assert_eq!(find("(?i)HELLO", "say hello").as_deref(), Some("hello"));
        assert_eq!(find("a(?i:B)c", "abc").as_deref(), Some("abc"));
        assert_eq!(find("a(?i:B)c", "abC"), None);
        assert_eq!(find("[[:digit:]]+", "ab42").as_deref(), Some("42"));
        assert_eq!(find("é+", "caféé").as_deref(), Some("éé"));
        assert_eq!(find("\\x41\\u{263A}", "A☺").as_deref(), Some("A☺"));
    }

    #[test]
    fn groups_and_lookaround() {
        assert_eq!(find("(\\w)\\1", "abccd").as_deref(), Some("cc"));
        assert_eq!(find("(?<q>['\"]).*?\\k<q>", "say 'hi' now").as_deref(), Some("'hi'"));
        assert_eq!(find("\\d+(?= dollars)", "10 euros 20 dollars").as_deref(), Some("20"));
        assert_eq!(find("\\d+(?! dollars)\\b", "20 dollars 30 euros").as_deref(), Some("30"));
        assert_eq!(find("(?<=\\$)\\d+", "cost: $45").as_deref(), Some("45"));
        assert_eq!(find("(?<!\\$)\\b\\d+", "$45 or 50").as_deref(), Some("50"));
        assert_eq!(find("(?m)^b", "a\nb").as_deref(), Some("b"));
        assert_eq!(find("a.b", "a\nb"), None);
        assert_eq!(find("(?s)a.b", "a\nb").as_deref(), Some("a\nb"));
        assert_eq!(find("(?x) a b # comment", "ab").as_deref(), Some("ab"));
    }

    #[test]
    fn errors_and_budget() {
        for bad in ["(", "a)", "[a-", "*a", "a**", "\\q", "(?<n>a)\\k<m>", "\\2(a)", "[z-a]"] {
            assert!(Regex::new(bad, false).is_err(), "{} should fail", bad);
        }
        let re = Regex::new("(a*)*b", false).expect("pattern");
        let text: Vec<char> = "a".repeat(40).chars().collect();
        assert_eq!(re.find_at(&text, 0), Err(TooComplex));
    }

    #[test]
    fn replacement_expansion() {
        let re = Regex::new("(?<first>\\w+) (\\w+)", false).expect("pattern");
        let text: Vec<char> = "John Smith".chars().collect();
        let caps = re.find_at(&text, 0).expect("budget").expect("match");
        assert_eq!(re.expand("$2, $1", &text, &caps), "Smith, John");
        assert_eq!(re.expand("${first}!$$", &text, &caps), "John!$");
        assert_eq!(re.expand("[$0]", &text, &caps), "[John Smith]");
        assert_eq!(re.expand("$9", &text, &caps), "$9");
        let all = Regex::new("\\d", false).expect("pattern").find_all(&"a1b22".chars().collect::<Vec<_>>()).expect("budget");
        assert_eq!(all.len(), 3);
        let empty = Regex::new("x*", false).expect("pattern").find_all(&"ab".chars().collect::<Vec<_>>()).expect("budget");
        assert_eq!(empty.len(), 3);
    }
}
