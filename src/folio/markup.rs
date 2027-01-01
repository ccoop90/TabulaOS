//! Turns a note into blocks for the page that Almanac reads with.

use super::typing::item_of;
use crate::almanac::page::{escape, plain as words_in, Block, Kind};
use pulldown_cmark::{Event, HeadingLevel, Options, Parser, Tag, TagEnd};
use std::ops::Range;

/// Lines of code or plain text in one block. A page only draws the blocks on screen.
const MOST_LINES: usize = 40;
const ADDRESSES: [&str; 6] = ["https://", "http://", "mailto:", "tel:", "sms:", "geo:"];

#[derive(Clone, Debug, PartialEq)]
pub struct Piece {
    pub block: Block,
    /// Where it begins in the note.
    pub at: usize,
}

/// A paragraph for every one in a plain text, as it was typed.
pub fn plain(text: &str) -> Vec<Piece> {
    let mut pieces = Vec::new();
    let mut lines: Vec<&str> = Vec::new();
    let mut start = 0;
    let mut at = 0;
    for line in text.split('\n') {
        let empty = line.trim().is_empty();
        if (empty || lines.len() >= MOST_LINES) && !lines.is_empty() {
            pieces.push(piece(Kind::Text, "", typed(&lines), start));
            lines.clear();
        }
        if !empty {
            if lines.is_empty() {
                start = at;
            }
            lines.push(line);
        }
        at += line.len() + 1;
    }
    if !lines.is_empty() {
        pieces.push(piece(Kind::Text, "", typed(&lines), start));
    }
    pieces
}

fn typed(lines: &[&str]) -> String {
    lines.iter().map(|line| with_links(line, spaced)).collect::<Vec<_>>().join("<br>")
}

fn piece(kind: Kind, marker: &str, html: String, at: usize) -> Piece {
    Piece { block: Block { kind, marker: marker.to_string(), html }, at }
}

/// Text that keeps its spaces.
fn spaced(text: &str) -> String {
    let text = escape(text).replace('\t', "    ");
    let mut kept = String::with_capacity(text.len());
    let mut last = '\n';
    for sign in text.chars() {
        kept.push(if sign == ' ' && matches!(last, ' ' | '\n') { '\u{a0}' } else { sign });
        last = sign;
    }
    kept
}

/// Makes links of the web addresses in a text. `show` gives the HTML for what is between them.
fn with_links(text: &str, show: impl Fn(&str) -> String) -> String {
    let mut html = String::new();
    let mut rest = text;
    while let Some(start) = ["https://", "http://"].iter().filter_map(|sign| rest.find(sign)).min() {
        let end = rest[start..].find(|sign: char| sign.is_whitespace() || "<>\"|".contains(sign)).map_or(rest.len(), |end| end + start);
        let mut address = rest[start..end].trim_end_matches(['.', ',', ';', ':', '!', '?', '\'', '*', '_']);
        // A bracket belongs to it only if it was opened in it.
        while address.ends_with(')') && address.matches(')').count() > address.matches('(').count() {
            address = address[..address.len() - 1].trim_end_matches(['.', ',', ';', ':', '!', '?']);
        }
        let alone = !rest[..start].ends_with(char::is_alphanumeric) && !address.ends_with("://");
        html.push_str(&show(&rest[..start]));
        if alone {
            html.push_str(&format!("<a href=\"{0}\">{0}</a>", escape(address)));
        } else {
            html.push_str(&show(address));
        }
        rest = &rest[start + address.len()..];
    }
    html.push_str(&show(rest));
    html
}

/// What a link in a note may lead to: an address for another app, or another note.
pub fn is_address(link: &str) -> bool {
    ADDRESSES.iter().any(|start| link.get(..start.len()).is_some_and(|sign| sign.eq_ignore_ascii_case(start)))
        && !link.contains(|sign: char| sign.is_control() || sign == ' ')
}

pub fn is_other_note(link: &str) -> bool {
    let path = link.split('#').next().unwrap_or_default();
    !path.contains(':') && !path.starts_with('/') && super::notes::is_note(std::path::Path::new(path))
}

#[derive(Default)]
struct Writer {
    pieces: Vec<Piece>,
    html: String,
    /// Text that may be a part of a longer one.
    text: String,
    at: Option<usize>,
    /// Open lists: the next number, or `None` for bullets.
    lists: Vec<Option<u64>>,
    /// What stands before the next line of a list.
    marker: Option<String>,
    task: Option<bool>,
    in_item: usize,
    quotes: usize,
    heading: u8,
    links: Vec<bool>,
    code: Option<String>,
    hidden: bool,
    head: Vec<String>,
    cells: Vec<String>,
}

