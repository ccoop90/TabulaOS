//! Text files as they are on the storage: their alphabet, their line ends, and the parts that long ones are shown in.

use super::work::reason;
use crate::folio::notes::{replace, Stamp};
use std::io::Read;
use std::path::{Path, PathBuf};

/// Longer texts are no texts that anybody writes.
const MOST_BYTES: u64 = 32 << 20;
/// The field where a text is changed lays all of it out again with every letter, so it gets no more than this.
const PART: usize = 48 * 1024;
/// So much of a file tells whether it is a text.
const SAMPLE: u64 = 8192;

/// Windows' letters from 0x80 on, where they are not those of Unicode.
const WINDOWS: [char; 32] = [
    '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8d}', 'Ž', '\u{8f}', '\u{90}', '‘', '’', '“', '”', '•', '–',
    '—', '˜', '™', 'š', '›', 'œ', '\u{9d}', 'ž', 'Ÿ',
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Alphabet {
    #[default]
    Unicode,
    /// With a mark at the beginning.
    Marked,
    Wide { big: bool },
    Windows,
}

/// How a file is written. It stays that way.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Form {
    alphabet: Alphabet,
    /// Lines end in the way of Windows.
    crlf: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Text {
    pub text: String,
    pub form: Form,
    pub stamp: Stamp,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Saved {
    Done(PathBuf, Stamp),
    /// The user decides first.
    Ask(String),
}

/// Whether the beginning of a file is that of a text.
fn is_text(bytes: &[u8]) -> bool {
    if bytes.starts_with(&[0xff, 0xfe]) || bytes.starts_with(&[0xfe, 0xff]) {
        return true;
    }
    let odd = bytes.iter().filter(|byte| **byte < 9 || (14..32).contains(*byte) && **byte != 27).count();
    let plain = match std::str::from_utf8(bytes) {
        Ok(_) => true,
        // The sample can end in the middle of a letter.
        Err(error) => error.valid_up_to() + 4 > bytes.len(),
    };
    odd == 0 && (plain || bytes.iter().filter(|byte| byte.is_ascii()).count() * 10 > bytes.len() * 7)
}

/// Whether a file that no ending tells anything about can be read as a text.
pub fn looks_like_text(path: &Path) -> bool {
    let mut bytes = Vec::new();
    std::fs::File::open(path).is_ok_and(|file| file.take(SAMPLE).read_to_end(&mut bytes).is_ok()) && is_text(&bytes)
}

fn decode(bytes: &[u8]) -> Result<(String, Alphabet), &'static str> {
    let wide = |bytes: &[u8], big: bool| {
        let units = bytes.chunks_exact(2).map(|pair| {
            let pair = [pair[0], pair[1]];
            if big { u16::from_be_bytes(pair) } else { u16::from_le_bytes(pair) }
        });
        String::from_utf16_lossy(&units.collect::<Vec<_>>())
    };
    Ok(match bytes {
        [0xef, 0xbb, 0xbf, rest @ ..] => (String::from_utf8_lossy(rest).into_owned(), Alphabet::Marked),
        [0xff, 0xfe, rest @ ..] => (wide(rest, false), Alphabet::Wide { big: false }),
        [0xfe, 0xff, rest @ ..] => (wide(rest, true), Alphabet::Wide { big: true }),
        _ => match std::str::from_utf8(bytes) {
            Ok(text) if !text.contains('\0') => (text.to_string(), Alphabet::Unicode),
            _ if is_text(&bytes[..bytes.len().min(SAMPLE as usize)]) && !bytes.contains(&0) => {
                let letter = |byte: &u8| WINDOWS.get(usize::from(*byte).wrapping_sub(0x80)).copied().unwrap_or(char::from(*byte));
                (bytes.iter().map(letter).collect(), Alphabet::Windows)
            }
            _ => return Err("This file is no text."),
        },
    })
}

/// The bytes of a text, or None if it has letters that the file's alphabet does not have.
fn encode(text: &str, form: Form) -> Option<Vec<u8>> {
    let text = if form.crlf { text.replace('\n', "\r\n") } else { text.to_string() };
    Some(match form.alphabet {
        Alphabet::Unicode => text.into_bytes(),
        Alphabet::Marked => [b"\xef\xbb\xbf", text.as_bytes()].concat(),
        Alphabet::Wide { big } => {
            let units = std::iter::once(0xfeff).chain(text.encode_utf16());
            units.flat_map(|unit| if big { unit.to_be_bytes() } else { unit.to_le_bytes() }).collect()
        }
        Alphabet::Windows => text.chars().map(|letter| match WINDOWS.iter().position(|known| *known == letter) {
            Some(place) => Some(0x80 + place as u8),
            None => u8::try_from(u32::from(letter)).ok().filter(|byte| !(0x80..0xa0).contains(byte)),
        }).collect::<Option<_>>()?,
    })
}

impl Text {
    pub fn read(path: &Path) -> Result<Self, String> {
        let fail = |error| format!("This file cannot be read: {}.", reason(&error));
        let stamp = Stamp::of(path).map_err(fail)?;
        if path.metadata().map_err(fail)?.len() > MOST_BYTES {
            return Err(format!("This text is too long for Citadel, which takes up to {} MB.", MOST_BYTES >> 20));
        }
        let (mut text, alphabet) = decode(&std::fs::read(path).map_err(fail)?)?;
        // If some lines end in one way and some in the other, each keeps its own.
        let crlf = text.contains("\r\n") && text.matches('\n').count() == text.matches("\r\n").count();
        if crlf {
            text = text.replace("\r\n", "\n");
        }
        Ok(Self { text, form: Form { alphabet, crlf }, stamp })
    }
}

/// Writes a text into its file, or into a copy in a folder. `known` is what the file was like when it was read.
pub fn save(path: &Path, text: &str, form: Form, known: Stamp, copy: Option<&Path>, sure: bool) -> Result<Saved, String> {
    let fail = |error| format!("This could not be saved: {}.", reason(&error));
    if copy.is_none() && !sure && Stamp::of(path).is_ok_and(|now| now != known) {
        return Ok(Saved::Ask("Something else has changed this file since it was opened.".to_string()));
    }
    let bytes = match encode(text, form) {
        Some(bytes) => bytes,
        None if sure || copy.is_some() => encode(text, Form { alphabet: Alphabet::Unicode, ..form }).unwrap_or_default(),
        None => return Ok(Saved::Ask("This old file has no way to write some of the new letters. Saved anyway, all of it becomes Unicode.".to_string())),
    };
    let target = match copy {
        Some(folder) => crate::trash::free_name(&folder.join(path.file_name().unwrap_or_default())).ok_or("There is no name left for a copy.")?,
        None => path.to_path_buf(),
    };
    let stamp = replace(&target, &bytes).map_err(fail)?;
    Ok(Saved::Done(target, stamp))
}

/// Cuts a text where a line ends. Together, the parts are the text again.
pub fn parts(text: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut rest = text;
    while rest.len() > PART {
        let mut end = PART;
        while !rest.is_char_boundary(end) {
            end -= 1;
        }
        // A line that never ends is cut somewhere.
        let end = rest[..end].rfind('\n').map_or(end, |line| line + 1);
        parts.push(rest[..end].to_string());
        rest = &rest[end..];
    }
    parts.push(rest.to_string());
    parts
}

#[cfg(test)]
mod tests {
    use super::super::files::tests::Scratch;
    use super::*;

    fn round(bytes: &[u8]) -> (String, Option<Vec<u8>>) {
        let scratch = Scratch::new(&format!("text-{}", bytes.len()));
        let path = scratch.0.join("a.txt");
        std::fs::write(&path, bytes).unwrap();
        let read = Text::read(&path).unwrap();
        (read.text.clone(), encode(&read.text, read.form))
    }

    #[test]
    fn a_file_is_written_as_it_was() {
        for (bytes, text) in [
            (&b"a\r\nb\r\n"[..], "a\nb\n"),
            (b"a\r\nb\nc", "a\r\nb\nc"),
            ("\u{feff}ü\n".as_bytes(), "ü\n"),
            (b"caf\xe9 \x80 and some more words", "café € and some more words"),
            (b"\xff\xfeh\0i\0\r\0\n\0", "hi\n"),
            (b"\xfe\xff\0h\0i", "hi"),
            (b"", ""),
        ] {
            let (read, written) = round(bytes);
            assert_eq!((read.as_str(), written.as_deref()), (text, Some(bytes)));
        }
        assert_eq!(encode("語", Form { alphabet: Alphabet::Windows, crlf: false }), None);
    }

    #[test]
    fn a_program_is_no_text() {
        for (bytes, text) in [(&b"\x7fELF\x02\x01\x01\0\0"[..], false), (b"hello", true), ("süß".as_bytes(), true), (b"\x89PNG\r\n\x1a\n", false)] {
            assert_eq!(is_text(bytes), text, "{bytes:?}");
        }
        // In the middle of a letter.
        assert!(is_text(&"ab語".as_bytes()[..4]));
        assert!(decode(b"abc\0def").is_err());
    }

    #[test]
    fn nothing_of_another_is_overwritten_without_a_word() {
        let scratch = Scratch::new("save");
        let path = scratch.file("a.txt", "one");
        let read = Text::read(&path).unwrap();
        let Ok(Saved::Done(_, stamp)) = save(&path, "two!", read.form, read.stamp, None, false) else { panic!() };
        assert!(matches!(save(&path, "three", read.form, read.stamp, None, false), Ok(Saved::Ask(_))));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "two!");
        let Ok(Saved::Done(copy, _)) = save(&path, "three", read.form, read.stamp, Some(&scratch.0), false) else { panic!() };
        assert_eq!((copy.file_name().unwrap().to_str(), std::fs::read_to_string(&copy).unwrap().as_str()), (Some("a.2.txt"), "three"));
        assert!(matches!(save(&path, "four", read.form, read.stamp, None, true), Ok(Saved::Done(..))));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "four");
        let old = Form { alphabet: Alphabet::Windows, crlf: false };
        assert!(matches!(save(&path, "語", old, Stamp::of(&path).unwrap(), None, false), Ok(Saved::Ask(_))));
        assert_ne!(stamp, read.stamp);
    }

    #[test]
    fn parts_end_with_a_line_and_lose_nothing() {
        let text = "a line of some words\n".repeat(9000);
        let cut = parts(&text);
        assert!(cut.len() > 3 && cut.iter().all(|part| part.len() <= PART && part.ends_with('\n')));
        assert_eq!(cut.concat(), text);
        let long = "語".repeat(PART);
        assert_eq!(parts(&long).concat(), long);
        assert_eq!(parts(""), [""]);
    }
}
