//! Formulas as they are written by hand: fractions, raised exponents, roots and matrices.

use super::expr::{joins, needs_brackets, sign_of, Expr};

/// A piece of a formula. Places are counted from its left end and from the height of a minus sign.
#[derive(Clone, Debug, PartialEq)]
pub enum Piece {
    /// A text whose middle is at `y`, and how large it is.
    Text { x: f64, y: f64, size: f64, text: String },
    /// A filled rectangle: fraction bars, lines over roots, the sides of a matrix.
    Bar { x: f64, y: f64, wide: f64, high: f64 },
    /// A stroke that is not upright, such as those of a root.
    Stroke { x: f64, y: f64, to: (f64, f64), thick: f64 },
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Drawn {
    pub wide: f64,
    /// How far it reaches above and below its middle.
    pub up: f64,
    pub down: f64,
    pub pieces: Vec<Piece>,
}

/// How wide a text of a size is.
pub type Measure<'a> = dyn Fn(&str, f64) -> f64 + 'a;

/// The height of a line of text, in its size.
const LINE: f64 = 1.5;
const SMALLER: f64 = 0.72;
const SMALLEST: f64 = 8.0;

impl Drawn {
    fn moved(mut self, by_x: f64, by_y: f64) -> Self {
        for piece in &mut self.pieces {
            let (Piece::Text { x, y, .. } | Piece::Bar { x, y, .. } | Piece::Stroke { x, y, .. }) = piece;
            *x += by_x;
            *y += by_y;
            if let Piece::Stroke { to, .. } = piece {
                *to = (to.0 + by_x, to.1 + by_y);
            }
        }
        self.up -= by_y;
        self.down += by_y;
        self
    }

    /// Puts another one to the right of it.
    fn then(mut self, next: Drawn) -> Self {
        let next_wide = next.wide;
        let next = next.moved(self.wide, 0.0);
        self.up = self.up.max(next.up);
        self.down = self.down.max(next.down);
        self.wide += next_wide;
        self.pieces.extend(next.pieces);
        self
    }

    pub fn high(&self) -> f64 {
        self.up + self.down
    }
}

struct Writer<'a> {
    measure: &'a Measure<'a>,
}