impl Writer {
    fn words(&mut self) {
        let text = std::mem::take(&mut self.text);
        if self.links.iter().any(|link| *link) {
            self.html.push_str(&escape(&text));
        } else {
            self.html.push_str(&with_links(&text, escape));
        }
    }

    fn tag(&mut self, tag: &str) {
        self.words();
        self.html.push_str(tag);
    }

    /// Ends a block, if anything is in it.
    fn flush(&mut self) {
        self.words();
        let html = std::mem::take(&mut self.html);
        let at = self.at.take();
        let html = html.trim_end_matches("<br>").trim();
        if html.is_empty() && self.marker.is_none() {
            return;
        }
        let depth = self.lists.len().saturating_sub(1).min(2) as u8;
        let marker = self.marker.take().unwrap_or_default();
        let kind = match (self.task.take(), self.heading, self.in_item) {
            (Some(done), ..) => Kind::Task(depth, done),
            (None, 1.., _) => Kind::Heading(self.heading.min(3)),
            (None, _, 1..) => Kind::Item(depth),
            _ if self.quotes > 0 => Kind::Quote,
            _ => Kind::Text,
        };
        self.pieces.push(piece(kind, &marker, html.to_string(), at.unwrap_or(0)));
    }

    fn start(&mut self, tag: Tag, place: &Range<usize>) {
        let holds_words = !matches!(tag, Tag::List(_) | Tag::Table(_) | Tag::TableHead | Tag::TableCell);
        match tag {
            Tag::Paragraph => {}
            Tag::Heading { level, .. } => {
                self.flush();
                self.heading = match level {
                    HeadingLevel::H1 => 1,
                    HeadingLevel::H2 => 2,
                    _ => 3,
                };
            }
            Tag::BlockQuote(_) => {
                self.flush();
                self.quotes += 1;
            }
            Tag::CodeBlock(_) => {
                self.flush();
                self.code = Some(String::new());
            }
            Tag::List(first) => {
                self.flush();
                self.lists.push(first);
            }
            Tag::Item => {
                self.flush();
                self.in_item += 1;
                self.marker = Some(match self.lists.last_mut() {
                    Some(Some(number)) => {
                        *number += 1;
                        format!("{}.", *number - 1)
                    }
                    _ => "•".to_string(),
                });
            }
            Tag::Table(_) => {
                self.flush();
                self.head.clear();
            }
            Tag::TableHead | Tag::TableRow => self.cells.clear(),
            Tag::Emphasis => self.tag("<i>"),
            Tag::Strong => self.tag("<b>"),
            Tag::Strikethrough => self.tag("<s>"),
            Tag::Link { dest_url, .. } => {
                let good = is_address(&dest_url) || is_other_note(&dest_url);
                if good {
                    self.tag(&format!("<a href=\"{}\">", escape(&dest_url)));
                } else {
                    self.words();
                }
                self.links.push(good);
            }
            // Only what a picture shows is told.
            Tag::Image { .. } => self.tag("<i>["),
            Tag::MetadataBlock(_) => self.hidden = true,
            _ => {}
        }
        if holds_words && self.at.is_none() {
            self.at = Some(place.start);
        }
    }

    fn end(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Paragraph | TagEnd::HtmlBlock => self.flush(),
            TagEnd::Heading(_) => {
                self.flush();
                self.heading = 0;
            }
            TagEnd::BlockQuote(_) => {
                self.flush();
                self.quotes = self.quotes.saturating_sub(1);
            }
            TagEnd::CodeBlock => {
                let code = self.code.take().unwrap_or_default();
                let start = self.at.take().unwrap_or(0);
                let lines: Vec<&str> = code.trim_end_matches('\n').split('\n').collect();
                for part in lines.chunks(MOST_LINES) {
                    let html = part.iter().map(|line| spaced(line)).collect::<Vec<_>>().join("<br>");
                    self.pieces.push(piece(Kind::Code, "", html, start));
                }
            }
            TagEnd::List(_) => {
                self.flush();
                self.lists.pop();
            }
            TagEnd::Item => {
                self.flush();
                self.in_item = self.in_item.saturating_sub(1);
            }
            TagEnd::TableCell => {
                self.words();
                self.cells.push(std::mem::take(&mut self.html).trim().to_string());
            }
            TagEnd::TableHead => self.head = std::mem::take(&mut self.cells),
            TagEnd::TableRow => {
                // One value below the other, since a phone is narrow.
                let cells = self.cells.iter().enumerate().filter(|(_, cell)| !cell.is_empty());
                let lines: Vec<String> = cells
                    .map(|(column, cell)| match self.head.get(column).filter(|name| !name.is_empty()) {
                        Some(name) => format!("<b>{name}</b> {cell}"),
                        None => cell.clone(),
                    })
                    .collect();
                let at = self.at.take().unwrap_or(0);
                self.pieces.push(piece(Kind::Record, "", lines.join("<br>"), at));
            }
            TagEnd::Emphasis => self.tag("</i>"),
            TagEnd::Strong => self.tag("</b>"),
            TagEnd::Strikethrough => self.tag("</s>"),
            TagEnd::Link => {
                if self.links.last() == Some(&true) {
                    self.html.push_str(&escape(&std::mem::take(&mut self.text)));
                    self.html.push_str("</a>");
                } else {
                    self.words();
                }
                self.links.pop();
            }
            TagEnd::Image => self.tag("]</i>"),
            TagEnd::MetadataBlock(_) => {
                self.hidden = false;
                self.at = None;
            }
            _ => {}
        }
    }
}

