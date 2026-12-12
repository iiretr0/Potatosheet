//! XML text escaping for the file writers, and a small pull reader for
//! the parts of Office files that the spreadsheet library does not read.

/// Escape element text. XML 1.0 cannot hold most control characters:
/// in Office files they are written as `_x0001_` (and a literal `_x` that
/// looks like such an escape is protected as `_x005F_x`); in OpenDocument
/// files, where no such convention exists, they are dropped.
pub fn text(s: &str, office_escapes: bool) -> String {
    let mut out = String::with_capacity(s.len());
    let chars: Vec<char> = s.chars().collect();
    for (i, &c) in chars.iter().enumerate() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\t' | '\n' | '\r' => out.push(c),
            c if (c as u32) < 0x20 || c == '\u{FFFE}' || c == '\u{FFFF}' => {
                if office_escapes {
                    out.push_str(&format!("_x{:04X}_", c as u32));
                }
            }
            '_' if office_escapes && looks_like_escape(&chars[i..]) => out.push_str("_x005F_"),
            c => out.push(c),
        }
    }
    out
}

/// `_xHHHH_` at the start of `rest`.
fn looks_like_escape(rest: &[char]) -> bool {
    rest.len() >= 7
        && rest[1] == 'x'
        && rest[2..6].iter().all(|c| c.is_ascii_hexdigit())
        && rest[6] == '_'
}

/// Escape an attribute value (quotes and line breaks too).
pub fn attr(s: &str) -> String {
    text(s, false)
        .replace('"', "&quot;")
        .replace('\n', "&#10;")
        .replace('\r', "&#13;")
        .replace('\t', "&#9;")
}

/// One step through an XML document.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// An element opens. Names lose their namespace prefix. A self-closing
    /// element gives `Start` then `End`.
    Start { name: String, attrs: Vec<(String, String)> },
    End { name: String },
    Text(String),
}

/// A forgiving pull reader: enough XML for spreadsheet parts (no DTDs).
pub struct Reader<'a> {
    src: &'a str,
    pos: usize,
    pending_end: Option<String>,
}

fn memchr(needle: u8, hay: &[u8]) -> Option<usize> {
    hay.iter().position(|&b| b == needle)
}

fn local(name: &str) -> &str {
    name.rsplit(':').next().unwrap_or(name)
}

/// Replace entities (`&amp;`, `&#10;`) and Office `_xHHHH_` escapes.
pub fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        let tail = &rest[i..];
        let Some(end) = tail.find(';').filter(|&e| e <= 10) else {
            out.push('&');
            rest = &tail[1..];
            continue;
        };
        let entity = &tail[1..end];
        let ch = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            e if e.starts_with("#x") || e.starts_with("#X") => u32::from_str_radix(&e[2..], 16).ok().and_then(char::from_u32),
            e if e.starts_with('#') => e[1..].parse().ok().and_then(char::from_u32),
            _ => None,
        };
        match ch {
            Some(c) => {
                out.push(c);
                rest = &tail[end + 1..];
            }
            None => {
                out.push('&');
                rest = &tail[1..];
            }
        }
    }
    out.push_str(rest);
    office_unescape(&out)
}

