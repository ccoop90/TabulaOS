//! Turns the HTML of a wiki page into blocks that read well on a narrow screen.
//!
//! What only serves the website is left out: scripts, menus, navigation boxes and the numbers
//! of footnotes. Tables that are too wide become one short list per row.

use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// 1 to 3, from the largest.
    Heading(u8),
    Text,
    /// A list's line, and how deep it is in other lists.
    Item(u8),
    /// A list's line with a box to tick, and whether it is. Folio's notes have them.
    Task(u8, bool),
    Quote,
    Code,
    /// One row of a table with two columns.
    Pair,
    /// A row of a wider table, one value per line.
    Record,
    /// A line across the page.
    Rule,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Block {
    pub kind: Kind,
    /// What stands before a list's line.
    pub marker: String,
    /// Simple HTML: `b`, `i`, `code`, `sub`, `sup`, `br` and links.
    pub html: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Page {
    pub blocks: Vec<Block>,
    /// Which block a link's `#fragment` means.
    pub anchors: HashMap<String, usize>,
}

const VOID: &[&str] = &[
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source", "track", "wbr",
];
/// Pictures are not shown, and their captions make no sense alone.
const HIDDEN: &[&str] = &[
    "audio", "button", "canvas", "figcaption", "form", "head", "iframe", "input", "nav", "noscript", "object", "script", "select",
    "style", "svg", "template", "textarea", "video",
];
const HIDDEN_CLASSES: &[&str] = &[
    "catlinks", "gallerytext", "geo-nondefault", "hidden-content", "metadata", "mw-editsection", "mw-empty-elt", "mw-jump-link",
    "mw-references", "mw-references-wrap", "navbox", "navbox-styles", "noprint", "printfooter", "reference",
    "references", "reflist", "sidebar", "sistersitebox", "thumbcaption", "toc", "vertical-navbox", "zim-footer",
];
const LINES: &[&str] = &[
    "address", "article", "aside", "blockquote", "body", "center", "dd", "details", "div", "dl", "dt", "fieldset",
    "figure", "footer", "h1", "h2", "h3", "h4", "h5", "h6", "header", "hr", "html", "li", "main", "ol",
    "p", "pre", "section", "summary", "ul",
];

#[derive(Debug, PartialEq)]
enum Token<'a> {
    Text(&'a str),
    Open { name: String, attributes: Vec<(String, String)>, closed: bool },
    Close(String),
}

/// Splits HTML into tags and text. It never fails: what makes no sense is text.
struct Tokens<'a> {
    rest: &'a str,
    /// A script's or style's content is not HTML; it ends at this tag.
    raw: Option<String>,
}

impl<'a> Iterator for Tokens<'a> {
    type Item = Token<'a>;

    fn next(&mut self) -> Option<Token<'a>> {
        loop {
            if self.rest.is_empty() {
                return None;
            }
            if let Some(name) = self.raw.take() {
                let end = format!("</{name}");
                let place = (0..self.rest.len()).find(|place| {
                    self.rest.as_bytes()[*place..]
                        .get(..end.len())
                        .is_some_and(|text| text.eq_ignore_ascii_case(end.as_bytes()))
                });
                self.rest = &self.rest[place.unwrap_or(self.rest.len())..];
                continue;
            }
            if let Some(comment) = self.rest.strip_prefix("<!--") {
                self.rest = comment.split_once("-->").map_or("", |(_, rest)| rest);
                continue;
            }
            if self.rest.starts_with("<!") || self.rest.starts_with("<?") {
                self.rest = self.rest.split_once('>').map_or("", |(_, rest)| rest);
                continue;
            }
            if let Some(tag) = self.rest.strip_prefix("</") {
                let (name, rest) = tag.split_once('>').unwrap_or((tag, ""));
                self.rest = rest;
                return Some(Token::Close(name.trim().to_ascii_lowercase()));
            }
            let after = self.rest.strip_prefix('<').and_then(|tag| tag.chars().next());
            if after.is_some_and(|letter| letter.is_ascii_alphabetic()) {
                return Some(self.tag());
            }
            // A lone "<" is text.
            let start = usize::from(self.rest.starts_with('<'));
            let end = self.rest[start..].find('<').map_or(self.rest.len(), |end| end + start);
            let (text, rest) = self.rest.split_at(end);
            self.rest = rest;
            return Some(Token::Text(text));
        }
    }
}