pub fn markdown(text: &str) -> Vec<Piece> {
    let options = Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_YAML_STYLE_METADATA_BLOCKS;
    let mut writer = Writer::default();
    for (event, place) in Parser::new_ext(text, options).into_offset_iter() {
        match event {
            Event::Start(tag) => writer.start(tag, &place),
            Event::End(tag) => writer.end(tag),
            _ if writer.hidden => {}
            Event::Text(words) => match &mut writer.code {
                Some(code) => code.push_str(&words),
                None => writer.text.push_str(&words),
            },
            Event::Code(words) => {
                let words = escape(&words);
                writer.tag(&format!("<code>{words}</code>"));
            }
            // In a note, a line ends where it was ended.
            Event::SoftBreak | Event::HardBreak => writer.tag("<br>"),
            Event::Html(html) | Event::InlineHtml(html) => {
                let tag = html.trim().to_ascii_lowercase();
                if matches!(tag.as_str(), "<br>" | "<br/>" | "<br />") {
                    writer.tag("<br>");
                } else if !tag.starts_with("<!--") {
                    writer.text.push_str(&html);
                }
            }
            Event::Rule => {
                writer.flush();
                writer.pieces.push(piece(Kind::Rule, "", String::new(), place.start));
            }
            Event::TaskListMarker(done) => {
                writer.task = Some(done);
                writer.marker = Some(String::new());
            }
            _ => {}
        }
    }
    writer.flush();
    writer.pieces
}

/// The words of a line, without what Markdown puts around them.
pub fn words_of(line: &str) -> String {
    markdown(line).iter().map(|piece| words_in(&piece.block.html)).collect::<Vec<_>>().join(" ").trim().to_string()
}

