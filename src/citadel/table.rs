//! Tables: what is in them, and how the plain ones, CSV and TSV, are read and written.

/// How many lines tell what stands between the fields.
const SAMPLE: usize = 30;

/// One field. `raw` is there where something else than the text is changed or written: the formula of a cell,
/// or the field as it stands in the file.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Cell {
    pub text: String,
    pub raw: Option<Box<str>>,
}

impl Cell {
    pub fn new(text: &str) -> Self {
        Self { text: text.to_string(), raw: None }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Table {
    pub name: String,
    pub rows: Vec<Vec<Cell>>,
}

impl Table {
    pub fn columns(&self) -> usize {
        self.rows.iter().map(Vec::len).max().unwrap_or(0)
    }

    pub fn get(&self, row: usize, column: usize) -> Option<&Cell> {
        self.rows.get(row)?.get(column)
    }

    /// Puts a cell where there may have been none.
    pub fn put(&mut self, row: usize, column: usize, cell: Cell) {
        if self.rows.len() <= row {
            self.rows.resize(row + 1, Vec::new());
        }
        let row = &mut self.rows[row];
        if row.len() <= column {
            row.resize(column + 1, Cell::default());
        }
        row[column] = cell;
    }

    pub fn add_row(&mut self, at: usize) {
        let columns = self.columns().max(1);
        self.rows.insert(at.min(self.rows.len()), vec![Cell::default(); columns]);
    }

    pub fn remove_row(&mut self, at: usize) {
        if at < self.rows.len() {
            self.rows.remove(at);
        }
    }

    pub fn add_column(&mut self, at: usize) {
        for row in self.rows.iter_mut().filter(|row| row.len() >= at) {
            row.insert(at, Cell::default());
        }
    }

    pub fn remove_column(&mut self, at: usize) {
        for row in self.rows.iter_mut().filter(|row| row.len() > at) {
            row.remove(at);
        }
    }
}

/// "A", "B" and after "Z" "AA".
pub fn column_name(mut column: usize) -> String {
    let mut name = Vec::new();
    loop {
        name.push(b'A' + (column % 26) as u8);
        match (column / 26).checked_sub(1) {
            Some(rest) => column = rest,
            None => break,
        }
    }
    name.reverse();
    String::from_utf8(name).unwrap_or_default()
}

/// What stands between the fields, as most lines have it.
pub fn divider(text: &str, tabs: bool) -> char {
    let count = |divider: char| {
        let rows = read(text.split_inclusive('\n').take(SAMPLE).collect::<String>().as_str(), divider);
        // With the wrong one, a field in quotes is torn apart.
        let whole = rows.iter().filter(|row| !row.iter().any(|cell| cell.text.starts_with('"')));
        let mut numbers: Vec<_> = whole.map(Vec::len).filter(|number| *number > 1).collect();
        numbers.sort_unstable();
        // The number that most lines agree on.
        let most = numbers.chunk_by(|one, other| one == other).map(|same| (same.len(), same[0])).max();
        most.unwrap_or((0, 0))
    };
    let start = if tabs { '\t' } else { ',' };
    let mut best = (start, count(start));
    for other in [',', ';', '\t', '|'] {
        let found = count(other);
        if found > best.1 {
            best = (other, found);
        }
    }
    best.0
}

/// Reads a plain table. Lines end with a line feed.
pub fn read(text: &str, divider: char) -> Vec<Vec<Cell>> {
    let mut rows = vec![Vec::new()];
    let mut rest = text;
    loop {
        // A field in quotes may hold dividers, line ends, and quotes written twice.
        let quoted = rest.strip_prefix('"').and_then(|inner| {
            let mut from = 0;
            loop {
                let end = from + inner[from..].find('"')?;
                if inner[end + 1..].starts_with('"') {
                    from = end + 2;
                } else {
                    let after = &inner[end + 1..];
                    return after.chars().next().is_none_or(|next| next == divider || next == '\n').then_some((end, after));
                }
            }
        });
        let (cell, after) = match quoted {
            Some((end, after)) => {
                let raw = &rest[..end + 2];
                let text = rest[1..=end].replace("\"\"", "\"");
                let raw = (written(&text, divider) != raw).then(|| raw.into());
                (Cell { text, raw }, after)
            }
            None => {
                let end = rest.find([divider, '\n']).unwrap_or(rest.len());
                let text = &rest[..end];
                let raw = (written(text, divider) != text).then(|| text.into());
                (Cell { text: text.to_string(), raw }, &rest[end..])
            }
        };
        let row = rows.last_mut().expect("There is always one.");
        row.push(cell);
        let mut letters = after.chars();
        match letters.next() {
            Some('\n') => {
                rest = letters.as_str();
                if rest.is_empty() {
                    return rows;
                }
                rows.push(Vec::new());
            }
            Some(_) => rest = letters.as_str(),
            None => {
                // An empty file has no rows.
                if text.is_empty() {
                    rows.clear();
                }
                return rows;
            }
        }
    }
}

fn written(text: &str, divider: char) -> String {
    let plain = !text.contains([divider, '"', '\n', '\r']) && text.trim() == text;
    if plain { text.to_string() } else { format!("\"{}\"", text.replace('"', "\"\"")) }
}

/// The text of a plain table. Fields that were not changed stand in it as they did before.
pub fn write(rows: &[Vec<Cell>], divider: char, ends: bool) -> String {
    let mut text = String::new();
    for (number, row) in rows.iter().enumerate() {
        if number > 0 {
            text.push('\n');
        }
        for (column, cell) in row.iter().enumerate() {
            if column > 0 {
                text.push(divider);
            }
            match &cell.raw {
                Some(raw) => text.push_str(raw),
                None => text.push_str(&written(&cell.text, divider)),
            }
        }
    }
    if ends && !rows.is_empty() {
        text.push('\n');
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(rows: &[Vec<Cell>]) -> Vec<Vec<&str>> {
        rows.iter().map(|row| row.iter().map(|cell| cell.text.as_str()).collect()).collect()
    }

    #[test]
    fn a_plain_table_is_written_as_it_was() {
        for text in [
            "a,b\n1,2\n",
            "\"a\",b\n\"x, \"\"y\"\"\", z \n,\n",
            "\"two\nlines\",end",
            "half \"quoted\" field,\"open\nnext,2\n",
            "\"odd\"x,1\n",
            "a\n\nb\n",
        ] {
            assert_eq!(write(&read(text, ','), ',', text.ends_with('\n')), text);
        }
        assert_eq!(texts(&read("\"x, \"\"y\"\"\", z \n\"two\nlines\"", ',')), [vec!["x, \"y\"", " z "], vec!["two\nlines"]]);
        assert!(read("", ',').is_empty());
    }

    #[test]
    fn a_changed_field_gets_quotes_where_it_needs_them() {
        let mut table = Table { name: String::new(), rows: read("a;b\n\"c\";d\n", ';') };
        table.put(1, 0, Cell::new("x;y"));
        table.put(2, 2, Cell::new("say \"hi\""));
        assert_eq!(write(&table.rows, ';', true), "a;b\n\"x;y\";d\n;;\"say \"\"hi\"\"\"\n");
    }

    #[test]
    fn rows_and_columns_come_and_go() {
        let mut table = Table { name: String::new(), rows: read("a,b\nc,d", ',') };
        table.add_column(1);
        table.add_row(1);
        assert_eq!(texts(&table.rows), [vec!["a", "", "b"], vec!["", "", ""], vec!["c", "", "d"]]);
        table.remove_column(0);
        table.remove_row(0);
        table.remove_row(9);
        assert_eq!((texts(&table.rows), table.columns()), (vec![vec!["", ""], vec!["", "d"]], 2));
    }

    #[test]
    fn the_divider_is_found() {
        for (text, tabs, found) in [
            ("a,b\n1,2\n", false, ','),
            ("a;b\n1,5;2\n2,5;3\n", false, ';'),
            ("a\tb\n1\t2\n", false, '\t'),
            ("just words\nand more\n", false, ','),
            ("just words\n", true, '\t'),
            ("\"a;b;c\",x\n\"d;e;f\",y\n", false, ','),
        ] {
            assert_eq!(divider(text, tabs), found, "{text}");
        }
    }

    #[test]
    fn columns_have_letters() {
        assert_eq!([0, 25, 26, 51, 52, 701, 702].map(column_name), ["A", "Z", "AA", "AZ", "BA", "ZZ", "AAA"]);
    }
}