impl<'a> Tokens<'a> {
    fn tag(&mut self) -> Token<'a> {
        let tag = &self.rest[1..];
        let ends_name = |letter: char| letter.is_whitespace() || letter == '>' || letter == '/';
        let end = tag.find(ends_name).unwrap_or(tag.len());
        let name = tag[..end].to_ascii_lowercase();
        let mut rest = &tag[end..];
        let mut attributes = Vec::new();
        let mut closed = false;
        loop {
            rest = rest.trim_start();
            if let Some(after) = rest.strip_prefix('/') {
                closed = true;
                rest = after;
                continue;
            }
            if rest.is_empty() {
                break;
            }
            if let Some(after) = rest.strip_prefix('>') {
                rest = after;
                break;
            }
            closed = false;
            let end = rest
                .char_indices()
                .skip(1)
                .find(|(_, letter)| ends_name(*letter) || *letter == '=')
                .map_or(rest.len(), |(end, _)| end);
            let key = rest[..end].to_ascii_lowercase();
            rest = rest[end..].trim_start();
            let mut value = "";
            if let Some(after) = rest.strip_prefix('=') {
                rest = after.trim_start();
                let quote = rest.chars().next().filter(|letter| matches!(letter, '"' | '\''));
                (value, rest) = match quote {
                    Some(quote) => rest[1..].split_once(quote).unwrap_or((&rest[1..], "")),
                    None => rest.split_at(
                        rest.find(|letter: char| letter.is_whitespace() || letter == '>').unwrap_or(rest.len()),
                    ),
                };
            }
            attributes.push((key, decode(value)));
        }
        self.rest = rest;
        if !closed && matches!(name.as_str(), "script" | "style" | "textarea" | "title") {
            self.raw = Some(name.clone());
        }
        Token::Open { name, attributes, closed }
    }
}

/// Replaces `&amp;` and the like.
fn decode(text: &str) -> String {
    let mut decoded = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(place) = rest.find('&') {
        decoded.push_str(&rest[..place]);
        rest = &rest[place..];
        let end = rest.char_indices().take(12).find(|(_, letter)| *letter == ';').map(|(end, _)| end);
        match end.and_then(|end| Some((entity(&rest[1..end])?, end))) {
            Some((letters, end)) => {
                decoded.push_str(&letters);
                rest = &rest[end + 1..];
            }
            None => {
                decoded.push('&');
                rest = &rest[1..];
            }
        }
    }
    decoded.push_str(rest);
    decoded
}

fn entity(name: &str) -> Option<String> {
    if let Some(number) = name.strip_prefix('#') {
        let code = match number.strip_prefix(['x', 'X']) {
            Some(number) => u32::from_str_radix(number, 16).ok()?,
            None => number.parse().ok()?,
        };
        return char::from_u32(code).filter(|letter| *letter != '\0').map(String::from);
    }
    // Wikis write other letters as themselves.
    Some(
        match name {
            "amp" => "&",
            "lt" => "<",
            "gt" => ">",
            "quot" => "\"",
            "apos" => "'",
            "nbsp" => "\u{a0}",
            "ensp" | "emsp" => " ",
            "thinsp" => "\u{2009}",
            "ndash" => "–",
            "mdash" => "—",
            "hellip" => "…",
            "lsquo" => "‘",
            "rsquo" => "’",
            "ldquo" => "“",
            "rdquo" => "”",
            "laquo" => "«",
            "raquo" => "»",
            "bull" => "•",
            "middot" => "·",
            "times" => "×",
            "divide" => "÷",
            "minus" => "−",
            "plusmn" => "±",
            "deg" => "°",
            "prime" => "′",
            "Prime" => "″",
            "frac12" => "½",
            "frac14" => "¼",
            "frac34" => "¾",
            "sup2" => "²",
            "sup3" => "³",
            "micro" => "µ",
            "copy" => "©",
            "reg" => "®",
            "trade" => "™",
            "euro" => "€",
            "pound" => "£",
            "larr" => "←",
            "rarr" => "→",
            "le" => "≤",
            "ge" => "≥",
            "ne" => "≠",
            "shy" | "zwnj" | "zwj" | "lrm" | "rlm" => "",
            _ => return None,
        }
        .to_string(),
    )
}