fn office_unescape(s: &str) -> String {
    if !s.contains("_x") {
        return s.to_string();
    }
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '_' && looks_like_escape(&chars[i..]) {
            let hex: String = chars[i + 2..i + 6].iter().collect();
            if let Some(c) = u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32) {
                out.push(c);
                i += 7;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

impl<'a> Reader<'a> {
    pub fn new(src: &'a str) -> Self {
        Reader { src, pos: 0, pending_end: None }
    }

    /// Skip to the end of the element that just started (its children too).
    /// Scans the text without building events: sheets skip millions of cells.
    pub fn skip_element(&mut self) {
        if self.pending_end.take().is_some() {
            return;
        }
        let bytes = self.src.as_bytes();
        let mut depth = 1usize;
        let mut i = self.pos;
        while depth > 0 {
            let Some(lt) = memchr(b'<', &bytes[i..]) else {
                i = bytes.len();
                break;
            };
            i += lt;
            let rest = &self.src[i..];
            if rest.starts_with("</") {
                depth -= 1;
                i += rest.find('>').map_or(rest.len(), |e| e + 1);
            } else if rest.starts_with("<!--") {
                i += rest.find("-->").map_or(rest.len(), |e| e + 3);
            } else if let Some(body) = rest.strip_prefix("<![CDATA[") {
                i += 9 + body.find("]]>").map_or(body.len(), |e| e + 3);
            } else if rest.starts_with("<?") || rest.starts_with("<!") {
                i += rest.find('>').map_or(rest.len(), |e| e + 1);
            } else {
                // A start tag: find its end outside quoted values.
                let mut quote = None;
                let mut j = 1;
                let b = rest.as_bytes();
                while j < b.len() {
                    match (quote, b[j]) {
                        (Some(q), c) if c == q => quote = None,
                        (None, c @ (b'"' | b'\'')) => quote = Some(c),
                        (None, b'>') => break,
                        _ => {}
                    }
                    j += 1;
                }
                if j < b.len() && b[j - 1] != b'/' {
                    depth += 1;
                }
                i += (j + 1).min(b.len());
            }
        }
        self.pos = i;
    }

    /// The text inside the element that just started, up to its end.
    pub fn element_text(&mut self) -> String {
        let mut text = String::new();
        let mut depth = 1;
        for ev in self.by_ref() {
            match ev {
                Event::Start { .. } => depth += 1,
                Event::End { .. } => {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
                Event::Text(t) => text.push_str(&t),
            }
        }
        text
    }
}

impl Iterator for Reader<'_> {
    type Item = Event;

    fn next(&mut self) -> Option<Event> {
        if let Some(name) = self.pending_end.take() {
            return Some(Event::End { name });
        }
        loop {
            let rest = &self.src[self.pos..];
            if rest.is_empty() {
                return None;
            }
            if !rest.starts_with('<') {
                let end = rest.find('<').unwrap_or(rest.len());
                self.pos += end;
                return Some(Event::Text(unescape(&rest[..end])));
            }
            if let Some(body) = rest.strip_prefix("<![CDATA[") {
                let end = body.find("]]>").unwrap_or(body.len());
                self.pos += 9 + end + 3.min(body.len() - end);
                return Some(Event::Text(body[..end].to_string()));
            }
            if rest.starts_with("<!--") {
                self.pos += rest.find("-->").map_or(rest.len(), |e| e + 3);
                continue;
            }
            if rest.starts_with("<?") || rest.starts_with("<!") {
                self.pos += rest.find('>').map_or(rest.len(), |e| e + 1);
                continue;
            }
            // A tag: find its end outside quoted attribute values.
            let bytes = rest.as_bytes();
            let mut quote = None;
            let mut end = None;
            for (i, &b) in bytes.iter().enumerate().skip(1) {
                match (quote, b) {
                    (None, b'"' | b'\'') => quote = Some(b),
                    (Some(q), b) if b == q => quote = None,
                    (None, b'>') => {
                        end = Some(i);
                        break;
                    }
                    _ => {}
                }
            }
            let end = end.unwrap_or(rest.len() - 1);
            let tag = &rest[1..end];
            self.pos += end + 1;
            if let Some(name) = tag.strip_prefix('/') {
                return Some(Event::End { name: local(name.trim()).to_string() });
            }
            let (tag, closed) = match tag.strip_suffix('/') {
                Some(t) => (t, true),
                None => (tag, false),
            };
            let name_end = tag.find(|c: char| c.is_whitespace()).unwrap_or(tag.len());
            let name = local(&tag[..name_end]).to_string();
            let mut attrs = Vec::new();
            let mut a = tag[name_end..].trim_start();
            while let Some(eq) = a.find('=') {
                let key = local(a[..eq].trim()).to_string();
                let after = a[eq + 1..].trim_start();
                let Some(q) = after.chars().next().filter(|c| *c == '"' || *c == '\'') else { break };
                let close = after[1..].find(q).map_or(after.len(), |i| i + 1);
                attrs.push((key, unescape(&after[1..close.min(after.len())])));
                a = after.get(close + 1..).unwrap_or("").trim_start();
            }
            if closed {
                self.pending_end = Some(name.clone());
            }
            return Some(Event::Start { name, attrs });
        }
    }
}

/// The value of attribute `key`.
pub fn get<'a>(attrs: &'a [(String, String)], key: &str) -> Option<&'a str> {
    attrs.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skipping_lands_after_the_element() {
        let src = r#"<row><c r="A1" s="1"><f>IF(A2&gt;1,"&lt;x&gt;",1)</f><v>1</v></c><c r="B1"/><!-- <c> --><c r="C1" t="x>y"><is><t><![CDATA[</c>]]></t></is></c><c r="D1"/></row>"#;
        let mut r = Reader::new(src);
        let mut seen = Vec::new();
        while let Some(ev) = r.next() {
            if let Event::Start { name, attrs } = ev
                && name == "c"
            {
                seen.push(attrs[0].1.clone());
                r.skip_element();
            }
        }
        assert_eq!(seen, ["A1", "B1", "C1", "D1"]);
    }

    #[test]
    fn reads_documents() {
        let doc = "<?xml version=\"1.0\"?><!-- c --><x:root a='1' b=\"x &amp; y\"><item v=\"&lt;&#65;\"/>text&gt;_x000A_<![CDATA[<raw>]]></x:root>";
        let events: Vec<Event> = Reader::new(doc).collect();
        assert_eq!(
            events,
            vec![
                Event::Start { name: "root".into(), attrs: vec![("a".into(), "1".into()), ("b".into(), "x & y".into())] },
                Event::Start { name: "item".into(), attrs: vec![("v".into(), "<A".into())] },
                Event::End { name: "item".into() },
                Event::Text("text>\n".into()),
                Event::Text("<raw>".into()),
                Event::End { name: "root".into() },
            ]
        );
        let mut r = Reader::new("<a><b>one<c/>two</b><d/></a>");
        r.next();
        r.next();
        assert_eq!(r.element_text(), "onetwo");
        assert_eq!(r.next(), Some(Event::Start { name: "d".into(), attrs: vec![] }));
        assert_eq!(unescape("a &unknown; b"), "a &unknown; b");
    }

    #[test]
    fn escaping() {
        assert_eq!(text("a<b & c>d", true), "a&lt;b &amp; c&gt;d");
        assert_eq!(text("bell\u{7}", true), "bell_x0007_");
        assert_eq!(text("bell\u{7}", false), "bell");
        assert_eq!(text("_x0041_", true), "_x005F_x0041_");
        assert_eq!(text("_x_", true), "_x_");
        assert_eq!(attr("say \"hi\"\nnow"), "say &quot;hi&quot;&#10;now");
    }
}