impl Writer<'_> {
    fn text(&self, text: &str, size: f64) -> Drawn {
        let piece = Piece::Text { x: 0.0, y: 0.0, size, text: text.to_string() };
        Drawn { wide: (self.measure)(text, size), up: size * LINE / 2.0, down: size * LINE / 2.0, pieces: vec![piece] }
    }

    fn row(&self, parts: Vec<Drawn>) -> Drawn {
        parts.into_iter().fold(Drawn::default(), Drawn::then)
    }

    fn in_brackets(&self, inner: Drawn, size: f64) -> Drawn {
        // Signs that are larger than the text go around what is taller than it, and stay beside its middle.
        let tall = (inner.high() / (size * LINE)).clamp(1.0, 2.6);
        let middle = (inner.down - inner.up) / 2.0;
        let around = |sign: &str| {
            let mut drawn = self.text(sign, size * tall).moved(0.0, middle);
            (drawn.up, drawn.down) = (drawn.up.min(inner.up), drawn.down.min(inner.down));
            drawn
        };
        let (left, right) = (around("("), around(")"));
        self.row(vec![left, inner, right])
    }

    fn part(&self, parent: &str, place: usize, part: &Expr, size: f64) -> Drawn {
        let drawn = self.write(part, size);
        if needs_brackets(parent, place, part) { self.in_brackets(drawn, size) } else { drawn }
    }

    fn listed(&self, parts: &[Expr], size: f64) -> Drawn {
        let mut row = Vec::new();
        for (place, part) in parts.iter().enumerate() {
            if place > 0 {
                row.push(self.text(", ", size));
            }
            row.push(self.write(part, size));
        }
        self.row(row)
    }

    fn fraction(&self, above: &Expr, below: &Expr, size: f64) -> Drawn {
        // Fractions in fractions get smaller, but stay readable.
        let small = (size * 0.9).max(SMALLEST);
        let (above, below) = (self.write(above, small), self.write(below, small));
        let (pad, bar) = (size * 0.18, (size * 0.07).max(1.0));
        let wide = above.wide.max(below.wide) + 2.0 * pad;
        let gap = size * 0.02;
        let up = above.high() + gap;
        let down = below.high() + gap;
        let above_at = ((wide - above.wide) / 2.0, -(above.down + gap));
        let below_at = ((wide - below.wide) / 2.0, below.up + gap);
        let mut pieces = vec![Piece::Bar { x: 0.0, y: -bar / 2.0, wide, high: bar }];
        pieces.extend(above.moved(above_at.0, above_at.1).pieces);
        pieces.extend(below.moved(below_at.0, below_at.1).pieces);
        let edge = size * 0.12;
        Drawn { wide: wide + 2.0 * edge, up, down, pieces }.shifted(edge)
    }

    fn raised(&self, base: Drawn, exponent: &Expr, size: f64) -> Drawn {
        let small = (size * SMALLER).max(SMALLEST);
        let exponent = self.write(exponent, small);
        // Its lower edge lies a little above the middle of a plain base, or at the top of a tall one.
        let lift = base.up - size * LINE / 2.0 + size * 0.04;
        let y = -(lift + exponent.down);
        base.then(exponent.moved(0.0, y))
    }

    fn root(&self, inner: &Expr, count: Option<&Expr>, size: f64) -> Drawn {
        let inner = self.write(inner, size);
        let bar = (size * 0.07).max(1.0);
        let (up, down) = (inner.up, inner.down);
        let high = up + down;
        // The sign is made of strokes, so that it fits every height.
        let (hook, lean) = (size * 0.3, size * 0.26);
        let (foot, shoulder) = (down - size * 0.1, down - (high * 0.42).min(size * 0.75));
        let mut pieces = vec![
            Piece::Stroke { x: 0.0, y: shoulder + size * 0.1, to: (hook * 0.45, shoulder), thick: bar },
            Piece::Stroke { x: hook * 0.45, y: shoulder, to: (hook, foot), thick: bar * 1.7 },
            Piece::Stroke { x: hook, y: foot, to: (hook + lean, -up), thick: bar },
            Piece::Bar { x: hook + lean, y: -up, wide: inner.wide + size * 0.24, high: bar },
        ];
        let start = hook + lean + bar + size * 0.1;
        let wide = start + inner.wide + size * 0.16;
        pieces.extend(inner.moved(start, 0.0).pieces);
        let root = Drawn { wide, up: up + bar, down, pieces };
        match count {
            None => root.shifted(size * 0.06),
            Some(count) => {
                let count = self.write(count, (size * 0.6).max(SMALLEST));
                let lift = -(count.down - down + high * 0.42 + size * 0.1);
                let wide = (count.wide - hook).max(0.0);
                let root = root.shifted(wide);
                let mut drawn = Drawn { wide: root.wide, up: root.up.max(count.up - lift), ..root };
                drawn.pieces.extend(count.moved(0.0, lift).pieces);
                drawn
            }
        }
    }

    fn matrix(&self, rows: &[&[Expr]], size: f64) -> Drawn {
        let cells: Vec<Vec<Drawn>> = rows.iter().map(|row| row.iter().map(|cell| self.write(cell, size)).collect()).collect();
        let columns = cells[0].len();
        let widths: Vec<f64> = (0..columns).map(|column| cells.iter().map(|row| row[column].wide).fold(0.0, f64::max)).collect();
        let (gap, edge) = (size * 0.9, size * 0.5);
        let high: f64 = cells.iter().map(|row| row_height(row)).sum::<f64>() + size * 0.2 * (rows.len() - 1) as f64;
        let wide = widths.iter().sum::<f64>() + gap * (columns - 1) as f64 + 2.0 * edge;
        let bar = (size * 0.08).max(1.0);
        let mut pieces = Vec::new();
        for (x, lip) in [(size * 0.1, size * 0.1), (wide - size * 0.1 - bar, wide - size * 0.3)] {
            pieces.push(Piece::Bar { x, y: -high / 2.0, wide: bar, high });
            pieces.push(Piece::Bar { x: lip, y: -high / 2.0, wide: size * 0.2, high: bar });
            pieces.push(Piece::Bar { x: lip, y: high / 2.0 - bar, wide: size * 0.2, high: bar });
        }
        let mut top = -high / 2.0;
        for row in cells {
            let up = row.iter().map(|cell| cell.up).fold(0.0, f64::max);
            let tall = row_height(&row);
            let mut x = edge;
            for (cell, width) in row.into_iter().zip(&widths) {
                let at = x + (width - cell.wide) / 2.0;
                pieces.extend(cell.moved(at, top + up).pieces);
                x += width + gap;
            }
            top += tall + size * 0.2;
        }
        Drawn { wide, up: high / 2.0, down: high / 2.0, pieces }
    }

    /// A large sign with what stands below and above it.
    fn with_limits(&self, sign: &str, below: Option<Drawn>, above: Option<Drawn>, size: f64) -> Drawn {
        let sign = self.text(sign, size * 1.5);
        let wide = [Some(&sign), below.as_ref(), above.as_ref()].into_iter().flatten().map(|part| part.wide).fold(0.0, f64::max);
        let middle = |part: &Drawn| (wide - part.wide) / 2.0;
        let (mut up, mut down) = (size * 0.85, size * 0.85);
        let mut pieces = Vec::new();
        if let Some(below) = below {
            let (at, high, place) = (down + below.up, below.high(), middle(&below));
            pieces.extend(below.moved(place, at).pieces);
            down += high;
        }
        if let Some(above) = above {
            let (at, high, place) = (-(up + above.down), above.high(), middle(&above));
            pieces.extend(above.moved(place, at).pieces);
            up += high;
        }
        let place = middle(&sign);
        pieces.extend(sign.moved(place, 0.0).pieces);
        Drawn { wide: wide + size * 0.15, up, down, pieces }
    }

    fn write(&self, expr: &Expr, size: f64) -> Drawn {
        let small = (size * SMALLER).max(SMALLEST);
        match expr {
            Expr::Number(text) => match text.split_once('E') {
                Some((number, exponent)) => {
                    let ten = self.text(&format!("{}·10", number.replace('-', "−")), size);
                    self.raised(ten, &Expr::Number(exponent.to_string()), size)
                }
                None => self.text(&text.replace('-', "−"), size),
            },
            Expr::Name(text) | Expr::Text(text) => self.text(text, size),
            Expr::List(parts) => match expr.rows() {
                Some(rows) => self.matrix(&rows, size),
                None => self.row(vec![self.text("{", size), self.listed(parts, size), self.text("}", size)]),
            },
            Expr::Call(name, parts) => self.call(name, parts, size, small),
        }
    }

    fn call(&self, name: &str, parts: &[Expr], size: f64, small: f64) -> Drawn {
        match (name, parts) {
            ("/", [above, below]) => self.fraction(above, below, size),
            ("^", [base, exponent]) => self.raised(self.part(name, 0, base, size), exponent, size),
            ("sqrt", [inner]) => self.root(inner, None, size),
            ("root", [inner, count]) => self.root(inner, Some(count), size),
            ("neg", [inner]) => self.text("−", size).then(self.part(name, 0, inner, size)),
            ("not", [inner]) => self.text("not ", size).then(self.part(name, 0, inner, size)),
            ("!" | "°", [inner]) => self.part(name, 0, inner, size).then(self.text(name, size)),
            ("abs", [inner]) => {
                let inner = self.write(inner, size);
                let (up, down, high) = (inner.up, inner.down, inner.high());
                let side = |_: ()| Drawn {
                    wide: size * 0.34,
                    up,
                    down,
                    pieces: vec![Piece::Bar { x: size * 0.14, y: -up + high * 0.06, wide: (size * 0.08).max(1.0), high: high * 0.88 }],
                };
                self.row(vec![side(()), inner, side(())])
            }
            ("store", [value, target]) => self.row(vec![self.write(value, size), self.text(" → ", size), self.write(target, size)]),
            ("point", _) => self.in_brackets(self.listed(parts, size), size),
            ("integrate", [inner, x]) => self.integral(None, inner, x, size),
            ("integrate" | "nint", [inner, x, from, to]) => {
                self.integral(Some((self.write(from, small), self.write(to, small))), inner, x, size)
            }
            ("sum" | "product", [inner, n, from, to]) => {
                let sign = if name == "sum" { "Σ" } else { "Π" };
                let below = self.row(vec![self.write(n, small), self.text("=", small), self.write(from, small)]);
                let inner = self.part("*", 1, inner, size);
                self.with_limits(sign, Some(below), Some(self.write(to, small)), size).then(inner)
            }
            ("limit", [inner, x, to, ..]) => {
                let below = self.row(vec![self.write(x, small), self.text("→", small), self.write(to, small)]);
                let word = self.text("lim", size);
                let wide = word.wide.max(below.wide);
                let (word_at, below_at) = ((wide - word.wide) / 2.0, (wide - below.wide) / 2.0);
                let (up, down) = (word.up, word.down + below.high() * 0.8);
                let lower = word.down * 0.8 + below.up * 0.8;
                let mut pieces = word.moved(word_at, 0.0).pieces;
                pieces.extend(below.moved(below_at, lower).pieces);
                Drawn { wide: wide + size * 0.25, up, down, pieces }.then(self.part("*", 1, inner, size))
            }
            ("diff", [inner, x, times @ ..]) if times.len() <= 1 => {
                let d = |x: Option<&Expr>| {
                    let plain = match x {
                        Some(x) => self.text("d", size * 0.9).then(self.write(x, size * 0.9)),
                        None => self.text("d", size * 0.9),
                    };
                    match times.first() {
                        Some(times) => self.raised(plain, times, size * 0.9),
                        None => plain,
                    }
                };
                let (above, below) = (d(None), d(Some(x)));
                let (pad, bar) = (size * 0.14, (size * 0.07).max(1.0));
                let wide = above.wide.max(below.wide) + 2.0 * pad;
                let (up, down) = (above.high(), below.high());
                let (above_x, below_x, above_y, below_y) =
                    ((wide - above.wide) / 2.0, (wide - below.wide) / 2.0, -above.down, below.up);
                let mut pieces = vec![Piece::Bar { x: 0.0, y: -bar / 2.0, wide, high: bar }];
                pieces.extend(above.moved(above_x, above_y).pieces);
                pieces.extend(below.moved(below_x, below_y).pieces);
                let inner = self.in_brackets(self.write(inner, size), size);
                Drawn { wide: wide + size * 0.1, up, down, pieces }.then(inner)
            }
            ("log", [inner, base]) => {
                let base = self.write(base, small);
                let lower = base.up * 0.6 + size * 0.1;
                self.row(vec![self.text("log", size), base.moved(0.0, lower), self.in_brackets(self.write(inner, size), size)])
            }
            ("*", [left, right]) if joins(left, right) => self.part(name, 0, left, size).then(self.part(name, 1, right, size)),
            (_, [left, right]) if sign_of(name).is_some() => {
                let sign = match name {
                    "*" => "·".to_string(),
                    "and" | "or" | "|" | "^" => sign_of(name).unwrap_or_default().to_string(),
                    _ => format!(" {} ", sign_of(name).unwrap_or_default()),
                };
                // (a+b)/c needs no brackets where a bar says the same.
                self.row(vec![self.part(name, 0, left, size), self.text(&sign, size), self.part(name, 1, right, size)])
            }
            _ => self.text(name, size).then(self.in_brackets(self.listed(parts, size), size)),
        }
    }

    fn integral(&self, limits: Option<(Drawn, Drawn)>, inner: &Expr, x: &Expr, size: f64) -> Drawn {
        let inner = self.part("*", 0, inner, size);
        let tall = (inner.high() / (size * LINE)).clamp(1.3, 2.4);
        let mut sign = self.text("∫", size * tall);
        let (up, down) = (size * LINE * tall / 2.0, size * LINE * tall / 2.0);
        (sign.up, sign.down) = (up * 0.8, down * 0.8);
        if let Some((from, to)) = limits {
            let wide = from.wide.max(to.wide);
            let start = sign.wide;
            sign.up = sign.up.max(up * 0.62 + to.up);
            sign.down = sign.down.max(down * 0.62 + from.down);
            sign.pieces.extend(to.moved(start, -up * 0.62).pieces);
            sign.pieces.extend(from.moved(start - size * 0.1, down * 0.62).pieces);
            sign.wide += wide + size * 0.15;
        }
        self.row(vec![sign, inner, self.text(" d", size), self.write(x, size)])
    }
}