pub fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// The words of a block, for titles and comparisons.
pub fn plain(html: &str) -> String {
    let words: String = Tokens { rest: html, raw: None }
        .map(|token| match token {
            Token::Text(text) => decode(text),
            Token::Open { name, .. } if name == "br" => " ".to_string(),
            _ => String::new(),
        })
        .collect();
    words.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[derive(Clone, Debug, Default)]
struct Cell {
    html: String,
    header: bool,
    columns: usize,
    rows: usize,
}

struct Element {
    name: String,
    hidden: bool,
    /// The inline tag that it put into the line.
    inline: Option<(String, String)>,
}

#[derive(Default)]
struct Reader {
    blocks: Vec<Block>,
    anchors: HashMap<String, usize>,
    stack: Vec<Element>,
    hidden: usize,
    line: String,
    /// Whether the line has anything but tags.
    filled: bool,
    /// Whether the line ends in a space, so that the next one is dropped.
    spaced: bool,
    /// Open lists: the next number, or `None` for bullets.
    lists: Vec<Option<u32>>,
    /// The marker for the next line of a list.
    marker: Option<String>,
    heading: Option<u8>,
    quotes: usize,
    code: usize,
    term: usize,
    /// How many tables are open. Only the outermost one keeps its shape.
    tables: usize,
    rows: Vec<Vec<Cell>>,
}

/// `keep` decides about links: it gives the address to put in, or `None` for plain text.
pub fn read(html: &str, title: &str, keep: impl Fn(&str) -> Option<String>) -> Page {
    let mut reader = Reader::default();
    for token in (Tokens { rest: html, raw: None }) {
        match token {
            Token::Text(text) => reader.text(&decode(text)),
            Token::Open { name, attributes, closed } => reader.open(name, &attributes, closed, &keep),
            Token::Close(name) => reader.close(&name),
        }
    }
    reader.end_line();
    reader.end_table();
    reader.tidy(title)
}

impl Reader {
    fn text(&mut self, text: &str) {
        if self.hidden > 0 {
            return;
        }
        if self.code > 0 {
            for (place, line) in text.split('\n').enumerate() {
                if place > 0 {
                    self.line.push_str("<br>");
                }
                // Spaces at the beginning of a line would be lost.
                self.line.push_str(&escape(&line.replace(' ', "\u{a0}")));
                self.filled |= !line.trim().is_empty();
            }
            return;
        }
        for letter in text.chars() {
            if letter.is_whitespace() && letter != '\u{a0}' && letter != '\u{2009}' {
                if self.filled && !self.spaced {
                    self.line.push(' ');
                    self.spaced = true;
                }
                continue;
            }
            match letter {
                '&' => self.line.push_str("&amp;"),
                '<' => self.line.push_str("&lt;"),
                '>' => self.line.push_str("&gt;"),
                '\u{ad}' | '\u{200b}' | '\u{feff}' => continue,
                letter => self.line.push(letter),
            }
            self.filled = true;
            self.spaced = false;
        }
    }

    fn open(
        &mut self,
        name: String,
        attributes: &[(String, String)],
        closed: bool,
        keep: &impl Fn(&str) -> Option<String>,
    ) {
        let get = |key: &str| attributes.iter().find(|(known, _)| known == key).map(|(_, value)| value.as_str());
        let hides = HIDDEN.contains(&name.as_str())
            || get("class").is_some_and(|classes| classes.split_whitespace().any(|class| HIDDEN_CLASSES.contains(&class)))
            || get("role") == Some("navigation")
            || get("hidden").is_some()
            || get("style").is_some_and(|style| style.replace(' ', "").contains("display:none"));
        // Formulas come as pictures that these packs leave out, but with their source.
        if name == "math" && self.hidden == 0 {
            if let Some(source) = get("alttext") {
                self.formula(source);
            }
        }
        let hidden = hides || name == "math";
        if self.hidden == 0 && !hidden {
            self.begin(&name, &get);
        }
        if VOID.contains(&name.as_str()) || closed {
            return;
        }
        // Some end tags may be left out.
        if self.hidden == 0 {
            let ends: &[&str] = match name.as_str() {
                "li" => &["li"],
                "dt" | "dd" => &["dt", "dd"],
                "tr" => &["td", "th", "tr"],
                "td" | "th" => &["td", "th"],
                _ => &[],
            };
            let scope = ["ul", "ol", "dl", "table"];
            let place = self.stack.iter().rposition(|element| ends.contains(&element.name.as_str()));
            let limit = self.stack.iter().rposition(|element| scope.contains(&element.name.as_str()));
            if let Some(place) = place.filter(|place| limit.is_none_or(|limit| *place > limit)) {
                // `begin` has run already, so only the bookkeeping is left to do.
                self.stack.truncate(place);
            }
        }
        self.hidden += usize::from(hidden);
        let inline = if hidden || self.hidden > 0 { None } else { self.inline(&name, &get, keep) };
        if let Some((open, _)) = &inline {
            self.line.push_str(open);
        }
        self.stack.push(Element { name, hidden, inline });
    }

    fn formula(&mut self, source: &str) {
        let source = source.trim();
        let source = source
            .strip_prefix("{\\displaystyle")
            .and_then(|source| source.strip_suffix('}'))
            .unwrap_or(source);
        self.line.push_str("<i>");
        self.text(source);
        self.line.push_str("</i>");
    }

    fn inline<'a>(
        &self,
        name: &str,
        get: &impl Fn(&str) -> Option<&'a str>,
        keep: &impl Fn(&str) -> Option<String>,
    ) -> Option<(String, String)> {
        let tag = match name {
            "b" | "strong" | "dt" | "th" => "b",
            "i" | "em" | "cite" | "var" | "dfn" => "i",
            "code" | "kbd" | "samp" | "tt" if self.code == 0 => "code",
            "sub" => "sub",
            "sup" => "sup",
            "a" => {
                // A heading is there to be read, and a link in a link cannot be drawn.
                let nested = self.heading.is_some() || self.stack.iter().any(|element| {
                    element.name == "a" && element.inline.is_some()
                });
                let address = get("href").filter(|_| !nested).and_then(keep)?;
                return Some((format!("<a href=\"{}\">", escape(&address)), "</a>".to_string()));
            }
            _ => return None,
        };
        // The text of a link is drawn in one style.
        if self.stack.iter().any(|element| element.name == "a" && element.inline.is_some()) {
            return None;
        }
        // Headings are bold as they are.
        if self.heading.is_some() && tag == "b" {
            return None;
        }
        Some((format!("<{tag}>"), format!("</{tag}>")))
    }

    fn begin<'a>(
        &mut self,
        name: &str,
        get: &impl Fn(&str) -> Option<&'a str>,
    ) {
        if LINES.contains(&name) {
            self.end_line();
        }
        // Parsoid numbers every element; nobody links to those.
        if let Some(id) = get("id").filter(|id| !id.is_empty() && !id.starts_with("mw")) {
            self.anchors.entry(id.to_string()).or_insert(self.blocks.len());
        }
        match name {
            "br" if self.code > 0 || self.filled => {
                self.line.push_str("<br>");
                self.spaced = true;
            }
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                let level = name.as_bytes()[1] - b'0';
                self.heading = Some(level.saturating_sub(1).clamp(1, 3));
            }
            "ul" | "menu" => self.lists.push(None),
            "ol" => {
                let start = get("start").and_then(|start| start.parse().ok()).unwrap_or(1);
                self.lists.push(Some(start));
            }
            "li" => {
                self.marker = Some(match self.lists.last_mut() {
                    Some(Some(number)) => {
                        *number = number.saturating_add(1);
                        format!("{}.", *number - 1)
                    }
                    _ => "•".to_string(),
                });
            }
            "dl" => self.lists.push(None),
            "dt" => self.term += 1,
            "dd" => self.marker = Some(String::new()),
            "blockquote" => self.quotes += 1,
            "pre" => self.code += 1,
            "table" => {
                self.end_line();
                self.tables += 1;
            }
            "caption" if self.tables == 1 => self.end_line(),
            "tr" if self.tables == 1 => {
                self.end_line();
                self.rows.push(Vec::new());
            }
            "td" | "th" if self.tables == 1 => {
                self.end_line();
                let span = |key: &str| get(key).and_then(|span| span.parse().ok()).unwrap_or(1usize).clamp(1, 50);
                if self.rows.is_empty() {
                    self.rows.push(Vec::new());
                }
                if let Some(row) = self.rows.last_mut() {
                    row.push(Cell {
                        html: String::new(),
                        header: name == "th",
                        columns: span("colspan"),
                        rows: span("rowspan"),
                    });
                }
            }
            "tr" | "td" | "th" => self.end_line(),
            _ => {}
        }
    }

    fn close(&mut self, name: &str) {
        let Some(place) = self.stack.iter().rposition(|element| element.name == name) else {
            return;
        };
        // Whatever was left open inside ends here too.
        while self.stack.len() > place {
            let Some(element) = self.stack.last() else { return };
            let (name, hidden, inline) = (element.name.clone(), element.hidden, element.inline.clone());
            if self.hidden == 0 {
                self.finish(&name);
            }
            self.stack.pop();
            self.hidden -= usize::from(hidden);
            if let Some((open, close)) = inline {
                // The line may have ended with it, and then begun again with this tag alone.
                if self.line.ends_with(&open) {
                    self.line.truncate(self.line.len() - open.len());
                } else {
                    self.line.push_str(&close);
                }
            }
        }
    }

    fn finish(&mut self, name: &str) {
        if LINES.contains(&name) {
            self.end_line();
        }
        match name {
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => self.heading = None,
            "ul" | "ol" | "dl" | "menu" => {
                self.lists.pop();
            }
            "li" | "dd" => self.marker = None,
            "dt" => self.term = self.term.saturating_sub(1),
            "blockquote" => self.quotes = self.quotes.saturating_sub(1),
            "pre" => self.code = self.code.saturating_sub(1),
            "caption" | "td" | "th" | "tr" => self.end_line(),
            "table" => {
                self.end_line();
                self.tables = self.tables.saturating_sub(1);
                if self.tables == 0 {
                    self.end_table();
                }
            }
            _ => {}
        }
    }

    /// Ends the line and makes a block of it. Open bold and links go on in the next one.
    fn end_line(&mut self) {
        let open: Vec<_> = self.stack.iter().filter_map(|element| element.inline.clone()).collect();
        let mut line = std::mem::take(&mut self.line);
        for (_, close) in open.iter().rev() {
            line.push_str(close);
        }
        self.line = open.iter().map(|(open, _)| open.as_str()).collect();
        self.spaced = false;
        if !std::mem::take(&mut self.filled) {
            return;
        }
        let html = clean(&line);
        if self.tables > 0 {
            if let Some(cell) = self.rows.last_mut().and_then(|row| row.last_mut()) {
                if !cell.html.is_empty() {
                    cell.html.push_str("<br>");
                }
                if let Some(marker) = self.marker.take().filter(|marker| !marker.is_empty()) {
                    cell.html.push_str(&marker);
                    cell.html.push(' ');
                }
                cell.html.push_str(&html);
                return;
            }
        }
        let depth = self.lists.len().saturating_sub(1).min(2) as u8;
        let (kind, marker) = match self.heading {
            Some(level) => (Kind::Heading(level), String::new()),
            None if self.code > 0 => (Kind::Code, String::new()),
            None if self.term == 0 && !self.lists.is_empty() => {
                // A second paragraph in the same point has no marker of its own.
                (Kind::Item(depth), self.marker.take().unwrap_or_default())
            }
            None if self.quotes > 0 => (Kind::Quote, String::new()),
            None => (Kind::Text, String::new()),
        };
        self.marker = None;
        self.blocks.push(Block { kind, marker, html });
    }

    fn end_table(&mut self) {
        let rows = spread(std::mem::take(&mut self.rows));
        let width = rows.iter().map(Vec::len).max().unwrap_or(0);
        let mut add = |kind: Kind, html: String| {
            if !html.is_empty() {
                self.blocks.push(Block { kind, marker: String::new(), html });
            }
        };
        if width < 2 {
            for cell in rows.into_iter().flatten() {
                add(Kind::Text, cell.html);
            }
            return;
        }
        // Names of the columns, if the first row has nothing else.
        let names = rows.first().filter(|row| row.len() > 1 && row.iter().all(|cell| cell.header)).cloned();
        if width == 2 {
            for row in rows {
                match row.as_slice() {
                    [one, other] if !one.html.is_empty() && !other.html.is_empty() => {
                        let tag = |cell: &Cell| if cell.header { "th" } else { "td" };
                        add(Kind::Pair, format!(
                            "<table><tr><{0}>{1}</{0}><{2}>{3}</{2}></tr></table>",
                            tag(one), one.html, tag(other), other.html));
                    }
                    cells => cells.iter().for_each(|cell| add(Kind::Text, cell.html.clone())),
                }
            }
            return;
        }
        for row in rows.into_iter().skip(usize::from(names.is_some())) {
            let filled: Vec<_> = row.iter().enumerate().filter(|(_, cell)| !cell.html.is_empty()).collect();
            if let [(_, cell)] = filled.as_slice() {
                add(Kind::Text, cell.html.clone());
                continue;
            }
            let lines: Vec<String> = filled
                .iter()
                .map(|(column, cell)| {
                    let name = names.as_ref().and_then(|names| names.get(*column)).map(|name| plain(&name.html));
                    match name.filter(|name| !name.is_empty()) {
                        // The first column says what the row is about.
                        Some(_) if *column == 0 => format!("<b>{}</b>", without_bold(&cell.html)),
                        Some(name) => format!("{}: {}", escape(&name), cell.html),
                        None => cell.html.clone(),
                    }
                })
                .collect();
            let between = if names.is_some() { "<br>" } else { "  ·  " };
            add(Kind::Record, lines.join(between));
        }
    }

    /// Leaves out the title, which stands above the page already, and headings of nothing.
    fn tidy(self, title: &str) -> Page {
        let mut keep = vec![true; self.blocks.len()];
        let mut next: Option<u8> = Some(0);
        for (place, block) in self.blocks.iter().enumerate().rev() {
            if let Kind::Heading(level) = block.kind {
                keep[place] = next.is_none_or(|next| next > level);
                if keep[place] {
                    next = Some(level);
                }
            } else {
                next = None;
            }
        }
        if let Some(first) = self.blocks.first() {
            if matches!(first.kind, Kind::Heading(_)) && plain(&first.html).eq_ignore_ascii_case(title) {
                keep[0] = false;
            }
        }
        let mut places = Vec::with_capacity(keep.len() + 1);
        let mut place = 0;
        for keep in &keep {
            places.push(place);
            place += usize::from(*keep);
        }
        places.push(place);
        let blocks: Vec<_> =
            self.blocks.into_iter().zip(keep).filter(|(_, keep)| *keep).map(|(block, _)| block).collect();
        let last = blocks.len().saturating_sub(1);
        let anchors = self.anchors.into_iter().map(|(id, place)| (id, places[place].min(last))).collect();
        Page { blocks, anchors }
    }
}

