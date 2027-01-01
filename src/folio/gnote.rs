//! Takes the notes over that were written in Gnote, which Folio replaces. Gnote's own files
//! stay where they are.

use super::notes;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// The two notes that Gnote puts there itself.
const ITS_OWN: [(&str, &str); 2] = [
    ("Start Here", "to begin organizing your ideas and thoughts."),
    ("Using Links in Gnote", "Notes in Gnote can be linked together by highlighting text"),
];

pub fn folder() -> Option<PathBuf> {
    let set = |name: &str| std::env::var_os(name).filter(|path| !path.is_empty()).map(PathBuf::from);
    Some(set("XDG_DATA_HOME").or_else(|| Some(set("HOME")?.join(".local/share")))?.join("gnote"))
}

/// Copies the notes in `from` as Markdown, and returns how many there were and how many of them
/// could not be read.
pub fn take_over(from: &Path, to: &Path) -> (usize, usize) {
    let (mut taken, mut failed) = (0, 0);
    let Ok(entries) = fs::read_dir(from) else { return (0, 0) };
    let mut paths: Vec<PathBuf> = entries.flatten().map(|entry| entry.path()).collect();
    paths.sort();
    for path in paths.iter().filter(|path| path.extension().is_some_and(|kind| kind == "note")) {
        let note = fs::read_to_string(path).ok().and_then(|text| read(&text));
        match note {
            Some(None) => {}
            Some(Some((text, changed))) => match notes::create(to, &text, true) {
                Ok(note) => {
                    taken += 1;
                    // So that they stand in the list where they belong.
                    if let Some(changed) = changed {
                        let _ = fs::File::options().write(true).open(&note.path).and_then(|file| file.set_modified(changed));
                    }
                }
                Err(_) => failed += 1,
            },
            None => failed += 1,
        }
    }
    (taken, failed)
}

enum Token<'a> {
    Open(&'a str),
    Close(&'a str),
    Text(String),
}

fn tokens(text: &str) -> Option<Vec<Token<'_>>> {
    let mut found = Vec::new();
    let mut rest = text;
    while !rest.is_empty() {
        let Some(tag) = rest.strip_prefix('<') else {
            let end = rest.find('<').unwrap_or(rest.len());
            found.push(Token::Text(decoded(&rest[..end])));
            rest = &rest[end..];
            continue;
        };
        let end = tag.find('>')?;
        let name = tag[..end].split([' ', '/', '\n', '\t']).find(|name| !name.is_empty()).unwrap_or_default();
        if tag.starts_with('/') {
            found.push(Token::Close(name));
        } else if !tag.starts_with(['?', '!']) {
            found.push(Token::Open(name));
            if tag[..end].ends_with('/') {
                found.push(Token::Close(name));
            }
        }
        rest = &tag[end + 1..];
    }
    Some(found)
}

fn decoded(text: &str) -> String {
    let mut plain = String::new();
    let mut rest = text;
    while let Some(start) = rest.find('&') {
        plain.push_str(&rest[..start]);
        rest = &rest[start..];
        let end = rest.find(';').unwrap_or(0);
        let name = rest.get(1..end).unwrap_or_default();
        let number = name.strip_prefix("#x").map(|code| u32::from_str_radix(code, 16).ok());
        let number = number.or_else(|| name.strip_prefix('#').map(|code| code.parse().ok())).flatten();
        let sign = match name {
            "lt" => Some('<'),
            "gt" => Some('>'),
            "amp" => Some('&'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ => number.and_then(char::from_u32),
        };
        plain.push(sign.unwrap_or('&'));
        rest = &rest[if sign.is_some() { end + 1 } else { 1 }..];
    }
    plain + rest
}

/// How the signs of a text are written in Markdown.
fn escaped(text: &str) -> String {
    let signs: Vec<char> = text.chars().collect();
    let mut plain = String::new();
    for (place, sign) in signs.iter().enumerate() {
        let word = |place: Option<&char>| place.is_some_and(|sign| sign.is_alphanumeric());
        let inside = word(place.checked_sub(1).and_then(|before| signs.get(before))) && word(signs.get(place + 1));
        if matches!(sign, '\\' | '*' | '`' | '<') || *sign == '_' && !inside {
            plain.push('\\');
        }
        plain.push(*sign);
    }
    plain
}

/// What a tag is in Markdown.
fn sign_of(tag: &str) -> Option<&'static str> {
    match tag {
        "bold" => Some("**"),
        "italic" => Some("*"),
        "strikethrough" => Some("~~"),
        "monospace" => Some("`"),
        _ => None,
    }
}

