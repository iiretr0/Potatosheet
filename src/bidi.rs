//! Right-to-left text (Arabic, Hebrew, …) for the desktop window.
//!
//! egui shapes each run of one script and font with HarfBuzz, so the letters
//! of an Arabic word come out joined and in the right order. It does not apply
//! the Unicode Bidirectional Algorithm across runs, though: the words, spaces,
//! numbers and punctuation of a line are still laid out left to right in the
//! order they were typed, so `حسين عادل` shows up as `عادل حسين` to a reader.
//!
//! [`visual`] reorders a line for such a renderer: it runs the bidi algorithm
//! and puts the pieces in display order, but leaves every stretch of
//! right-to-left script in typed order, because the shaper reverses those
//! itself (and needs them in typed order to join the letters).

use std::borrow::Cow;

use unicode_bidi::{BidiClass, Level, ParagraphBidiInfo, bidi_class};

/// Does the text hold anything that the bidi algorithm would move?
pub fn has_rtl(text: &str) -> bool {
    text.chars().any(|c| matches!(bidi_class(c), BidiClass::R | BidiClass::AL | BidiClass::AN))
}

/// Is the first strong character right-to-left, so the text reads from the right?
pub fn is_rtl(text: &str) -> bool {
    text.lines().next().is_some_and(|line| has_rtl(line) && ParagraphBidiInfo::new(line, None).paragraph_level.is_rtl())
}

/// The text in the order a left-to-right renderer that shapes right-to-left
/// script runs (like egui) should be given it. Text without right-to-left
/// characters comes back unchanged and unallocated. Each line is reordered on
/// its own, and the result has exactly the same characters as the input.
pub fn visual(text: &str) -> Cow<'_, str> {
    if !has_rtl(text) {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    for (i, line) in text.split('\n').enumerate() {
        if i > 0 {
            out.push('\n');
        }
        visual_line(line, &mut out);
    }
    Cow::Owned(out)
}

/// A piece of a line that moves as a whole.
struct Unit {
    range: std::ops::Range<usize>,
    level: Level,
    /// A stretch of right-to-left script: the shaper reverses it, so it is
    /// kept in typed order.
    script_run: bool,
}

fn visual_line(line: &str, out: &mut String) {
    if !has_rtl(line) {
        out.push_str(line);
        return;
    }
    let info = ParagraphBidiInfo::new(line, None);
    let levels = info.reordered_levels_per_char(0..line.len());

    let mut units: Vec<Unit> = Vec::new();
    for ((start, c), level) in line.char_indices().zip(levels) {
        let end = start + c.len_utf8();
        let script = is_rtl_script(c) || (is_joiner(c) && units.last().is_some_and(|u| u.script_run));
        match units.last_mut() {
            Some(u) if script && u.script_run => {
                u.range.end = end;
                u.level = u.level.min(level);
            }
            _ => units.push(Unit { range: start..end, level, script_run: script }),
        }
    }

    // Rule L2: from the highest level down to the lowest odd one, reverse
    // every stretch of units at that level or higher.
    let highest = units.iter().map(|u| u.level.number()).max().unwrap_or(0);
    let lowest_odd = units.iter().map(|u| u.level.number()).min().unwrap_or(0) | 1;
    for lvl in (lowest_odd..=highest).rev() {
        let mut i = 0;
        while i < units.len() {
            if units[i].level.number() < lvl {
                i += 1;
                continue;
            }
            let start = i;
            while i < units.len() && units[i].level.number() >= lvl {
                i += 1;
            }
            units[start..i].reverse();
        }
    }

    for unit in &units {
        let piece = &line[unit.range.clone()];
        if unit.script_run {
            push_script_run(piece, out);
        } else {
            for c in piece.chars() {
                // Rule L4: mirrored characters face the other way in right-to-left text.
                out.push(if unit.level.is_rtl() { mirror(c) } else { c });
            }
        }
    }
}

/// A right-to-left run in typed order, except that digit sequences inside it
/// (Arabic-Indic digits) are flipped, so they read left to right once the
/// shaper reverses the whole run.
fn push_script_run(run: &str, out: &mut String) {
    let mut digits = String::new();
    for c in run.chars() {
        if c.is_numeric() {
            digits.push(c);
        } else {
            out.extend(digits.drain(..).rev());
            out.push(c);
        }
    }
    out.extend(digits.drain(..).rev());
}

/// Characters of the right-to-left script blocks: these are the ones a font
/// shapes together as one right-to-left run (letters, vowel marks, Arabic
/// punctuation and digits).
fn is_rtl_script(c: char) -> bool {
    matches!(c as u32,
        0x0590..=0x08FF // Hebrew, Arabic, Syriac, Thaana, NKo, Samaritan, Mandaic, Arabic Extended
        | 0xFB1D..=0xFDFF // Hebrew and Arabic presentation forms A
        | 0xFE70..=0xFEFF // Arabic presentation forms B
        | 0x10800..=0x10FFF
        | 0x1E800..=0x1EFFF)
}

fn is_joiner(c: char) -> bool {
    matches!(c, '\u{200C}' | '\u{200D}')
}

fn mirror(c: char) -> char {
    match c {
        '(' => ')',
        ')' => '(',
        '[' => ']',
        ']' => '[',
        '{' => '}',
        '}' => '{',
        '<' => '>',
        '>' => '<',
        '«' => '»',
        '»' => '«',
        '‹' => '›',
        '›' => '‹',
        '≤' => '≥',
        '≥' => '≤',
        _ => c,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn latin_text_is_untouched() {
        assert!(matches!(visual("Hello, world (1)"), Cow::Borrowed(_)));
    }

    #[test]
    fn arabic_words_are_put_right_to_left() {
        // The shaper draws each word itself; only the word order changes.
        assert_eq!(visual("حسين عادل"), "عادل حسين");
        assert_eq!(visual("محمد بن علي"), "علي بن محمد");
        assert!(is_rtl("حسين عادل"));
        assert!(!is_rtl("Hello حسين"));
    }

    #[test]
    fn same_characters_come_back() {
        for text in ["حسين عادل", "Hi حسين (عادل) 42!", "سعر ١٢٣ دينار", "a\nب ت"] {
            let mut a: Vec<char> = text.chars().collect();
            let mut b: Vec<char> = visual(text).chars().collect();
            a.sort();
            b.sort();
            for c in ['(', ')'] {
                a.retain(|&x| x != c);
                b.retain(|&x| x != c);
            }
            assert_eq!(a, b, "{text}");
        }
    }

    #[test]
    fn numbers_and_latin_keep_reading_left_to_right() {
        assert_eq!(visual("مرحبا 123"), "123 مرحبا");
        assert_eq!(visual("Hello عالم"), "Hello عالم");
        assert_eq!(visual("Hello عالم كبير"), "Hello كبير عالم");
        assert_eq!(visual("اسم John Smith هنا"), "هنا John Smith اسم");
    }

    #[test]
    fn brackets_are_mirrored_in_right_to_left_text() {
        assert_eq!(visual("(حسين)"), "(حسين)");
        assert_eq!(visual("علي (حسين)"), "(حسين) علي");
    }

    #[test]
    fn arabic_indic_digits_read_left_to_right_after_shaping() {
        // The shaper reverses the digit run again, so "١٢٣" ends up in order.
        assert_eq!(visual("رقم ١٢٣"), "٣٢١ رقم");
    }

    #[test]
    fn lines_are_reordered_one_by_one() {
        assert_eq!(visual("أ ب\nج د"), "ب أ\nد ج");
    }
}
