//! Flash Fill: learn a text transformation from examples and fill the rest
//! of a column with it.
//!
//! A program is a sequence of pieces, each either fixed text or a part of a
//! source cell: the n-th word, digit run or delimited field (counted from
//! the start or the end), optionally only its first or last few characters,
//! optionally in upper, lower or proper case. Every example must be produced
//! exactly. The search walks all examples at once (a path through positions
//! in every example's output) and picks the cheapest program, where pieces
//! taken from the data cost less than typed-in text.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BinaryHeap, HashMap};

use crate::formula::ast::Bounds;
use crate::model::{CellInput, Workbook};
use crate::tools::Writes;

/// How a source cell is cut into tokens.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum Cut {
    /// Runs of letters and digits.
    Word,
    /// Runs of letters.
    Letters,
    /// Runs of digits.
    Digits,
    /// Pieces between this delimiter.
    Field(char),
    /// The whole cell.
    Whole,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum Part {
    All,
    First(usize),
    Last(usize),
    /// Without leading zeros (`0042` → `42`).
    NoZeros,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum Case {
    Same,
    Upper,
    Lower,
    Proper,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum Piece {
    /// Source column (index into the row's inputs), cut, token index (from
    /// the start when ≥ 0, from the end when < 0), part and case.
    Take { src: usize, cut: Cut, index: i32, part: Part, case: Case },
    Text(String),
}

impl Piece {
    /// Scaled by 100 to keep costs integral.
    fn cost(&self) -> u32 {
        match self {
            Piece::Take { cut, index, part, case, .. } => {
                let mut c = 100;
                c += match cut {
                    Cut::Word => 0,
                    Cut::Field(' ') => 1,
                    Cut::Letters => 2,
                    Cut::Digits => 2,
                    Cut::Field(_) => 3,
                    Cut::Whole => 4,
                };
                if *index < 0 {
                    c += 5;
                }
                if *part != Part::All {
                    c += 10;
                }
                if *case != Case::Same {
                    c += 8;
                }
                c
            }
            // Typed-in letters and digits are a sign the program missed a pattern.
            Piece::Text(s) => 100 + s.chars().map(|ch| if ch.is_alphanumeric() { 150 } else { 5 }).sum::<u32>(),
        }
    }

    fn run(&self, inputs: &[String]) -> Option<String> {
        match self {
            Piece::Text(s) => Some(s.clone()),
            Piece::Take { src, cut, index, part, case } => {
                let toks = tokens(inputs.get(*src)?, *cut);
                let i = if *index >= 0 { *index as usize } else { toks.len().checked_sub(index.unsigned_abs() as usize)? };
                let tok: Vec<char> = toks.get(i)?.chars().collect();
                let cut: String = match *part {
                    Part::All => tok.iter().collect(),
                    Part::First(n) if tok.len() >= n => tok[..n].iter().collect(),
                    Part::Last(n) if tok.len() >= n => tok[tok.len() - n..].iter().collect(),
                    Part::NoZeros if tok.len() > 1 && tok[0] == '0' => {
                        let t: String = tok.iter().skip_while(|&&c| c == '0').collect();
                        if t.is_empty() { "0".to_string() } else { t }
                    }
                    _ => return None,
                };
                Some(match case {
                    Case::Same => cut,
                    Case::Upper => cut.to_uppercase(),
                    Case::Lower => cut.to_lowercase(),
                    Case::Proper => proper(&cut),
                })
            }
        }
    }
}

fn proper(s: &str) -> String {
    let mut out = String::new();
    let mut start = true;
    for ch in s.chars() {
        if start {
            out.extend(ch.to_uppercase());
        } else {
            out.extend(ch.to_lowercase());
        }
        start = !ch.is_alphanumeric();
    }
    out
}

fn tokens(s: &str, cut: Cut) -> Vec<String> {
    let runs = |keep: &dyn Fn(char) -> bool| -> Vec<String> {
        let mut out = Vec::new();
        let mut cur = String::new();
        for ch in s.chars() {
            if keep(ch) {
                cur.push(ch);
            } else if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
        }
        if !cur.is_empty() {
            out.push(cur);
        }
        out
    };
    match cut {
        Cut::Word => runs(&|c| c.is_alphanumeric()),
        Cut::Letters => runs(&|c| c.is_alphabetic()),
        Cut::Digits => runs(&|c| c.is_ascii_digit()),
        Cut::Field(d) => s.split(d).map(|t| t.trim().to_string()).filter(|t| !t.is_empty()).collect(),
        Cut::Whole => vec![s.trim().to_string()],
    }
}

/// A learned transformation.
#[derive(Debug, Clone, PartialEq)]
pub struct Program {
    pieces: Vec<Piece>,
}

impl Program {
    /// Apply to one row's source texts; `None` if the row does not fit.
    pub fn run(&self, inputs: &[String]) -> Option<String> {
        let mut out = String::new();
        for p in &self.pieces {
            out.push_str(&p.run(inputs)?);
        }
        Some(out)
    }

    /// A readable description, e.g. `word 1 of B (first 1, upper) + ". " + word 2 of B`.
    pub fn describe(&self, names: &[String]) -> String {
        self.pieces
            .iter()
            .map(|p| match p {
                Piece::Text(s) => format!("\"{}\"", s),
                Piece::Take { src, cut, index, part, case } => {
                    let what = match cut {
                        Cut::Word => "word".to_string(),
                        Cut::Letters => "letters".to_string(),
                        Cut::Digits => "number".to_string(),
                        Cut::Field(' ') => "field (space)".to_string(),
                        Cut::Field(d) => format!("field ({})", d),
                        Cut::Whole => "all".to_string(),
                    };
                    let pos = if *cut == Cut::Whole {
                        String::new()
                    } else if *index >= 0 {
                        format!(" {}", index + 1)
                    } else if *index == -1 {
                        " last".to_string()
                    } else {
                        format!(" {} from end", -index)
                    };
                    let mut extras = Vec::new();
                    match part {
                        Part::All => {}
                        Part::First(n) => extras.push(format!("first {}", n)),
                        Part::Last(n) => extras.push(format!("last {}", n)),
                        Part::NoZeros => extras.push("no leading zeros".into()),
                    }
                    match case {
                        Case::Same => {}
                        Case::Upper => extras.push("upper".into()),
                        Case::Lower => extras.push("lower".into()),
                        Case::Proper => extras.push("proper".into()),
                    }
                    let extras = if extras.is_empty() { String::new() } else { format!(" ({})", extras.join(", ")) };
                    format!("{}{} of {}{}", what, pos, names.get(*src).map_or("?", String::as_str), extras)
                }
            })
            .collect::<Vec<_>>()
            .join(" + ")
    }
}

/// Every piece that produces a prefix of `rest` from `inputs`, with its cost.
/// `mid_word` says the output so far ends inside a word.
fn candidates(inputs: &[String], rest: &str, delims: &[char], mid_word: bool) -> Vec<(Piece, String, u32)> {
    let mut out = Vec::new();
    let mut cuts = vec![Cut::Word, Cut::Letters, Cut::Digits, Cut::Whole];
    cuts.extend(delims.iter().map(|&d| Cut::Field(d)));
    let parts = [Part::All, Part::First(1), Part::First(2), Part::First(3), Part::Last(1), Part::Last(2), Part::Last(3), Part::Last(4), Part::NoZeros];
    let cases = [Case::Same, Case::Upper, Case::Lower, Case::Proper];
    for (src, s) in inputs.iter().enumerate() {
        for &cut in &cuts {
            let toks = tokens(s, cut);
            let n = toks.len() as i32;
            for i in 0..n {
                for index in [i, i - n] {
                    for &part in &parts {
                        for &case in &cases {
                            let p = Piece::Take { src, cut, index, part, case };
                            if let Some(t) = p.run(inputs)
                                && !t.is_empty()
                                && rest.starts_with(&t)
                            {
                                // A slice of two or more characters starting inside a
                                // word of the output ("examp|le") is rarely meant;
                                // initials (one character) often are.
                                let sliced = matches!(part, Part::First(n) | Part::Last(n) if n > 1);
                                let cost = p.cost() + if mid_word && sliced { 300 } else { 0 };
                                out.push((p, t, cost));
                            }
                        }
                    }
                }
            }
        }
    }
    // Fixed text: any non-empty prefix.
    let chars: Vec<(usize, char)> = rest.char_indices().collect();
    for k in 1..=chars.len() {
        let end = chars.get(k).map_or(rest.len(), |c| c.0);
        let t = rest[..end].to_string();
        let p = Piece::Text(t.clone());
        let cost = p.cost();
        out.push((p, t, cost));
    }
    // Keep the cheapest piece for each (text produced) to bound the search,
    // but keep alternatives that differ in how they generalise.
    out.sort_by(|a, b| a.2.cmp(&b.2).then_with(|| a.0.cmp(&b.0)));
    let mut seen: HashMap<String, usize> = HashMap::new();
    out.retain(|(_, t, _)| {
        let n = seen.entry(t.clone()).or_insert(0);
        *n += 1;
        *n <= 24
    });
    out
}

/// Learn a program from `(inputs, output)` examples.
pub fn learn(examples: &[(Vec<String>, String)]) -> Option<Program> {
    let first = examples.first()?;
    let mut delims: Vec<char> = examples
        .iter()
        .flat_map(|(ins, _)| ins.iter().flat_map(|s| s.chars()))
        .filter(|c| !c.is_alphanumeric())
        .collect();
    delims.sort_unstable();
    delims.dedup();
    let k = examples.len();
    let goal: Vec<usize> = examples.iter().map(|(_, o)| o.len()).collect();
    // Dijkstra over position tuples (one position per example's output).
    let start = vec![0usize; k];
    let mut best: HashMap<Vec<usize>, u32> = HashMap::from([(start.clone(), 0)]);
    let mut back: HashMap<Vec<usize>, (Vec<usize>, Piece)> = HashMap::new();
    let mut heap = BinaryHeap::from([Reverse((0u32, start))]);
    let mut expanded = 0usize;
    while let Some(Reverse((cost, pos))) = heap.pop() {
        if best.get(&pos).is_some_and(|&c| c < cost) {
            continue;
        }
        if pos == goal {
            let mut pieces = Vec::new();
            let mut at = pos;
            while let Some((prev, piece)) = back.get(&at) {
                pieces.push(piece.clone());
                at = prev.clone();
            }
            pieces.reverse();
            return Some(Program { pieces: merge_text(pieces) });
        }
        expanded += 1;
        if expanded > 20_000 {
            return None;
        }
        let rest0 = &first.1[pos[0]..];
        if rest0.is_empty() {
            continue;
        }
        let mid_word = first.1[..pos[0]].chars().next_back().is_some_and(char::is_alphanumeric);
        for (piece, t0, piece_cost) in candidates(&first.0, rest0, &delims, mid_word) {
            let mut next = Vec::with_capacity(k);
            next.push(pos[0] + t0.len());
            let mut ok = true;
            for (e, (ins, out)) in examples.iter().enumerate().skip(1) {
                match piece.run(ins) {
                    Some(t) if !t.is_empty() && out[pos[e]..].starts_with(&t) => next.push(pos[e] + t.len()),
                    _ => {
                        ok = false;
                        break;
                    }
                }
            }
            if !ok {
                continue;
            }
            let c = cost + piece_cost;
            if best.get(&next).is_none_or(|&old| c < old) {
                best.insert(next.clone(), c);
                back.insert(next.clone(), (pos.clone(), piece));
                heap.push(Reverse((c, next)));
            }
        }
    }
    None
}

/// Adjacent fixed texts as one.
fn merge_text(pieces: Vec<Piece>) -> Vec<Piece> {
    let mut out: Vec<Piece> = Vec::new();
    for p in pieces {
        if let (Some(Piece::Text(prev)), Piece::Text(t)) = (out.last_mut(), &p) {
            prev.push_str(t);
            continue;
        }
        out.push(p);
    }
    out
}

/// What [`flash_fill`] found.
#[derive(Debug, Clone, PartialEq)]
pub struct Filled {
    pub writes: Writes,
    pub filled: usize,
    /// The program, in words (for the status line).
    pub description: String,
}

/// Fill the empty cells of column `target` within `region` (a block of data
/// including the target column), learning from the rows already filled.
/// The other columns of the region are the sources.
pub fn flash_fill(wb: &Workbook, sheet: &str, region: Bounds, target: u32) -> Result<Filled, String> {
    if target < region.c0 || target > region.c1 {
        return Err("The column to fill must be inside the data".into());
    }
    let sources: Vec<u32> = (region.c0..=region.c1).filter(|&c| c != target).collect();
    if sources.is_empty() {
        return Err("Flash Fill needs data in a column next to the one being filled".into());
    }
    let names: Vec<String> = sources.iter().map(|&c| crate::model::col_label(c)).collect();
    let row_inputs = |r: u32| -> Vec<String> { sources.iter().map(|&c| wb.value(sheet, c, r).display()).collect() };
    let mut examples: BTreeMap<u32, (Vec<String>, String)> = BTreeMap::new();
    let mut todo = Vec::new();
    for r in region.r0..=region.r1 {
        let inputs = row_inputs(r);
        if inputs.iter().all(String::is_empty) {
            continue;
        }
        match wb.input(sheet, target, r) {
            CellInput::Empty => todo.push((r, inputs)),
            _ => {
                examples.insert(r, (inputs, wb.value(sheet, target, r).display()));
            }
        }
    }
    if examples.is_empty() {
        return Err("Type an example of the result next to your data first".into());
    }
    if todo.is_empty() {
        return Err("There are no empty cells left to fill in this column".into());
    }
    let all: Vec<(Vec<String>, String)> = examples.values().cloned().collect();
    // The first row may be headings, not an example.
    let program = learn(&all).or_else(|| {
        if all.len() > 1 && examples.keys().next() == Some(&region.r0) { learn(&all[1..]) } else { None }
    });
    let program = program.ok_or("No single pattern explains all the examples; add or correct one".to_string())?;
    let mut writes = Writes::new();
    for (r, inputs) in todo {
        if let Some(text) = program.run(&inputs) {
            // Results are data: text that looks like a formula stays text.
            let input = match CellInput::parse(&text) {
                CellInput::Formula(_) => CellInput::Text(text),
                v => v,
            };
            writes.push((target, r, input));
        }
    }
    if writes.is_empty() {
        return Err("The pattern found does not fit the remaining rows".into());
    }
    Ok(Filled { filled: writes.len(), writes, description: program.describe(&names) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::testing::*;

    fn ex(pairs: &[(&[&str], &str)]) -> Vec<(Vec<String>, String)> {
        pairs.iter().map(|(i, o)| (i.iter().map(|s| s.to_string()).collect(), o.to_string())).collect()
    }

    fn check(pairs: &[(&[&str], &str)], tests: &[(&[&str], &str)]) {
        let p = learn(&ex(pairs)).unwrap_or_else(|| panic!("no program for {:?}", pairs));
        for (ins, want) in tests {
            let ins: Vec<String> = ins.iter().map(|s| s.to_string()).collect();
            assert_eq!(p.run(&ins).as_deref(), Some(*want), "program {}", p.describe(&["A".into(), "B".into()]));
        }
    }

    #[test]
    fn learns_common_patterns() {
        // Initial and surname.
        check(&[(&["john smith"], "J. Smith")], &[(&["mary jones"], "M. Jones")]);
        // Last, first.
        check(&[(&["Ada Lovelace"], "Lovelace, Ada")], &[(&["Alan Turing"], "Turing, Alan")]);
        // Email from two columns.
        check(&[(&["Ann", "Lee"], "ann.lee@example.com")], &[(&["Bo", "Chan"], "bo.chan@example.com")]);
        // Digits out of codes.
        check(&[(&["INV-2024-0042"], "42"), (&["INV-2023-0107"], "107")], &[(&["INV-2022-0005"], "5")]);
        check(&[(&["INV-2024-0042"], "0042")], &[(&["INV-2023-0107"], "0107")]);
        // Two examples settle "last word" versus "second word".
        check(
            &[(&["Mary Ann Lee"], "Lee"), (&["Bob Ray"], "Ray")],
            &[(&["Jo Kim"], "Kim"), (&["A B C D"], "D")],
        );
        // Upper-case codes.
        check(&[(&["new york", "ny"], "NY-NEW YORK")], &[(&["los angeles", "ca"], "CA-LOS ANGELES")]);
    }

    #[test]
    fn fills_a_column() {
        let mut wb = sheet(&[
            &["Full name", "First"],
            &["Ada Lovelace", "Ada"],
            &["Alan Turing", ""],
            &["Grace Hopper", ""],
            &["", ""],
        ]);
        let region = crate::tools::current_region(&wb, "Sheet1", 1, 1);
        let f = flash_fill(&wb, "Sheet1", region, 1).unwrap();
        assert_eq!(f.filled, 2);
        assert!(f.description.contains("word 1 of A"), "{}", f.description);
        apply(&mut wb, f.writes);
        assert_eq!(column(&wb, "B", 0..=3), ["First", "Ada", "Alan", "Grace"]);
        assert!(flash_fill(&wb, "Sheet1", region, 1).is_err(), "nothing left to fill");
        let wb = sheet(&[&["a", ""], &["b", ""]]);
        assert!(flash_fill(&wb, "Sheet1", b("A1:B2"), 1).is_err(), "no examples");
    }
}