/// The text of a note and when it was changed, or `None` within if it should not be taken.
#[allow(clippy::type_complexity)]
fn read(text: &str) -> Option<Option<(String, Option<SystemTime>)>> {
    let content = text.split_once("<note-content")?.1.split_once('>')?;
    let content = if content.0.ends_with('/') { "" } else { content.1.split_once("</note-content>")?.0 };
    if text.contains("<tag>system:template</tag>") {
        return Some(None);
    }
    let mut lines: Vec<String> = vec![String::new()];
    let mut signs: Vec<&'static str> = Vec::new();
    let mut size = 0;
    let mut depth = 0;
    for token in tokens(content)? {
        match token {
            Token::Open("list") => {
                depth += 1;
                if lines.last().is_some_and(|line| !line.is_empty()) {
                    lines.push(String::new());
                }
            }
            Token::Close("list") => depth -= 1,
            Token::Open("list-item") => {
                if lines.last().is_some_and(|line| !line.is_empty()) {
                    lines.push(String::new());
                }
                lines.last_mut()?.push_str(&format!("{}- ", "  ".repeat((depth - 1i32).clamp(0, 20) as usize)));
            }
            Token::Open("size:huge") => size = 1,
            Token::Open("size:large") => size = 2,
            Token::Close("size:huge" | "size:large") => size = 0,
            Token::Open(tag) => signs.extend(sign_of(tag)),
            Token::Close(tag) => {
                if let Some(place) = signs.iter().rposition(|sign| Some(*sign) == sign_of(tag)) {
                    signs.remove(place);
                }
            }
            Token::Text(words) => {
                for (number, line) in words.split('\n').enumerate() {
                    if number > 0 {
                        lines.push(String::new());
                    }
                    let last = lines.last_mut()?;
                    // Spaces at the ends would keep the signs from counting.
                    let inner = line.trim();
                    if inner.is_empty() {
                        last.push_str(line);
                        continue;
                    }
                    if size > 0 && last.is_empty() {
                        last.push_str(&format!("{} ", "#".repeat(size)));
                    }
                    let start = line.len() - line.trim_start().len();
                    let code = signs.contains(&"`");
                    let signs: String = signs.iter().filter(|sign| !code || **sign == "`").copied().collect();
                    let words = if code || inner.starts_with("http") { inner.to_string() } else { escaped(inner) };
                    let back: String = signs.chars().rev().collect();
                    last.push_str(&format!("{}{signs}{words}{back}{}", &line[..start], &line[start + inner.len()..]));
                }
            }
        }
    }
    let note = lines.iter().map(|line| line.trim_end()).collect::<Vec<_>>().join("\n");
    let title = lines.first().map(|line| line.trim().to_string()).unwrap_or_default();
    if note.trim().is_empty() || ITS_OWN.iter().any(|(name, words)| *name == title && note.contains(words)) {
        return Some(None);
    }
    // The first line is the title.
    let note = if title.starts_with('#') || title.is_empty() { note } else { format!("# {}", note.trim_start()) };
    let changed = text.split_once("<last-change-date>").and_then(|(_, rest)| time(rest.split_once('<')?.0));
    Some(Some((note + "\n", changed)))
}

