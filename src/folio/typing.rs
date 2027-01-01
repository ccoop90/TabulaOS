//! What helps with writing Markdown on a phone: lists that go on by themselves, and the buttons
//! over the keyboard. It only works out changes; the text field makes them, so they can be undone.

use std::ops::Range;

/// The beginning of a list's line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    /// How many spaces or tabs come first.
    indent: usize,
    /// `-`, `*`, `+`, or a number with its sign.
    marker: String,
    /// Whether it is done, if it is a task.
    pub done: Option<bool>,
    /// Where its words begin.
    pub body: usize,
}

/// Reads the beginning of a line, unless it is not in a list.
pub fn item_of(line: &str) -> Option<Item> {
    let rest = line.trim_start_matches([' ', '\t']);
    let indent = line.len() - rest.len();
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    let length = match rest.as_bytes().get(digits) {
        Some(b'-' | b'*' | b'+') if digits == 0 => 1,
        Some(b'.' | b')') if (1..=9).contains(&digits) => digits + 1,
        _ => return None,
    };
    let marker = rest[..length].to_string();
    let after = &rest[length..];
    if !after.is_empty() && !after.starts_with([' ', '\t']) {
        return None;
    }
    let words = after.trim_start_matches([' ', '\t']);
    let start = line.len() - words.len();
    let sign = words.strip_prefix('[').and_then(|rest| rest.chars().next().filter(|_| rest[1..].starts_with(']')));
    let done = match sign {
        Some(' ') => Some(false),
        Some('x' | 'X') => Some(true),
        _ => None,
    };
    let after = words.get(3..).unwrap_or_default();
    if done.is_some() && (after.is_empty() || after.starts_with([' ', '\t'])) {
        let body = line.len() - after.len() + usize::from(!after.is_empty());
        return Some(Item { indent, marker, done, body });
    }
    Some(Item { indent, marker, done: None, body: start })
}

/// Tells which lines are in a fenced block of code, when asked about one after the other.
#[derive(Default)]
pub struct Fences(Option<(char, usize)>);

impl Fences {
    pub fn hides(&mut self, line: &str) -> bool {
        let line = line.trim();
        let sign = line.chars().next().unwrap_or(' ');
        let length = line.len() - line.trim_start_matches(sign).len();
        match self.0 {
            Some((open, least)) => {
                if sign == open && length >= least && length == line.len() {
                    self.0 = None;
                }
                true
            }
            None if matches!(sign, '`' | '~') && length >= 3 && !line[length..].contains('`') => {
                self.0 = Some((sign, length));
                true
            }
            None => false,
        }
    }
}

/// A change to a text, and what is selected after it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub place: Range<usize>,
    pub text: String,
    pub selected: Range<usize>,
}

fn line_start(text: &str, at: usize) -> usize {
    text[..at].rfind('\n').map_or(0, |end| end + 1)
}

fn in_code(text: &str, at: usize) -> bool {
    let mut fences = Fences::default();
    text[..line_start(text, at)].lines().for_each(|line| {
        fences.hides(line);
    });
    fences.0.is_some()
}

/// Goes on with a list after Enter, or ends it if its last line stayed empty. `cursor` is where
/// the cursor is in `now`.
pub fn after_enter(before: &str, now: &str, cursor: usize) -> Option<Change> {
    let typed = now.len() == before.len() + 1
        && now[..cursor].ends_with('\n')
        && before.is_char_boundary(cursor - 1)
        && before[..cursor - 1] == now[..cursor - 1]
        && before[cursor - 1..] == now[cursor..];
    if !typed || in_code(now, cursor - 1) {
        return None;
    }
    let start = line_start(now, cursor - 1);
    let line = &now[start..cursor - 1];
    let whole = line.len() + now[cursor..].find('\n').unwrap_or(now.len() - cursor);
    if let Some(item) = item_of(line) {
        if line[item.body..].trim().is_empty() {
            // The words after the cursor, if any, were only pushed down.
            return (whole == line.len())
                .then(|| Change { place: start..cursor, text: String::new(), selected: start..start });
        }
        let number = item.marker[..item.marker.len() - 1].parse::<u64>().ok();
        let marker = match number {
            Some(number) => format!("{}{}", number + 1, &item.marker[item.marker.len() - 1..]),
            None => item.marker,
        };
        let task = if item.done.is_some() { "[ ] " } else { "" };
        let text = format!("{}{marker} {task}", &line[..item.indent]);
        let end = cursor + text.len();
        return Some(Change { place: cursor..cursor, text, selected: end..end });
    }
    let quote = &line[..line.len() - line.trim_start_matches(['>', ' ']).len()];
    if !quote.trim_start().starts_with('>') {
        return None;
    }
    if quote.len() == line.len() {
        return Some(Change { place: start..cursor, text: String::new(), selected: start..start });
    }
    let end = cursor + quote.len();
    Some(Change { place: cursor..cursor, text: quote.to_string(), selected: end..end })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Task,
    List,
    Heading,
    Bold,
    Italic,
}