fn without_bold(html: &str) -> String {
    html.replace("<b>", "").replace("</b>", "")
}

/// Removes tags without content, and spaces and breaks at the ends.
fn clean(line: &str) -> String {
    let mut line = line.to_string();
    loop {
        let before = line.len();
        for tag in ["b", "i", "code", "sub", "sup"] {
            line = line.replace(&format!("<{tag}></{tag}>"), "").replace(&format!("<{tag}> </{tag}>"), " ");
        }
        while let Some(end) = line.find("\"></a>") {
            let Some(start) = line[..end].rfind("<a href=") else { break };
            line.replace_range(start..end + 6, "");
        }
        line = line.trim_end_matches("<br>").trim_matches(' ').to_string();
        if line.len() == before {
            return line;
        }
    }
}

/// Gives every cell its own column, repeating those that reach over several rows.
fn spread(rows: Vec<Vec<Cell>>) -> Vec<Vec<Cell>> {
    let mut below: Vec<Option<(usize, Cell)>> = Vec::new();
    let mut spread = Vec::with_capacity(rows.len());
    for row in rows {
        let mut line: Vec<Cell> = Vec::new();
        let mut cells = row.into_iter();
        loop {
            let column = line.len();
            if let Some(Some((left, cell))) = below.get_mut(column) {
                line.push(cell.clone());
                *left -= 1;
                if *left == 0 {
                    below[column] = None;
                }
                continue;
            }
            let Some(cell) = cells.next() else { break };
            if below.len() < column + cell.columns {
                below.resize(column + cell.columns, None);
            }
            for place in 0..cell.columns {
                // The rest of a wide cell stays empty.
                let part = if place == 0 { cell.clone() } else { Cell { html: String::new(), ..cell.clone() } };
                if cell.rows > 1 {
                    below[column + place] = Some((cell.rows - 1, part.clone()));
                }
                line.push(part);
            }
        }
        while line.last().is_some_and(|cell| cell.html.is_empty()) {
            line.pop();
        }
        if !line.is_empty() {
            spread.push(line);
        }
    }
    spread
}