/// Ticks a task or takes its tick away. `at` is where its line of the list begins.
pub fn toggle(text: &str, at: usize) -> Option<String> {
    let start = text.get(..at)?.rfind('\n').map_or(0, |end| end + 1);
    let line = text[start..].split('\n').next()?;
    // It can be in a quote, where other signs come first.
    let item = at.max(start);
    let skipped = text[item..].len() - text[item..].trim_start_matches([' ', '\t', '>']).len();
    let item = item + skipped;
    let rest = &text[item..(start + line.len()).max(item)];
    let done = item_of(rest)?.done?;
    let sign = item + rest.find('[')? + 1;
    let mut changed = text.to_string();
    changed.replace_range(sign..sign + 1, if done { " " } else { "x" });
    Some(changed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str) -> Vec<(Kind, String, String)> {
        markdown(text).into_iter().map(|piece| (piece.block.kind, piece.block.marker, piece.block.html)).collect()
    }

    fn block(kind: Kind, marker: &str, html: &str) -> (Kind, String, String) {
        (kind, marker.to_string(), html.to_string())
    }

    #[test]
    fn markdown_becomes_blocks() {
        let text = "---\ntags: sea\n---\n# Tides *now*\nHigh at **6**\nand `7 < 8`\n\n> Mind the ~~gap~~ rocks\n\n---\n\n```sh\nif x\n  y\n```\n";
        assert_eq!(read(text), [
            block(Kind::Heading(1), "", "Tides <i>now</i>"),
            block(Kind::Text, "", "High at <b>6</b><br>and <code>7 &lt; 8</code>"),
            block(Kind::Quote, "", "Mind the <s>gap</s> rocks"),
            block(Kind::Rule, "", ""),
            block(Kind::Code, "", "if x<br>\u{a0}\u{a0}y"),
        ]);
    }

    #[test]
    fn lists_keep_their_shape() {
        let text = "3. three\n4. four\n   - inner\n     more\n\n- [ ] open\n  - [x] shut\n\n- loose\n\n  second\n-\n";
        assert_eq!(read(text), [
            block(Kind::Item(0), "3.", "three"),
            block(Kind::Item(0), "4.", "four"),
            block(Kind::Item(1), "•", "inner<br>more"),
            block(Kind::Task(0, false), "", "open"),
            block(Kind::Task(1, true), "", "shut"),
            block(Kind::Item(0), "•", "loose"),
            block(Kind::Item(0), "", "second"),
            block(Kind::Item(0), "•", ""),
        ]);
    }

    #[test]
    fn tables_become_one_record_for_each_row() {
        assert_eq!(read("| Port | High |\n|---|---|\n| Brest | **6** |\n| Calais | |\n"), [
            block(Kind::Record, "", "<b>Port</b> Brest<br><b>High</b> <b>6</b>"),
            block(Kind::Record, "", "<b>Port</b> Calais"),
        ]);
    }

    #[test]
    fn only_links_that_lead_somewhere_are_links() {
        let html = |text: &str| read(text).pop().unwrap().2;
        assert_eq!(html("[a](https://a.test/?x=1&y)"), "<a href=\"https://a.test/?x=1&amp;y\">a</a>");
        assert_eq!(html("[a](Other%20note.md)"), "<a href=\"Other%20note.md\">a</a>");
        for bad in ["javascript:alert(1)", "file:///etc/passwd", "/etc/motd.txt", "#top", "a.sh"] {
            assert_eq!(html(&format!("[a]({bad})")), "a", "{bad}");
        }
        assert_eq!(html("See (https://a.test/b_c_d)."), "See (<a href=\"https://a.test/b_c_d\">https://a.test/b_c_d</a>).");
        assert_eq!(html("https://"), "https://");
        assert_eq!(html("![A map](map.png)"), "<i>[A map]</i>");
        // HTML in a note is text, so nothing in it can act.
        assert_eq!(html("a <script>x</script><br>b"), "a &lt;script&gt;x&lt;/script&gt;<br>b");
    }

    #[test]
    fn a_plain_text_stays_as_it_was_typed() {
        let text = "# no heading\n  *two*  spaces\n\n\n- [ ] no task\nhttp://a.test";
        let pieces = plain(text);
        assert_eq!(pieces.iter().map(|piece| piece.at).collect::<Vec<_>>(), [0, text.find("- [").unwrap()]);
        assert_eq!(pieces[0].block.html, "# no heading<br>\u{a0}\u{a0}*two* \u{a0}spaces");
        assert_eq!(pieces[1].block.html, "- [ ] no task<br><a href=\"http://a.test\">http://a.test</a>");
        assert_eq!(plain(&"line\n".repeat(MOST_LINES * 2 + 1)).len(), 3);
        assert!(plain("\n \n").is_empty());
    }

    #[test]
    fn a_tap_ticks_the_right_task() {
        let mut text = "Buy\n\n- [ ] é\n  1. [X] b\n\n> - [ ] c\n\n- d\n- [ ] \\[ \\] e".to_string();
        let tasks = |text: &str| -> Vec<(usize, bool)> {
            let pieces = markdown(text).into_iter();
            pieces.filter_map(|piece| if let Kind::Task(_, done) = piece.block.kind { Some((piece.at, done)) } else { None }).collect()
        };
        for number in 0..4 {
            let before = tasks(&text);
            assert_eq!(before.len(), 4);
            text = toggle(&text, before[number].0).unwrap();
            let mut wanted = before.clone();
            wanted[number].1 = !wanted[number].1;
            assert_eq!(tasks(&text), wanted);
        }
        assert_eq!(text, "Buy\n\n- [x] é\n  1. [ ] b\n\n> - [x] c\n\n- d\n- [x] \\[ \\] e");
        assert_eq!(toggle(&text, text.find("- d").unwrap()), None);
        assert_eq!(toggle(&text, 1000), None);
    }

    #[test]
    fn every_block_knows_where_it_begins() {
        let text = "One\n\n# Two\n\n- three\n- four\n\n  five\n\n> six\n\n```\nseven\n```\n\n| a |\n|---|\n| eight |\n\n***\n\nnine";
        let starts: Vec<&str> = markdown(text).iter().map(|piece| text[piece.at..].lines().next().unwrap()).collect();
        assert_eq!(starts, ["One", "# Two", "- three", "- four", "five", "> six", "```", "| eight |", "***", "nine"]);
    }

    #[test]
    fn nothing_makes_it_slow_or_stop() {
        let started = std::time::Instant::now();
        for text in ["*".repeat(100_000), "[".repeat(100_000), "> ".repeat(20_000), "https://a ".repeat(10_000), "- ".repeat(5_000), "|a".repeat(20_000)] {
            markdown(&text);
            plain(&text);
        }
        assert!(started.elapsed().as_secs() < 20, "{:?}", started.elapsed());
    }
}