/// What a button over the keyboard does with what is selected, or with the line of the cursor.
pub fn apply(tool: Tool, text: &str, selected: Range<usize>) -> Change {
    match tool {
        Tool::Bold => around(text, selected, "**"),
        Tool::Italic => around(text, selected, "_"),
        _ => lines(tool, text, selected),
    }
}

fn around(text: &str, selected: Range<usize>, sign: &str) -> Change {
    let size = sign.len();
    let (start, end) = (selected.start, selected.end);
    if text[..start].ends_with(sign) && text[end..].starts_with(sign) {
        let words = text[selected].to_string();
        let after = start - size..end - size;
        return Change { place: start - size..end + size, text: words, selected: after };
    }
    // Spaces at the ends would keep the signs from counting.
    let words = &text[start..end];
    let start = start + words.len() - words.trim_start().len();
    let words = words.trim();
    let end = start + words.len();
    Change { place: start..end, text: format!("{sign}{words}{sign}"), selected: start + size..end + size }
}

/// The new beginning of a line, and how much of the old one it takes the place of.
fn beginning(tool: Tool, line: &str, all: bool) -> (usize, String) {
    let item = item_of(line);
    let indent = line.len() - line.trim_start().len();
    let space = &line[..indent];
    match (tool, item) {
        (Tool::Heading, _) => {
            let hashes = line.len() - line.trim_start_matches('#').len();
            let old = if hashes > 0 && line[hashes..].starts_with(' ') { hashes } else { 0 };
            let gap = old + usize::from(old > 0);
            (gap, if old >= 3 { String::new() } else { format!("{} ", "#".repeat(old + 1)) })
        }
        (Tool::Task, Some(item)) if item.done.is_some() && all => (item.body, space.to_string()),
        (Tool::Task, Some(item)) if item.done.is_some() => (0, String::new()),
        (Tool::Task, Some(item)) => (item.body, format!("{space}{} [ ] ", item.marker)),
        (Tool::Task, None) => (indent, format!("{space}- [ ] ")),
        (_, Some(item)) if item.done.is_none() && all => (item.body, space.to_string()),
        (_, Some(item)) if item.done.is_none() => (0, String::new()),
        (_, Some(item)) => (item.body, format!("{space}{} ", item.marker)),
        (_, None) => (indent, format!("{space}- ")),
    }
}