/// Where a link on the page `from` leads: a path in the same pack, and the place on that page.
/// Returns `None` for links to somewhere else.
pub fn resolve(from: &str, link: &str) -> Option<(String, String)> {
    let (link, fragment) = link.split_once('#').unwrap_or((link, ""));
    let fragment = percent(fragment);
    if link.is_empty() {
        return Some((from.to_string(), fragment));
    }
    let scheme = link.split(['/', '?', '%', '_', '(']).next().unwrap_or("");
    if link.starts_with('/') || scheme.split_once(':').is_some_and(|(name, _)| {
        !name.is_empty() && name.chars().all(|letter| letter.is_ascii_lowercase() || letter == '+')
    }) {
        return None;
    }
    let link = percent(link.split('?').next().unwrap_or(link));
    let mut parts: Vec<&str> = from.split('/').collect();
    parts.pop();
    for part in link.split('/') {
        match part {
            "." => {}
            ".." => {
                parts.pop();
            }
            part => parts.push(part),
        }
    }
    let path = parts.join("/");
    (!path.is_empty()).then_some((path, fragment))
}

/// The site and page of a link to another wiki, such as `("en.wikipedia.org", "Water")`.
pub fn other_wiki(link: &str) -> Option<(String, String)> {
    let link = link.strip_prefix("https:").or(link.strip_prefix("http:")).unwrap_or(link);
    let (site, path) = link.strip_prefix("//")?.split_once('/')?;
    let path = path.strip_prefix("wiki/")?.split(['#', '?']).next()?;
    (!path.is_empty()).then(|| (site.replace(".m.", "."), percent(path).replace(' ', "_")))
}