impl Drawn {
    fn shifted(self, by: f64) -> Self {
        let wide = self.wide;
        let mut moved = self.moved(by, 0.0);
        moved.wide = wide + by;
        moved
    }
}

fn row_height(row: &[Drawn]) -> f64 {
    row.iter().map(|cell| cell.up).fold(0.0, f64::max) + row.iter().map(|cell| cell.down).fold(0.0, f64::max)
}

/// Takes a formula apart where a line may end: after the signs of its outermost sum, list or choice.
fn breaks(expr: &Expr, found: &mut Vec<(String, Expr)>) {
    match expr {
        Expr::Call(name, parts) if parts.len() == 2 && matches!(name.as_str(), "+" | "-" | "or" | "and" | "=") => {
            let clear = |place: usize| !needs_brackets(name, place, &parts[place]);
            if clear(0) {
                breaks(&parts[0], found);
            } else {
                found.push((String::new(), parts[0].clone()));
            }
            let sign = format!(" {} ", sign_of(name).unwrap_or_default().trim());
            let begin = found.len();
            if clear(1) && name != "-" {
                breaks(&parts[1], found);
            } else {
                found.push((String::new(), parts[1].clone()));
            }
            found[begin].0 = sign + &found[begin].0;
        }
        other => found.push((String::new(), other.clone())),
    }
}