fn lines(tool: Tool, text: &str, selected: Range<usize>) -> Change {
    let start = line_start(text, selected.start);
    let end = text[selected.end..].find('\n').map_or(text.len(), |end| end + selected.end);
    let old: Vec<&str> = text[start..end].split('\n').collect();
    let is_one = |line: &str| {
        item_of(line).is_some_and(|item| if tool == Tool::Task { item.done.is_some() } else { item.done.is_none() })
    };
    let several = old.len() > 1;
    // The button takes the signs away only where every line has them.
    let all = old.iter().all(|line| is_one(line) || several && line.trim().is_empty());
    let mut new = Vec::new();
    let (mut from, mut to) = (selected.start, selected.end);
    let mut at = start;
    for line in &old {
        if several && line.trim().is_empty() {
            new.push(line.to_string());
        } else {
            let (taken, sign) = beginning(tool, line, all);
            let moved = |place: usize, old: usize| {
                if old < at {
                    place
                } else if old - at < taken {
                    place + sign.len() - (old - at)
                } else {
                    place + sign.len() - taken
                }
            };
            (from, to) = (moved(from, selected.start), moved(to, selected.end));
            new.push(format!("{sign}{}", &line[taken..]));
        }
        at += line.len() + 1;
    }
    Change { place: start..end, text: new.join("\n"), selected: from..to }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Presses Enter at the bar, and returns the text with a bar where the cursor is then.
    fn enter(text: &str) -> String {
        let at = text.find('|').unwrap();
        let before = text.replace('|', "");
        let mut now = before.clone();
        now.insert(at, '\n');
        match after_enter(&before, &now, at + 1) {
            Some(change) => with_bar(&now, change),
            None => {
                now.insert(at + 1, '|');
                now
            }
        }
    }

    fn with_bar(text: &str, change: Change) -> String {
        let mut text = text.to_string();
        text.replace_range(change.place, &change.text);
        if change.selected.end != change.selected.start {
            text.insert(change.selected.end, '|');
        }
        text.insert(change.selected.start, '|');
        text
    }

    /// Uses a button on what is between the bars.
    fn press(tool: Tool, text: &str) -> String {
        let start = text.find('|').unwrap();
        let end = text.rfind('|').unwrap();
        let end = if end == start { start } else { end - 1 };
        let text = text.replace('|', "");
        let change = apply(tool, &text, start..end);
        with_bar(&text, change)
    }

    #[test]
    fn lists_go_on_after_enter_and_end_when_a_line_stays_empty() {
        assert_eq!(enter("- milk|"), "- milk\n- |");
        assert_eq!(enter("- [x] milk|\n- [ ] tea"), "- [x] milk\n- [ ] |\n- [ ] tea");
        assert_eq!(enter("  9. nine|"), "  9. nine\n  10. |");
        assert_eq!(enter("3) three|"), "3) three\n4) |");
        assert_eq!(enter("- mi|lk"), "- mi\n- |lk");
        assert_eq!(enter("> said|"), "> said\n> |");
        assert_eq!(enter("- milk\n- [ ] |"), "- milk\n|");
        assert_eq!(enter("> a\n> |"), "> a\n|");
        assert_eq!(enter("- é|"), "- é\n- |");
    }

    #[test]
    fn enter_elsewhere_is_only_enter() {
        for text in ["word|", "|- milk", "- |milk", "-milk|", "```\n- a|\n```", "2026. was|n't", "**bold** - a|"] {
            let wanted = if text.starts_with("2026") { "2026. was\n2027. |n't".into() } else { text.replace('|', "\n|") };
            assert_eq!(enter(text), wanted);
        }
        // Not typed but pasted, deleted, or typed without Enter.
        assert_eq!(after_enter("- a", "- a\n\n", 5), None);
        assert_eq!(after_enter("- ab", "- a", 3), None);
        assert_eq!(after_enter("- a", "- ab", 4), None);
        assert_eq!(after_enter("- a\n", "x\n", 2), None);
    }

    #[test]
    fn buttons_change_the_line_of_the_cursor_and_change_it_back() {
        for (tool, steps) in [
            (Tool::Task, &["mi|lk", "- [ ] mi|lk", "mi|lk"][..]),
            (Tool::Task, &["  * mi|lk", "  * [ ] mi|lk", "  mi|lk"]),
            (Tool::List, &["- [x] mi|lk", "- mi|lk", "mi|lk"]),
            (Tool::Heading, &["|Tides", "# |Tides", "## |Tides", "### |Tides", "|Tides"]),
            (Tool::Task, &["|", "- [ ] |", "|"]),
            (Tool::Task, &["a\n-| b\nc", "a\n- [ ] |b\nc"]),
        ] {
            for step in steps.windows(2) {
                assert_eq!(press(tool, step[0]), step[1]);
            }
        }
    }

    #[test]
    fn buttons_change_all_selected_lines() {
        assert_eq!(press(Tool::Task, "|milk\n\n- [x] tea\neggs|"), "- [ ] |milk\n\n- [x] tea\n- [ ] eggs|");
        assert_eq!(press(Tool::Task, "- [ ] |milk\n- [x] tea|"), "|milk\ntea|");
        assert_eq!(press(Tool::List, "a\nb|\nc|\nd"), "a\n- b|\n- c|\nd");
    }

    #[test]
    fn bold_goes_around_words_and_away_again() {
        assert_eq!(press(Tool::Bold, "a |word| b"), "a **|word|** b");
        assert_eq!(press(Tool::Bold, "a **|word|** b"), "a |word| b");
        assert_eq!(press(Tool::Italic, "a| word |b"), "a _|word|_ b");
        assert_eq!(press(Tool::Bold, "a |"), "a **|**");
        assert_eq!(press(Tool::Bold, "a **|**"), "a |");
    }

    #[test]
    fn a_fence_ends_with_as_many_signs() {
        let mut fences = Fences::default();
        let hidden = ["a", "````md", "```", "b", "````", "c", "~~~", "```", "~~~", "`` x"].map(|line| fences.hides(line));
        assert_eq!(hidden, [false, true, true, true, true, false, true, true, true, false]);
    }
}