/// Decodes `%20` and the like.
pub fn percent(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut place = 0;
    while place < bytes.len() {
        let code = (bytes[place] == b'%')
            .then(|| bytes.get(place + 1..place + 3))
            .flatten()
            .and_then(|digits| std::str::from_utf8(digits).ok())
            .and_then(|digits| u8::from_str_radix(digits, 16).ok());
        decoded.push(code.unwrap_or(bytes[place]));
        place += if code.is_some() { 3 } else { 1 };
    }
    String::from_utf8_lossy(&decoded).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(html: &str) -> Page {
        read(html, "Title", |link| resolve("Title", link).map(|(path, _)| path))
    }

    fn blocks(html: &str) -> Vec<(Kind, String, String)> {
        page(html).blocks.into_iter().map(|block| (block.kind, block.marker, block.html)).collect()
    }

    fn text(html: &str) -> (Kind, String, String) {
        (Kind::Text, String::new(), html.to_string())
    }

    #[test]
    fn paragraphs_keep_their_words_and_nothing_of_the_website() {
        let html = "<html><head><title>x</title><style>p{a:b}</style></head><body><script>if (a<b) {}</script>
            <p>One  <b>bold</b>\n&amp; <i>slanted</i> &lt;word&gt;.<sup class=\"reference\"><a href=\"#n\">[1]</a></sup></p>
            <div class=\"navbox big\"><p>Menu</p></div><p style=\"display: none\">Secret</p><p> </p>
            <span>Loose</span> text</body></html>";
        assert_eq!(blocks(html), [text("One <b>bold</b> &amp; <i>slanted</i> &lt;word&gt;."), text("Loose text")]);
    }

    #[test]
    fn captions_go_with_their_pictures() {
        let html = "<div class=\"thumb\"><img src=\"x\"><div class=\"thumbcaption\">A cat</div></div>
            <figure><a href=\"Cat\"><img src=\"x\"></a><figcaption>Another <b>cat</b></figcaption></figure><p>Text</p>";
        assert_eq!(blocks(html), [text("Text")]);
    }

    #[test]
    fn links_lead_into_the_pack_or_are_plain() {
        let html = "<p><a href=\"./Fire#Use\">Fire</a>, <a href='https://example.org/'>web</a>, <a>none</a></p>";
        assert_eq!(blocks(html), [text("<a href=\"Fire\">Fire</a>, web, none")]);
    }

    #[test]
    fn lists_have_markers_and_depth() {
        let html = "<ul><li>a<ol start=3><li>b<li>c</ol></li><li><p>d</p><p>e</p></li></ul><dl><dt>f</dt><dd>g</dd></dl>";
        let item = |depth, marker: &str, html: &str| (Kind::Item(depth), marker.to_string(), html.to_string());
        assert_eq!(
            blocks(html),
            [item(0, "•", "a"), item(1, "3.", "b"), item(1, "4.", "c"), item(0, "•", "d"), item(0, "", "e"),
             text("<b>f</b>"), item(0, "", "g")]
        );
    }

    #[test]
    fn headings_without_a_text_are_left_out_and_anchors_follow() {
        let html = "<h1>Title</h1><p>a</p><h2 id=\"Empty\">Empty</h2><h2 id=\"See\"><b>See</b></h2><h3>Sub</h3><p>b</p>
            <h2 id=\"End\">References</h2><ol class=\"references\"><li>x</li></ol>";
        let page = page(html);
        let kinds: Vec<_> = page.blocks.iter().map(|block| (block.kind, block.html.as_str())).collect();
        assert_eq!(kinds, [
            (Kind::Text, "a"), (Kind::Heading(1), "See"), (Kind::Heading(2), "Sub"), (Kind::Text, "b")]);
        assert_eq!((page.anchors["See"], page.anchors["Empty"], page.anchors["End"]), (1, 1, 3));
    }

    #[test]
    fn narrow_tables_stay_and_wide_ones_become_records() {
        let html = "<table><tr><th colspan=2>Water</th></tr><tr><th>Boils</th><td>100 °C</td></tr></table>
            <table><tr><th>Name</th><th>Size</th><th>Seen</th></tr>
            <tr><td rowspan=2>A</td><td>1</td><td>yes</td></tr><tr><td>2</td><td></td></tr></table>";
        let other = |kind, html: &str| (kind, String::new(), html.to_string());
        assert_eq!(blocks(html), [
            text("<b>Water</b>"),
            other(Kind::Pair, "<table><tr><th><b>Boils</b></th><td>100 °C</td></tr></table>"),
            other(Kind::Record, "<b>A</b><br>Size: 1<br>Seen: yes"),
            other(Kind::Record, "<b>A</b><br>Size: 2"),
        ]);
    }

    #[test]
    fn bold_goes_on_after_a_line_that_ends_inside_it() {
        assert_eq!(blocks("<b>one<p>two</p></b>three"), [text("<b>one</b>"), text("<b>two</b>"), text("three")]);
    }

    #[test]
    fn formulas_and_code_stay_readable() {
        let html = "<p>So <math alttext=\"{\\displaystyle a<b}\"><mi>a</mi></math>.</p><pre>if x:\n  y</pre>";
        assert_eq!(blocks(html), [
            text("So <i>a&lt;b</i>."), (Kind::Code, String::new(), "if\u{a0}x:<br>\u{a0}\u{a0}y".to_string())]);
    }

    #[test]
    fn nonsense_never_fails() {
        let html = "<p>a <b>b</i> c</table></td><li>d<td>e<!-- x --><a href=>f</a><q r='s>t&#0;&#xffffffff;&amp &unknown; < 5<";
        for end in (0..=html.len()).filter(|end| html.is_char_boundary(*end)) {
            page(&html[..end]);
            page(&html[end..]);
        }
        assert_eq!(blocks("a &unknown; & b < 5"), [text("a &amp;unknown; &amp; b &lt; 5")]);
    }

    #[test]
    fn links_are_resolved() {
        let to = |from: &str, link: &str| resolve(from, link).map(|(path, place)| format!("{path}|{place}"));
        assert_eq!(to("Water", "Ice%20age#In_brief").as_deref(), Some("Ice age|In_brief"));
        assert_eq!(to("Water", "#Uses").as_deref(), Some("Water|Uses"));
        assert_eq!(to("a/b/c.html", "../d.html").as_deref(), Some("a/d.html|"));
        assert_eq!(to("Water", "Star_Trek:_Picard").as_deref(), Some("Star_Trek:_Picard|"));
        assert_eq!(to("Water", "Category:Ice").as_deref(), Some("Category:Ice|"));
        for elsewhere in ["https://x.org/", "mailto:a@b", "geo:1,2", "//x.org/y", "/x"] {
            assert_eq!(to("Water", elsewhere), None, "{elsewhere}");
        }
        assert_eq!(
            other_wiki("https://en.m.wikipedia.org/wiki/New%20York#x"),
            Some(("en.wikipedia.org".to_string(), "New_York".to_string()))
        );
        assert_eq!(other_wiki("https://en.wikipedia.org/w/index.php"), None);
    }
}