/// Writes a formula into lines of a width. One that cannot be broken gets smaller instead.
pub fn lines(expr: &Expr, size: f64, wide: f64, measure: &Measure) -> Vec<Drawn> {
    let writer = Writer { measure };
    let whole = writer.write(expr, size);
    if whole.wide <= wide {
        return vec![whole];
    }
    // Long numbers go on in the next line.
    if let Expr::Number(text) | Expr::Text(text) = expr {
        let letters: Vec<char> = text.replace('-', "−").chars().collect();
        let fits = ((letters.len() as f64 * wide / whole.wide) as usize).saturating_sub(1).max(1);
        return letters.chunks(fits).map(|part| writer.text(&part.iter().collect::<String>(), size)).collect();
    }
    let mut parts = Vec::new();
    match expr {
        Expr::List(items) if expr.rows().is_none() => {
            for (place, item) in items.iter().enumerate() {
                parts.push((if place == 0 { "{" } else { ", " }.to_string(), item.clone()));
            }
        }
        _ => breaks(expr, &mut parts),
    }
    let closes = matches!(expr, Expr::List(_)) && parts.len() > 1;
    if parts.len() > 1 {
        let mut found: Vec<Drawn> = Vec::new();
        let last = parts.len() - 1;
        for (place, (sign, part)) in parts.into_iter().enumerate() {
            let drawn = writer.write(&part, size);
            // Inside a sum, only what bound less than it had brackets, and these are kept whole.
            let weak = matches!(&part, Expr::Call(name, _) if matches!(name.as_str(), "+" | "-")) && sign.trim() == "−";
            let drawn = if weak { writer.in_brackets(drawn, size) } else { drawn };
            let mut piece = writer.text(&sign, size);
            if sign.is_empty() {
                piece = Drawn::default();
            }
            piece = piece.then(drawn);
            if closes && place == last {
                piece = piece.then(writer.text("}", size));
            }
            match found.last_mut() {
                Some(line) if line.wide + piece.wide <= wide => *line = std::mem::take(line).then(piece),
                _ => found.push(shrunk(piece, wide)),
            }
        }
        return found;
    }
    vec![shrunk(whole, wide)]
}