/// A time such as 2027-01-01T15:11:33.321136Z or 2027-01-01T15:11:33.3211360+01:00.
fn time(text: &str) -> Option<SystemTime> {
    let number = |place: std::ops::Range<usize>| text.get(place)?.parse::<i64>().ok();
    let day = makepad_civil_time::parse_iso(text.get(..10)?)?;
    let start = makepad_civil_time::from_ymd(1970, 1, 1);
    let days = i64::from(day) - i64::from(start);
    let mut seconds = days * 86400 + number(11..13)? * 3600 + number(14..16)? * 60 + number(17..19)?;
    let zone = &text[19..];
    if let Some(place) = zone.find(['+', '-']) {
        let zone = &zone[place..];
        let minutes = zone.get(1..3)?.parse::<i64>().ok()? * 60 + zone.get(4..6)?.parse::<i64>().ok()?;
        seconds -= if zone.starts_with('-') { -minutes } else { minutes } * 60;
    }
    Some(UNIX_EPOCH + Duration::from_secs(u64::try_from(seconds).ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::folio::notes::tests::Folder;

    /// A note as Gnote 46 writes it.
    fn note(content: &str) -> String {
        format!(
            "<?xml version=\"1.0\"?>\n<note version=\"0.3\" xmlns:link=\"http://beatniksoftware.com/tomboy/link\" \
             xmlns:size=\"http://beatniksoftware.com/tomboy/size\" xmlns=\"http://beatniksoftware.com/tomboy\"><title>T</title>\
             <text xml:space=\"preserve\"><note-content xmlns:link=\"http://beatniksoftware.com/tomboy/link\">{content}</note-content></text>\
             <last-change-date>2026-06-01T12:00:00.321136Z</last-change-date><cursor-position>-1</cursor-position></note>\n"
        )
    }

    fn taken(content: &str) -> String {
        read(&note(content)).unwrap().unwrap().0
    }

    #[test]
    fn what_gnote_can_do_becomes_markdown() {
        assert_eq!(taken("Trip\n\nBring <bold>two </bold>tents &amp; 3*4 <italic>ropes</italic>"), "# Trip\n\nBring **two** tents & 3\\*4 *ropes*\n");
        assert_eq!(taken("<size:huge>Big</size:huge>\n<size:large>Less</size:large> so"), "# Big\n## Less so\n");
        assert_eq!(
            taken("L\n<list><list-item dir=\"ltr\">one\n<list><list-item dir=\"ltr\">two</list-item></list></list-item><list-item dir=\"ltr\">three</list-item></list>"),
            "# L\n- one\n  - two\n- three\n"
        );
        assert_eq!(taken("A\n<bold>one\ntwo</bold>\n<monospace>a_b *</monospace> c_d _e"), "# A\n**one**\n**two**\n`a_b *` c_d \\_e\n");
        assert_eq!(taken("A\n<link:url>https://a.test/b_c_</link:url> <link:internal>Trip</link:internal>"), "# A\nhttps://a.test/b_c_ Trip\n");
    }

    #[test]
    fn notes_are_copied_once_each_with_their_dates() {
        let folder = Folder::new("gnote");
        let (from, to) = (folder.0.join("gnote"), folder.0.join("Folio"));
        folder.write("gnote/a.note", &note("Alpha\n\nword"));
        folder.write("gnote/b.note", &note("Alpha\n\nother"));
        folder.write("gnote/c.note", "<note>broken");
        folder.write("gnote/d.note", &note("New").replace("</last-change-date>", "</last-change-date><tags><tag>system:template</tag></tags>"));
        folder.write("gnote/e.note", &note("Start Here\n\nUse this note to begin organizing your ideas and thoughts."));
        folder.write("gnote/Backup.txt", "no");
        assert_eq!(take_over(&from, &to), (2, 1));
        let found = notes::scan(&to, &[]).unwrap().notes;
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].stamp.changed, UNIX_EPOCH + Duration::from_secs(1_780_315_200));
        assert_eq!(fs::read_dir(&from).unwrap().count(), 6);
        assert_eq!(take_over(&folder.0.join("none"), &to), (0, 0));
    }

    #[test]
    fn times_are_read_in_any_zone() {
        let wanted = UNIX_EPOCH + Duration::from_secs(1_780_315_200);
        for text in ["2026-06-01T12:00:00.3Z", "2026-06-01T14:00:00.3211360+02:00", "2026-06-01T07:30:00-04:30"] {
            assert_eq!(time(text), Some(wanted), "{text}");
        }
        for text in ["", "2026-06-01", "yesterday", "1969-01-01T00:00:00Z"] {
            assert_eq!(time(text), None);
        }
    }
}