/// Makes what is too wide smaller, as far as it can still be read.
fn shrunk(mut drawn: Drawn, wide: f64) -> Drawn {
    let by = (wide / drawn.wide).clamp(0.45, 1.0);
    for piece in &mut drawn.pieces {
        match piece {
            Piece::Text { x, y, size, .. } => {
                *x *= by;
                *y *= by;
                *size *= by;
            }
            Piece::Bar { x, y, wide, high } => {
                *x *= by;
                *y *= by;
                *wide *= by;
                *high = (*high * by).max(1.0);
            }
            Piece::Stroke { x, y, to, thick } => {
                *x *= by;
                *y *= by;
                *to = (to.0 * by, to.1 * by);
                *thick = (*thick * by).max(1.0);
            }
        }
    }
    Drawn { wide: drawn.wide * by, up: drawn.up * by, down: drawn.down * by, pieces: drawn.pieces }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::abacus::expr::parse;

    fn measure(text: &str, size: f64) -> f64 {
        text.chars().count() as f64 * size * 0.5
    }

    fn drawn(text: &str, wide: f64) -> Vec<Drawn> {
        lines(&parse(text, &|_: &str| false).unwrap(), 20.0, wide, &measure)
    }

    fn texts(drawn: &Drawn) -> Vec<&str> {
        drawn
            .pieces
            .iter()
            .filter_map(|piece| match piece {
                Piece::Text { text, .. } => Some(text.trim()),
                Piece::Bar { .. } | Piece::Stroke { .. } => None,
            })
            .collect()
    }

    #[test]
    fn a_fraction_has_one_part_above_the_other() {
        let drawn = drawn("(a+b)/c", 500.0).remove(0);
        // The bar says what the brackets said.
        assert_eq!(texts(&drawn), ["a", "+", "b", "c"]);
        let y = |wanted: &str| {
            drawn.pieces.iter().find_map(|piece| match piece {
                Piece::Text { y, text, .. } if text == wanted => Some(*y),
                _ => None,
            })
        };
        assert!(y("a").unwrap() < 0.0 && y("c").unwrap() > 0.0);
        assert!(drawn.high() > 50.0);
    }

    #[test]
    fn everything_stays_inside_its_size() {
        for text in [
            "x^2^3", "√(a/b)+root(x,3)", "[1,2/3;√(5),x^2]", "∫(x^2/2,x,0,1)", "Σ(1/n^2,n,1,∞)", "limit(sin(x)/x,x,0)",
            "diff(x^2,x,2)", "abs(x/2)^3", "log(8,2)", "-(a+b)!", "6.02E23*x", "{1,2,3}", "(1,2)", "3→a", "when(x>0,1,2)", "((((2^2)^2)^2)^2)^2",
        ] {
            let drawn = drawn(text, 5000.0).remove(0);
            for piece in &drawn.pieces {
                let (left, right, top, bottom) = match piece {
                    Piece::Text { x, y, size, text } => {
                        // The signs themselves are lower than their line.
                        (*x, x + measure(text, *size), y - size * 0.45, y + size * 0.45)
                    }
                    Piece::Bar { x, y, wide, high } => (*x, x + wide, *y, y + high),
                    Piece::Stroke { x, y, to, .. } => (x.min(to.0), x.max(to.0), y.min(to.1), y.max(to.1)),
                };
                assert!(left >= -3.0 && right <= drawn.wide + 3.0, "{text}: {piece:?} of {}", drawn.wide);
                assert!(top >= -drawn.up - 4.0 && bottom <= drawn.down + 4.0, "{text}: {piece:?} {} {}", drawn.up, drawn.down);
            }
        }
    }

    #[test]
    fn long_results_go_on_in_the_next_line() {
        let found = drawn("x^5+4x^4+3x^3+2x^2+x+1", 200.0);
        assert!(found.len() > 1 && found.iter().all(|line| line.wide <= 200.0));
        assert!(texts(&found[1])[0].starts_with('+'));
        let digits = drawn(&"7".repeat(100), 200.0);
        assert_eq!(digits.iter().map(|line| texts(line)[0].len()).sum::<usize>(), 100);
        let list = drawn("{100,200,300,400,500,600,700}", 150.0);
        assert!(list.len() > 1 && texts(list.last().unwrap()).last() == Some(&"}"));
        // What cannot be broken gets smaller.
        let fraction = drawn("(a+b+c+d+e+f+g+h)/(x+1)", 150.0);
        assert!(fraction.len() == 1 && fraction[0].wide <= 150.1);
        assert_eq!(texts(&drawn("aaaaaaaaaaaa-(bbbbbbbbb+ccccccccc)", 200.0)[1]), ["−", "(", "bbbbbbbbb", "+", "ccccccccc", ")"]);
    }
}
