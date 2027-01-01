//! What can be drawn: curves of every kind, the points that matter on them, and surfaces.

use super::eval::{integral, slope, Angle, Formula, Memory};
use super::expr::{name, parse, Expr};

/// The colours of the curves, as red, green and blue.
pub const COLORS: [[u8; 3]; 6] =
    [[212, 154, 66], [110, 164, 214], [132, 190, 130], [214, 120, 104], [178, 146, 214], [214, 206, 150]];
/// Crossings and the like, for all curves together.
const MOST_MARKS: usize = 60;
const LOOKS: usize = 900;
/// The sides of a surface.
pub const MESH: usize = 44;

#[derive(Debug)]
pub enum Kind {
    /// y from x
    Curve(Formula),
    /// r from θ
    Polar(Formula),
    /// x and y from t
    Path(Formula, Formula),
    /// A value for every whole n
    Steps { formula: Formula, back: usize, begin: i64, first: Vec<f64> },
    /// y' from x and y, and points that solutions go through
    Flow(Formula, Vec<(f64, f64)>),
    /// Where something in x and y is 0, or below it
    Region { formula: Formula, filled: bool, edge: bool },
    Points(Vec<(f64, f64)>),
    /// z from x and y
    Surface(Formula),
}

impl Kind {
    pub fn is_surface(&self) -> bool {
        matches!(self, Self::Surface(_))
    }
}

/// Which names stand for functions while a plot is read.
fn is_known(memory: &Memory, text: &str) -> bool {
    text == "u" || memory.functions.contains_key(text)
}

/// Reads a line of the graph page.
pub fn read(text: &str, memory: &Memory, angle: Angle) -> Result<Kind, String> {
    // In g(x)=x^2 the name is new.
    let begin = text.split_once('(').filter(|(_, rest)| rest.split_once(')').is_some_and(|(_, rest)| rest.trim_start().starts_with('=')));
    let begin = begin.map_or("", |(name, _)| name.trim());
    let known = |name: &str| is_known(memory, name) || name == begin && name != "y";
    // y'=x, y(0)=1 is a list without brackets.
    let first = parse(text, &known);
    let expr = match parse(&format!("({text})"), &|name: &str| known(name) || name == "y") {
        Ok(expr @ Expr::Call(..)) if matches!(&expr, Expr::Call(name, parts) if name == "point" && is_relation(&parts[0]).is_some()) => expr,
        _ => first?,
    };
    let build = |expr: &Expr, names: &[&str]| match names {
        // Curves run through their angles in radians, and formulas in degrees want them so.
        [way @ ("θ" | "t")] if angle == Angle::Degree => {
            let turned = Expr::Call("*".into(), vec![name(way), Expr::Number(1f64.to_degrees().to_string())]);
            Formula::new(&expr.with_names(&[(way.to_string(), turned)]), names, memory, angle)
        }
        _ => Formula::new(expr, names, memory, angle),
    };
    if let Expr::Call(call, parts) = &expr {
        if let ("point", [main, conditions @ ..]) = (call.as_str(), parts.as_slice()) {
            return match is_relation(main) {
                Some(("=", left, right)) => read_with_conditions(left, right, conditions, memory, angle),
                _ if parts.len() == 2 => {
                    // A lone point is a path that stands still.
                    Ok(Kind::Path(build(main, &["t"])?, build(&conditions[0], &["t"])?))
                }
                _ => Err("A curve has two parts, x and y.".to_string()),
            };
        }
    }
    if let Expr::List(points) = &expr {
        let points: Result<Vec<_>, String> = points.iter().map(|point| read_point(point, memory, angle)).collect();
        return points.map(Kind::Points);
    }
    let Some((sign, left, right)) = is_relation(&expr) else {
        let has = |wanted: &str| expr.has(wanted);
        return match () {
            _ if has("θ") => build(&expr, &["θ"]).map(Kind::Polar),
            _ if has("x") && has("y") => build(&expr, &["x", "y"]).map(Kind::Surface),
            _ if has("n") && !has("x") && !memory.values.contains_key("n") => {
                Ok(Kind::Steps { formula: build(&expr, &["n"])?, back: 0, begin: 0, first: Vec::new() })
            }
            _ => build(&expr, &["x"]).map(Kind::Curve),
        };
    };
    if sign == "=" {
        if let Expr::Name(left) = left {
            match left.as_str() {
                "y" if !right.has("y") => return build(right, &["x"]).map(Kind::Curve),
                "r" => return build(right, &["θ"]).map(Kind::Polar),
                "z" => return build(right, &["x", "y"]).map(Kind::Surface),
                "y'" => return read_with_conditions(&name("y'"), right, &[], memory, angle),
                _ => {}
            }
        }
        if let Expr::Call(call, parts) = left {
            if call == "u" {
                return read_with_conditions(left, right, &[], memory, angle);
            }
            // f(x)=x^2, as it stands in books.
            if let ([Expr::Name(x)], None) = (parts.as_slice(), super::catalog::find(call)) {
                return build(right, &[x]).map(Kind::Curve);
            }
        }
    }
    let (low, high) = if matches!(sign, ">" | ">=") { (right, left) } else { (left, right) };
    let formula = build(&Expr::Call("-".into(), vec![low.clone(), high.clone()]), &["x", "y"])?;
    if sign == "!=" {
        return Err("≠ cannot be drawn.".to_string());
    }
    Ok(Kind::Region { formula, filled: sign != "=", edge: matches!(sign, "=" | "<=" | ">=") })
}

fn is_relation(expr: &Expr) -> Option<(&str, &Expr, &Expr)> {
    match expr {
        Expr::Call(sign, parts) if matches!(sign.as_str(), "=" | "!=" | "<" | "<=" | ">" | ">=") => {
            Some((sign, parts.first()?, parts.get(1)?))
        }
        _ => None,
    }
}

fn number(expr: &Expr, memory: &Memory, angle: Angle) -> Result<f64, String> {
    let value = Formula::new(expr, &[], memory, angle)?.at(&[]);
    if value.is_finite() { Ok(value) } else { Err(format!("{expr} has no value.")) }
}

fn read_point(point: &Expr, memory: &Memory, angle: Angle) -> Result<(f64, f64), String> {
    match point {
        Expr::Call(call, parts) if call == "point" && parts.len() == 2 => {
            Ok((number(&parts[0], memory, angle)?, number(&parts[1], memory, angle)?))
        }
        _ => Err("Points are written as {(1,2),(3,4)}.".to_string()),
    }
}

/// A rule from one step to the next, or a differential equation, and where they begin.
fn read_with_conditions(left: &Expr, right: &Expr, conditions: &[Expr], memory: &Memory, angle: Angle) -> Result<Kind, String> {
    let given = |function: &str| -> Result<Vec<(f64, f64)>, String> {
        conditions
            .iter()
            .map(|condition| match is_relation(condition) {
                Some(("=", Expr::Call(call, parts), value)) if call == function && parts.len() == 1 => {
                    Ok((number(&parts[0], memory, angle)?, number(value, memory, angle)?))
                }
                _ => Err(format!("A beginning is written as {function}(0)=1.")),
            })
            .collect()
    };
    match left {
        Expr::Name(left) if left == "y'" => Ok(Kind::Flow(Formula::new(right, &["x", "y"], memory, angle)?, given("y")?)),
        Expr::Call(call, parts) if call == "u" && parts.as_slice() == [name("n")] => {
            let mut back = 0;
            let rule = step_names(right, &mut back)?;
            let names: Vec<String> = (0..=back).map(|step| if step == 0 { "n".to_string() } else { format!("u_{step}") }).collect();
            let names: Vec<&str> = names.iter().map(String::as_str).collect();
            let formula = Formula::new(&rule, &names, memory, angle)?;
            let mut first = given("u")?;
            first.sort_by(|a, b| a.0.total_cmp(&b.0));
            let begin = first.first().map_or(0.0, |(n, _)| *n);
            let in_order = first.iter().enumerate().all(|(place, (n, _))| *n == begin + place as f64 && n.fract() == 0.0);
            if first.len() < back || !in_order || begin.abs() > 1e6 {
                return Err(format!("This needs the first {back} values, such as u(0)=1."));
            }
            let first = first.into_iter().map(|(_, value)| value).collect();
            Ok(Kind::Steps { formula, back, begin: begin as i64, first })
        }
        _ => Err("This cannot be drawn.".to_string()),
    }
}

/// Puts names in the place of u(n-1), u(n-2) and so on.
fn step_names(expr: &Expr, back: &mut usize) -> Result<Expr, String> {
    match expr {
        Expr::Call(call, parts) if call == "u" => match parts.as_slice() {
            [Expr::Call(minus, of)] if minus == "-" && of.len() == 2 && of[0] == name("n") => {
                let step = match &of[1] {
                    Expr::Number(step) => step.parse::<usize>().ok().filter(|step| (1..=8).contains(step)),
                    _ => None,
                };
                let step = step.ok_or("A step goes back by a whole number up to 8.")?;
                *back = (*back).max(step);
                Ok(name(&format!("u_{step}")))
            }
            _ => Err("The values before are written as u(n-1), u(n-2) and so on.".to_string()),
        },
        Expr::Call(call, parts) => {
            let parts: Result<_, String> = parts.iter().map(|part| step_names(part, back)).collect();
            Ok(Expr::Call(call.clone(), parts?))
        }
        other => Ok(other.clone()),
    }
}

/// The values of a sequence, from its first n.
pub fn steps(formula: &Formula, back: usize, begin: i64, first: &[f64], to: i64) -> Vec<(f64, f64)> {
    let mut values: Vec<f64> = first.to_vec();
    let count = (to - begin + 1).clamp(0, 5000) as usize;
    while values.len() < count {
        let n = begin + values.len() as i64;
        let mut given = vec![n as f64];
        given.extend((1..=back).map(|step| values[values.len() - step]));
        values.push(formula.at(&given));
    }
    values.truncate(count);
    values.into_iter().enumerate().map(|(place, value)| ((begin + place as i64) as f64, value)).collect()
}

/// The part of the plane that is seen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Window {
    pub x: (f64, f64),
    pub y: (f64, f64),
}

impl Default for Window {
    fn default() -> Self {
        Self { x: (-10.0, 10.0), y: (-10.0, 10.0) }
    }
}

impl Window {
    pub fn wide(&self) -> f64 {
        self.x.1 - self.x.0
    }

    pub fn high(&self) -> f64 {
        self.y.1 - self.y.0
    }

    /// Makes both axes as long on a screen of this shape.
    pub fn squared(mut self, across: f64, down: f64) -> Self {
        let middle = (self.y.0 + self.y.1) / 2.0;
        let half = self.wide() * down / across / 2.0;
        self.y = (middle - half, middle + half);
        self
    }

    pub fn zoomed(mut self, by: f64, around: (f64, f64)) -> Self {
        let scale = |(from, to): (f64, f64), at: f64| (at + (from - at) * by, at + (to - at) * by);
        self.x = scale(self.x, around.0);
        self.y = scale(self.y, around.1);
        self
    }

    pub fn moved(mut self, x: f64, y: f64) -> Self {
        self.x = (self.x.0 + x, self.x.1 + x);
        self.y = (self.y.0 + y, self.y.1 + y);
        self
    }

    /// Whether numbers can still tell its points apart.
    pub fn is_sound(&self) -> bool {
        [self.x, self.y].iter().all(|(from, to)| {
            let (wide, far) = (to - from, from.abs().max(to.abs()));
            wide.is_finite() && wide > 1e-280 && wide < 1e280 && wide > far * 1e-12
        })
    }
}

/// A round distance between grid lines, of which about `count` fit.
pub fn grid(wide: f64, count: f64) -> f64 {
    let rough = wide / count;
    let ten = 10f64.powf(rough.log10().floor());
    let part = rough / ten;
    ten * if part < 1.5 { 1.0 } else if part < 3.5 { 2.0 } else if part < 7.5 { 5.0 } else { 10.0 }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum What {
    Zero,
    Highest,
    Lowest,
    Crossing,
    /// Where it meets the y axis
    Start,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mark {
    pub x: f64,
    pub y: f64,
    pub what: What,
    pub curve: usize,
}

impl Mark {
    pub fn name(&self) -> &'static str {
        match self.what {
            What::Zero => "Zero",
            What::Highest => "Maximum",
            What::Lowest => "Minimum",
            What::Crossing => "Crossing",
            What::Start => "At x = 0",
        }
    }
}

/// Where a function changes its sign, without the places where it only jumps.
fn changes(at: &dyn Fn(f64) -> f64, from: f64, to: f64) -> Vec<f64> {
    let mut found: Vec<f64> = Vec::new();
    let step = (to - from) / LOOKS as f64;
    let mut before = (from, at(from));
    for look in 1..=LOOKS {
        let x = from + step * look as f64;
        let now = (x, at(x));
        if before.1 == 0.0 {
            // A whole stretch of zeros is not a zero.
            if now.1 != 0.0 && found.last().is_none_or(|last| before.0 - last > step * 0.5) {
                found.push(before.0);
            }
        } else if before.1 * now.1 < 0.0 {
            let (mut low, mut high) = (before, now);
            for _ in 0..100 {
                let middle = (low.0 + high.0) / 2.0;
                let value = at(middle);
                if value == 0.0 {
                    (low, high) = ((middle, 0.0), (middle, 0.0));
                    break;
                }
                if value.is_nan() || middle <= low.0 || middle >= high.0 {
                    break;
                }
                if (value < 0.0) == (low.1 < 0.0) { low = (middle, value) } else { high = (middle, value) }
            }
            // At a pole the values grow while the sides come closer.
            if low.1.abs().max(high.1.abs()) <= before.1.abs().min(now.1.abs()) * 1e-3 + 1e-9 {
                found.push((low.0 + high.0) / 2.0);
            }
        }
        before = now;
    }
    found
}

/// 1.9999999998 is 2. What is so close to a round number was meant to be one.
fn rounded(x: f64, wide: f64) -> f64 {
    let unit = grid(wide, 10.0) / 1000.0;
    let round = (x / unit).round() * unit;
    if (round - x).abs() < wide * 1e-9 {
        // Without the errors of the multiplication.
        format!("{round:.10e}").parse().unwrap_or(round)
    } else {
        x
    }
}

/// The highest and lowest points between two places.
fn turns(at: &dyn Fn(f64) -> f64, from: f64, to: f64) -> Vec<(f64, What)> {
    let step = (to - from) / LOOKS as f64;
    let values: Vec<f64> = (0..=LOOKS).map(|look| at(from + step * look as f64)).collect();
    let mut found = Vec::new();
    for place in 1..LOOKS {
        let (a, b, c) = (values[place - 1], values[place], values[place + 1]);
        let what = if b > a && b >= c {
            What::Highest
        } else if b < a && b <= c {
            What::Lowest
        } else {
            continue;
        };
        let sign = if what == What::Highest { 1.0 } else { -1.0 };
        let (mut low, mut high) = (from + step * (place as f64 - 1.0), from + step * (place as f64 + 1.0));
        for _ in 0..90 {
            let (one, other) = (low + (high - low) * 0.382, low + (high - low) * 0.618);
            if sign * at(one) > sign * at(other) { high = other } else { low = one }
        }
        let x = (low + high) / 2.0;
        let (top, around) = (at(x), (a - b).abs().max((c - b).abs()));
        // Beside a pole there is no highest point, only ever higher ones.
        if top.is_finite() && (top - b).abs() <= around * 2.0 + 1e-12 {
            // Values near the top hardly differ, but the slope still does.
            let sharp = (at(x + step * 0.01) - at(x - step * 0.01)).abs();
            let place = if sharp.is_finite() { refine(at, x, step) } else { x };
            found.push((place, what));
        }
    }
    found
}

/// Finds the place of a turn by the slope, which is sharper than by the height.
fn refine(at: &dyn Fn(f64) -> f64, x: f64, step: f64) -> f64 {
    let way = |x: f64| slope(&mut |x| at(x), x, 1);
    let (mut low, mut high) = (x - step * 0.05, x + step * 0.05);
    let (first, last) = (way(low), way(high));
    if !(first * last < 0.0) {
        return x;
    }
    for _ in 0..50 {
        let middle = (low + high) / 2.0;
        if (way(middle) < 0.0) == (first < 0.0) { low = middle } else { high = middle }
    }
    (low + high) / 2.0
}

/// Zeros, turns and crossings in a window.
pub fn marks(curves: &[(usize, &Formula)], window: Window) -> Vec<Mark> {
    let (from, to) = window.x;
    let wide = window.wide();
    let mut found = Vec::new();
    let mut add = |x: f64, y: f64, what: What, curve: usize| {
        if x.is_finite() && y.is_finite() && found.len() < MOST_MARKS {
            found.push(Mark { x, y, what, curve });
        }
    };
    for (place, (curve, formula)) in curves.iter().enumerate() {
        let at = |x: f64| formula.at(&[x]);
        let height = |x: f64| {
            let y = at(x);
            if y.abs() < 1e-9 * window.high().max(1e-9) { 0.0 } else { rounded(y, window.high()) }
        };
        for (x, what) in turns(&at, from, to) {
            let x = rounded(x, wide);
            add(x, height(x), what, *curve);
        }
        for x in changes(&at, from, to) {
            add(rounded(x, wide), 0.0, What::Zero, *curve);
        }
        for (_, other) in &curves[place + 1..] {
            for x in changes(&|x| at(x) - other.at(&[x]), from, to) {
                let x = rounded(x, wide);
                add(x, height(x), What::Crossing, *curve);
            }
        }
        if from < 0.0 && to > 0.0 {
            add(0.0, height(0.0), What::Start, *curve);
        }
    }
    found
}

/// The heights that show a curve best.
pub fn fitted(curves: &[&Kind], window: Window) -> Window {
    let mut values: Vec<f64> = Vec::new();
    let mut across: Vec<f64> = Vec::new();
    let (from, to) = window.x;
    let steps_seen = |look: usize, from: f64, to: f64| from + (to - from) * look as f64 / 400.0;
    for kind in curves {
        match kind {
            Kind::Curve(formula) => values.extend((0..=400).map(|look| formula.at(&[steps_seen(look, from, to)]))),
            Kind::Polar(formula) => {
                for look in 0..=400 {
                    let angle = steps_seen(look, 0.0, std::f64::consts::TAU);
                    let r = formula.at(&[angle]);
                    across.push(r * angle.cos());
                    values.push(r * angle.sin());
                }
            }
            Kind::Path(x, y) => {
                for look in 0..=400 {
                    let t = steps_seen(look, 0.0, std::f64::consts::TAU);
                    across.push(x.at(&[t]));
                    values.push(y.at(&[t]));
                }
            }
            Kind::Steps { formula, back, begin, first } => {
                values.extend(steps(formula, *back, *begin, first, to.min(1e6) as i64).iter().map(|(_, y)| *y));
            }
            Kind::Points(points) => {
                across.extend(points.iter().map(|(x, _)| *x));
                values.extend(points.iter().map(|(_, y)| *y));
            }
            Kind::Flow(..) | Kind::Region { .. } | Kind::Surface(_) => {}
        }
    }
    let span = |mut values: Vec<f64>| {
        values.retain(|value| value.is_finite());
        values.sort_by(f64::total_cmp);
        let (first, last) = (*values.first()?, *values.last()?);
        // Poles would make everything else flat.
        let (low, high) = (values[values.len() / 20], values[values.len() - 1 - values.len() / 20]);
        let (first, last) = if last - first > 8.0 * (high - low) && high > low { (low, high) } else { (first, last) };
        let room = ((last - first) * 0.08).max(if first == last { first.abs().max(1.0) } else { 0.0 });
        Some((first - room, last + room))
    };
    let only_across = curves.iter().all(|kind| !matches!(kind, Kind::Curve(_) | Kind::Steps { .. }));
    let x = if only_across { span(across).unwrap_or(window.x) } else { window.x };
    let fitted = Window { x, y: span(values).unwrap_or(window.y) };
    if fitted.is_sound() { fitted } else { window }
}

/// A rectangle of pixels.
pub struct Canvas {
    pub wide: usize,
    pub high: usize,
    pub pixels: Vec<u32>,
    /// How much of each pixel the line that is being drawn covers.
    cover: Vec<u8>,
    touched: (usize, usize),
}

fn packed([r, g, b]: [u8; 3]) -> u32 {
    0xff00_0000 | u32::from(r) << 16 | u32::from(g) << 8 | u32::from(b)
}

fn mixed(under: u32, over: [u8; 3], part: u32) -> u32 {
    let one = |shift: u32, over: u8| {
        let under = under >> shift & 0xff;
        (under * (255 - part) + u32::from(over) * part + 127) / 255 << shift
    };
    0xff00_0000 | one(16, over[0]) | one(8, over[1]) | one(0, over[2])
}

impl Canvas {
    pub fn new(wide: usize, high: usize, ground: [u8; 3]) -> Self {
        Self { wide, high, pixels: vec![packed(ground); wide * high], cover: vec![0; wide * high], touched: (high, 0) }
    }

    fn fill(&mut self, x: (f64, f64), y: (f64, f64), color: [u8; 3], part: u32) {
        let edge = |value: f64, most: usize| value.round().clamp(0.0, most as f64) as usize;
        let (left, right) = (edge(x.0, self.wide), edge(x.1, self.wide));
        for row in edge(y.0, self.high)..edge(y.1, self.high) {
            for pixel in &mut self.pixels[row * self.wide + left..row * self.wide + right.max(left)] {
                *pixel = mixed(*pixel, color, part);
            }
        }
    }

    /// Adds a straight piece to the line that is being drawn.
    fn stroke(&mut self, from: (f64, f64), to: (f64, f64), width: f64) {
        // Far outside, where a curve goes on after it has left the screen, only its way matters.
        let (wide, high) = (self.wide as f64, self.high as f64);
        let Some((from, to)) = cut(from, to, (-width - 2.0, wide + width + 2.0), (-width - 2.0, high + width + 2.0)) else {
            return;
        };
        let half = width / 2.0;
        let (dx, dy) = (to.0 - from.0, to.1 - from.1);
        let length = dx * dx + dy * dy;
        let top = (from.1.min(to.1) - half - 1.0).floor().max(0.0) as usize;
        let end = ((from.1.max(to.1) + half + 2.0).max(0.0) as usize).min(self.high);
        self.touched = (self.touched.0.min(top), self.touched.1.max(end));
        for row in top..end {
            let y = row as f64 + 0.5;
            // Only the part of the row that the piece comes near.
            let (mut left, mut right) = (from.0.min(to.0), from.0.max(to.0));
            if dy.abs() > 0.5 {
                let reach = (half + 1.5) * (length.sqrt() / dy.abs());
                let middle = from.0 + (y - from.1) / dy * dx;
                left = left.max(middle - reach);
                right = right.min(middle + reach);
            }
            let left = (left - half - 1.0).floor().max(0.0) as usize;
            let right = ((right + half + 2.0).max(0.0) as usize).min(self.wide);
            for column in left..right {
                let x = column as f64 + 0.5;
                let along = if length > 0.0 { (((x - from.0) * dx + (y - from.1) * dy) / length).clamp(0.0, 1.0) } else { 0.0 };
                let away = (x - from.0 - along * dx).hypot(y - from.1 - along * dy);
                let part = ((half + 0.5 - away).clamp(0.0, 1.0) * 255.0) as u8;
                let cover = &mut self.cover[row * self.wide + column];
                *cover = (*cover).max(part);
            }
        }
    }

    /// Paints the line that was added up. One that crosses itself stays as bright as it is.
    fn ink(&mut self, color: [u8; 3], strength: u32) {
        for row in self.touched.0..self.touched.1 {
            let here = row * self.wide..(row + 1) * self.wide;
            for (pixel, cover) in self.pixels[here.clone()].iter_mut().zip(&mut self.cover[here]) {
                if *cover > 0 {
                    *pixel = mixed(*pixel, color, u32::from(*cover) * strength / 255);
                    *cover = 0;
                }
            }
        }
        self.touched = (self.high, 0);
    }

    fn dot(&mut self, at: (f64, f64), width: f64) {
        self.stroke(at, at, width);
    }

    /// Fills a triangle without soft edges. The lines around it hide them.
    fn triangle(&mut self, mut corners: [(f64, f64); 3], color: [u8; 3]) {
        corners.sort_by(|a, b| a.1.total_cmp(&b.1));
        let [a, b, c] = corners;
        if !(c.1 - a.1 > 0.0) || corners.iter().any(|corner| !corner.0.is_finite() || corner.0.abs() > 1e6) {
            return;
        }
        let color = packed(color);
        let first = (a.1 - 0.5).ceil().max(0.0) as usize;
        let last = ((c.1 - 0.5).ceil().max(0.0) as usize).min(self.high);
        for row in first..last {
            let y = row as f64 + 0.5;
            let on = |from: (f64, f64), to: (f64, f64)| from.0 + (to.0 - from.0) * (y - from.1) / (to.1 - from.1);
            let (one, other) = (on(a, c), if y < b.1 { on(a, b) } else if c.1 > b.1 { on(b, c) } else { b.0 });
            let (left, right) = (one.min(other), one.max(other));
            let left = (left - 0.5).ceil().max(0.0) as usize;
            let right = ((right + 0.5).ceil().max(0.0) as usize).min(self.wide);
            if left < right {
                self.pixels[row * self.wide + left..row * self.wide + right].fill(color);
            }
        }
    }
}

/// The part of a straight line inside a rectangle.
fn cut(from: (f64, f64), to: (f64, f64), x: (f64, f64), y: (f64, f64)) -> Option<((f64, f64), (f64, f64))> {
    if ![from.0, from.1, to.0, to.1].iter().all(|value| value.is_finite()) {
        return None;
    }
    let (dx, dy) = (to.0 - from.0, to.1 - from.1);
    let (mut begin, mut end) = (0.0f64, 1.0f64);
    for (way, near, far) in [(dx, x.0 - from.0, x.1 - from.0), (dy, y.0 - from.1, y.1 - from.1)] {
        if way == 0.0 {
            if near > 0.0 || far < 0.0 {
                return None;
            }
            continue;
        }
        let (a, b) = (near / way, far / way);
        begin = begin.max(a.min(b));
        end = end.min(a.max(b));
    }
    (begin <= end).then(|| ((from.0 + dx * begin, from.1 + dy * begin), (from.0 + dx * end, from.1 + dy * end)))
}

/// What the painter is asked for.
pub struct Scene<'a> {
    pub window: Window,
    pub wide: usize,
    pub high: usize,
    /// Pixels in a point of the screen.
    pub density: f64,
    pub curves: &'a [(usize, Kind)],
    /// The curve whose area is shown, and from where to where.
    pub area: Option<(usize, f64, f64)>,
    pub light: bool,
}

struct Tones {
    ground: [u8; 3],
    line: [u8; 3],
    axis: [u8; 3],
}

fn tones(light: bool) -> Tones {
    if light {
        Tones { ground: [244, 243, 239], line: [222, 221, 216], axis: [120, 122, 130] }
    } else {
        Tones { ground: [16, 17, 20], line: [36, 39, 46], axis: [110, 115, 128] }
    }
}

/// A colour that is seen well on its ground.
pub fn color_of(curve: usize, light: bool) -> [u8; 3] {
    let color = COLORS[curve % COLORS.len()];
    if light { color.map(|part| (u32::from(part) * 7 / 10) as u8) } else { color }
}

pub fn paint(scene: &Scene) -> Canvas {
    let Scene { window, wide, high, density, .. } = *scene;
    let tones = tones(scene.light);
    let mut canvas = Canvas::new(wide, high, tones.ground);
    let (across, down) = (wide as f64, high as f64);
    let place = |x: f64, y: f64| ((x - window.x.0) / window.wide() * across, (window.y.1 - y) / window.high() * down);
    let (step_x, step_y) = (grid(window.wide(), 8.0), grid(window.high(), 8.0 * down / across));
    let thin = density.round().max(1.0);
    for (from, to, step, upright) in [(window.x.0, window.x.1, step_x, true), (window.y.0, window.y.1, step_y, false)] {
        let mut line = (from / step).ceil();
        while line * step <= to && line < (from / step).ceil() + 200.0 {
            let axis = line == 0.0;
            let (color, width) = if axis { (tones.axis, thin * 1.5) } else { (tones.line, thin) };
            if upright {
                let x = place(line * step, 0.0).0;
                canvas.fill((x - width / 2.0, x + width / 2.0), (0.0, down), color, 255);
            } else {
                let y = place(0.0, line * step).1;
                canvas.fill((0.0, across), (y - width / 2.0, y + width / 2.0), color, 255);
            }
            line += 1.0;
        }
    }
    let width = 2.4 * density;
    for (number, kind) in scene.curves {
        let color = color_of(*number, scene.light);
        match kind {
            Kind::Curve(formula) => {
                if let Some((_, from, to)) = scene.area.filter(|(curve, ..)| curve == number) {
                    shade(&mut canvas, formula, window, (from.min(to), from.max(to)), color);
                }
                trace_curve(&mut canvas, &|x| formula.at(&[x]), window, width);
            }
            Kind::Polar(formula) => {
                // Roses close after more than one turn.
                let at = |angle: f64| {
                    let r = formula.at(&[angle]);
                    place(r * angle.cos(), r * angle.sin())
                };
                trace_path(&mut canvas, &at, (0.0, 6.0 * std::f64::consts::TAU), 7200, width);
            }
            Kind::Path(x, y) => {
                let most = 4.0 * std::f64::consts::PI;
                trace_path(&mut canvas, &|t| place(x.at(&[t]), y.at(&[t])), (-most, most), 6000, width);
                canvas.dot(place(x.at(&[0.0]), y.at(&[0.0])), 7.0 * density);
            }
            Kind::Steps { formula, back, begin, first } => {
                let values = steps(formula, *back, *begin, first, window.x.1.min(1e9) as i64);
                let mut before = None;
                for (n, value) in values {
                    let here = place(n, value);
                    if let Some(before) = before {
                        canvas.stroke(before, here, thin);
                    }
                    canvas.dot(here, 6.0 * density);
                    before = Some(here);
                }
            }
            Kind::Points(points) => points.iter().for_each(|(x, y)| canvas.dot(place(*x, *y), 9.0 * density)),
            Kind::Flow(formula, begins) => {
                let gap = 30.0 * density;
                for row in 0..(down / gap) as usize {
                    for column in 0..(across / gap) as usize {
                        let (px, py) = ((column as f64 + 0.5) * gap, (row as f64 + 0.5) * gap);
                        let (x, y) = (window.x.0 + px / across * window.wide(), window.y.1 - py / down * window.high());
                        let (dx, dy) = (across / window.wide(), -formula.at(&[x, y]) * down / window.high());
                        let size = dx.hypot(dy);
                        if size.is_finite() {
                            let half = gap * 0.32 / size;
                            canvas.stroke((px - dx * half, py - dy * half), (px + dx * half, py + dy * half), 1.4 * density);
                        }
                    }
                }
                canvas.ink(color, 130);
                for begin in begins {
                    for way in [1.0, -1.0] {
                        let mut before = place(begin.0, begin.1);
                        for (x, y) in solution(formula, *begin, window, way) {
                            let here = place(x, y);
                            canvas.stroke(before, here, width);
                            before = here;
                        }
                    }
                    canvas.dot(place(begin.0, begin.1), 7.0 * density);
                }
            }
            Kind::Region { formula, filled, edge } => {
                region(&mut canvas, formula, window, density, (*filled, *edge), color, width);
            }
            Kind::Surface(_) => {}
        }
        canvas.ink(color, 255);
    }
    canvas
}

/// The solution of y' = f(x, y) through a point, to one side.
pub fn solution(formula: &Formula, begin: (f64, f64), window: Window, way: f64) -> Vec<(f64, f64)> {
    let step = window.wide() / 600.0 * way;
    let (mut x, mut y) = begin;
    let mut found = Vec::new();
    let at = |x: f64, y: f64| formula.at(&[x, y]);
    // It may begin outside the window and come in.
    let most = 600.0 + ((x - window.x.0).abs().max((x - window.x.1).abs()) / step.abs()).min(5000.0);
    for _ in 0..most as usize {
        if way > 0.0 && x > window.x.1 || way < 0.0 && x < window.x.0 {
            break;
        }
        for _ in 0..4 {
            let h = step / 4.0;
            let a = at(x, y);
            let b = at(x + h / 2.0, y + h / 2.0 * a);
            let c = at(x + h / 2.0, y + h / 2.0 * b);
            let d = at(x + h, y + h * c);
            y += h / 6.0 * (a + 2.0 * b + 2.0 * c + d);
            x += h;
        }
        if !y.is_finite() || y.abs() > 1e12 {
            break;
        }
        found.push((x, y));
    }
    found
}

fn shade(canvas: &mut Canvas, formula: &Formula, window: Window, (from, to): (f64, f64), color: [u8; 3]) {
    let (across, down) = (canvas.wide as f64, canvas.high as f64);
    let row = |y: f64| ((window.y.1 - y) / window.high() * down).clamp(0.0, down);
    for column in 0..canvas.wide {
        let x = window.x.0 + (column as f64 + 0.5) / across * window.wide();
        if x >= from && x <= to {
            let (zero, here) = (row(0.0), row(formula.at(&[x])));
            if here.is_finite() {
                canvas.fill((column as f64, column as f64 + 1.0), (zero.min(here), zero.max(here)), color, 80);
            }
        }
    }
}

/// Draws y = f(x), and lifts the pen where it jumps.
fn trace_curve(canvas: &mut Canvas, at: &dyn Fn(f64) -> f64, window: Window, width: f64) {
    let (across, down) = (canvas.wide as f64, canvas.high as f64);
    let row = |y: f64| (window.y.1 - y) / window.high() * down;
    let x_of = |column: f64| window.x.0 + column / across * window.wide();
    let pieces = canvas.wide * 2;
    let mut before: Option<(f64, f64)> = None;
    for piece in 0..=pieces {
        let column = piece as f64 / pieces as f64 * across;
        let here = Some((column, row(at(x_of(column))))).filter(|(_, row)| row.is_finite());
        if let (Some(from), Some(to)) = (before, here) {
            if !jumps(at, &row, &x_of, from, to, down) {
                canvas.stroke(from, to, width);
            }
        } else if let (Some(known), None) | (None, Some(known)) = (before, here) {
            // Where it begins or ends, such as √(x) at 0, it is followed to the very end.
            let (mut inside, mut outside) = (known, if before.is_some() { column } else { column - across / pieces as f64 });
            for _ in 0..30 {
                let middle = (inside.0 + outside) / 2.0;
                let value = row(at(x_of(middle)));
                if value.is_finite() { inside = (middle, value) } else { outside = middle }
            }
            canvas.stroke(known, inside, width);
        }
        before = here;
    }
}

/// Whether a steep piece is a jump: then it stays as high however close its ends come.
fn jumps(
    at: &dyn Fn(f64) -> f64,
    row: &dyn Fn(f64) -> f64,
    x_of: &dyn Fn(f64) -> f64,
    mut from: (f64, f64),
    mut to: (f64, f64),
    down: f64,
) -> bool {
    let first = (to.1 - from.1).abs();
    if first < 8.0 || from.1 < 0.0 && to.1 < 0.0 || from.1 > down && to.1 > down {
        return false;
    }
    for _ in 0..24 {
        let middle = (from.0 + to.0) / 2.0;
        let value = row(at(x_of(middle)));
        if !value.is_finite() {
            return true;
        }
        if (value - from.1).abs() > (to.1 - value).abs() { to = (middle, value) } else { from = (middle, value) }
    }
    (to.1 - from.1).abs() > first * 0.2
}

fn trace_path(canvas: &mut Canvas, at: &dyn Fn(f64) -> (f64, f64), (from, to): (f64, f64), pieces: usize, width: f64) {
    let large = (canvas.wide + canvas.high) as f64;
    let mut before: Option<(f64, f64)> = None;
    for piece in 0..=pieces {
        let here = at(from + (to - from) * piece as f64 / pieces as f64);
        let here = Some(here).filter(|(x, y)| x.is_finite() && y.is_finite());
        if let (Some(before), Some(here)) = (before, here) {
            // Longer than this is a jump through infinity.
            if (before.0 - here.0).hypot(before.1 - here.1) < large {
                canvas.stroke(before, here, width);
            }
        }
        before = here;
    }
}

/// Draws where a formula in x and y is 0, and fills where it is less.
fn region(canvas: &mut Canvas, formula: &Formula, window: Window, density: f64, (filled, edge): (bool, bool), color: [u8; 3], width: f64) {
    let size = (3.0 * density).max(2.0);
    let (across, down) = (canvas.wide as f64, canvas.high as f64);
    let (columns, rows) = ((across / size).ceil() as usize + 1, (down / size).ceil() as usize + 1);
    let at = |x: f64, y: f64| {
        formula.at(&[window.x.0 + x / across * window.wide(), window.y.1 - y / down * window.high()])
    };
    let values: Vec<f64> =
        (0..rows * columns).map(|place| at((place % columns) as f64 * size, (place / columns) as f64 * size)).collect();
    if filled {
        for row in 0..canvas.high {
            let (y, top) = (row as f64 / size, row as f64 / size);
            let (r, part) = ((top as usize).min(rows - 2), y.fract());
            for column in 0..canvas.wide {
                let x = column as f64 / size;
                let (c, along) = ((x as usize).min(columns - 2), x.fract());
                let value = |row: usize, column: usize| values[row * columns + column];
                let upper = value(r, c) * (1.0 - along) + value(r, c + 1) * along;
                let lower = value(r + 1, c) * (1.0 - along) + value(r + 1, c + 1) * along;
                if upper * (1.0 - part) + lower * part < 0.0 {
                    let pixel = &mut canvas.pixels[row * canvas.wide + column];
                    *pixel = mixed(*pixel, color, 60);
                }
            }
        }
    }
    for row in 0..rows - 1 {
        for column in 0..columns - 1 {
            let (x, y) = (column as f64 * size, row as f64 * size);
            let corners = [
                (x, y, values[row * columns + column]),
                (x + size, y, values[row * columns + column + 1]),
                (x + size, y + size, values[(row + 1) * columns + column + 1]),
                (x, y + size, values[(row + 1) * columns + column]),
            ];
            let mut met = [(0.0, 0.0); 4];
            let mut count = 0;
            for side in 0..4 {
                let (a, b) = (corners[side], corners[(side + 1) % 4]);
                if (a.2 < 0.0) != (b.2 < 0.0) && a.2.is_finite() && b.2.is_finite() {
                    let along = a.2 / (a.2 - b.2);
                    let point = (a.0 + (b.0 - a.0) * along, a.1 + (b.1 - a.1) * along);
                    // At a pole the sign changes too, but the value there is large.
                    if at(point.0, point.1).abs() <= a.2.abs().max(b.2.abs()) * 0.5 {
                        met[count] = point;
                        count += 1;
                    }
                }
            }
            if count >= 2 {
                // An edge that does not belong to it is thinner.
                let width = if edge { width } else { width * 0.45 };
                canvas.stroke(met[0], met[1], width);
                if count == 4 {
                    canvas.stroke(met[2], met[3], width);
                }
            }
        }
    }
}

/// How a surface is looked at.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    /// Around the upright axis, in radians.
    pub turn: f64,
    /// Down from above, in radians.
    pub tilt: f64,
    /// Half of the square in x and y that is shown.
    pub reach: f64,
}

impl Default for Look {
    fn default() -> Self {
        Self { turn: 0.7, tilt: 0.55, reach: 5.0 }
    }
}

/// Where a point of the unit cube is seen, and how far away.
fn seen(look: Look, wide: f64, high: f64, (x, y, z): (f64, f64, f64)) -> ((f64, f64), f64) {
    let (sin, cos) = look.turn.sin_cos();
    let (x, y) = (x * cos - y * sin, x * sin + y * cos);
    let (sin, cos) = look.tilt.sin_cos();
    let (up, away) = (z * cos + y * sin, y * cos - z * sin);
    // Closer things are a little larger.
    let size = wide.min(high) * 0.54 / (1.0 + (away + 1.0) * 0.14);
    ((wide / 2.0 + x * size * 0.72, high / 2.0 - up * size * 0.72), away)
}

/// Heights of a surface, and the lowest and highest that are shown.
pub fn heights(formula: &Formula, reach: f64) -> (Vec<f64>, (f64, f64)) {
    let at = |place: usize| -reach + 2.0 * reach * place as f64 / (MESH - 1) as f64;
    let values: Vec<f64> = (0..MESH * MESH).map(|place| formula.at(&[at(place % MESH), at(place / MESH)])).collect();
    let mut sorted: Vec<f64> = values.iter().copied().filter(|value| value.is_finite()).collect();
    sorted.sort_by(f64::total_cmp);
    let (Some(first), Some(last)) = (sorted.first(), sorted.last()) else {
        return (values, (-1.0, 1.0));
    };
    let (low, high) = (sorted[sorted.len() / 50], sorted[sorted.len() - 1 - sorted.len() / 50]);
    let range = if last - first > 6.0 * (high - low) && high > low { (low, high) } else { (*first, *last) };
    let range = if range.1 - range.0 < 1e-12 * range.1.abs().max(1.0) { (range.0 - 1.0, range.1 + 1.0) } else { range };
    (values, range)
}

/// The corners of the box around the surface with what stands at them.
pub fn corners(look: Look, wide: f64, high: f64) -> [(f64, f64); 4] {
    [(-1.0, -1.0, -1.0), (1.0, -1.0, -1.0), (-1.0, 1.0, -1.0), (-1.0, -1.0, 1.0)].map(|corner| seen(look, wide, high, corner).0)
}

pub fn paint_surfaces(curves: &[(usize, Kind)], look: Look, wide: usize, high: usize, density: f64, light: bool) -> (Canvas, (f64, f64)) {
    let tones = tones(light);
    let mut canvas = Canvas::new(wide, high, tones.ground);
    let (across, down) = (wide as f64, high as f64);
    let surfaces: Vec<_> = curves
        .iter()
        .filter_map(|(number, kind)| match kind {
            Kind::Surface(formula) => Some((*number, heights(formula, look.reach))),
            _ => None,
        })
        .collect();
    let range = surfaces.iter().fold((f64::MAX, f64::MIN), |(low, high), (_, (_, range))| (low.min(range.0), high.max(range.1)));
    if surfaces.is_empty() {
        return (canvas, (0.0, 0.0));
    }
    let point = |x: f64, y: f64, z: f64| seen(look, across, down, (x, y, z));
    // The floor and the upright edge behind.
    for step in 0..=4 {
        let along = f64::from(step) / 2.0 - 1.0;
        canvas.stroke(point(along, -1.0, -1.0).0, point(along, 1.0, -1.0).0, density);
        canvas.stroke(point(-1.0, along, -1.0).0, point(1.0, along, -1.0).0, density);
    }
    canvas.stroke(point(-1.0, -1.0, -1.0).0, point(-1.0, -1.0, 1.0).0, density);
    canvas.ink(tones.axis, 120);
    let side = |place: usize| 2.0 * place as f64 / (MESH - 1) as f64 - 1.0;
    let mut tiles = Vec::new();
    for (number, (values, _)) in &surfaces {
        for place in 0..MESH * MESH {
            let (column, row) = (place % MESH, place / MESH);
            if column + 1 == MESH || row + 1 == MESH {
                continue;
            }
            let corners = [(column, row), (column + 1, row), (column + 1, row + 1), (column, row + 1)].map(|(column, row)| {
                let z = 2.0 * (values[row * MESH + column] - range.0) / (range.1 - range.0) - 1.0;
                (z, point(side(column), side(row), z))
            });
            // What is cut off at the top and the bottom leaves a hole, not a lid.
            if corners.iter().all(|(z, _)| z.is_finite() && z.abs() <= 1.06) {
                let away = corners.iter().map(|(_, (_, away))| away).sum::<f64>();
                let height = corners.iter().map(|(z, _)| z).sum::<f64>() / 8.0 + 0.5;
                // Light comes from the left.
                let bright = 0.5 + ((corners[1].0 - corners[0].0) * 2.2).clamp(-0.22, 0.22);
                tiles.push((away, corners.map(|(_, (place, _))| place), height, bright, *number));
            }
        }
    }
    tiles.sort_by(|a, b| b.0.total_cmp(&a.0));
    for (_, corners, height, bright, number) in tiles {
        let color = color_of(number, light);
        let low = if light { [150, 165, 185] } else { [44, 62, 84] };
        let part = (height.clamp(0.0, 1.0) * 0.85 + 0.15) * 1.0;
        let tone = |place: usize| (f64::from(low[place]) * (1.0 - part) + f64::from(color[place]) * part) * (bright + 0.45);
        let color = [0, 1, 2].map(|place| tone(place).clamp(0.0, 255.0) as u8);
        canvas.triangle([corners[0], corners[1], corners[2]], color);
        canvas.triangle([corners[0], corners[2], corners[3]], color);
        for (from, to) in [(0, 1), (0, 3)] {
            canvas.stroke(corners[from], corners[to], density * 0.8);
        }
        canvas.ink(color.map(|part| part / 2), 200);
    }
    (canvas, range)
}

/// The area between a curve and the x axis, counted below it as negative.
pub fn area(formula: &Formula, from: f64, to: f64) -> f64 {
    integral(&mut |x| formula.at(&[x]), from, to)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kind(text: &str) -> Result<Kind, String> {
        let mut memory = Memory::default();
        let tree = parse("x^2-4", &|_: &str| false).unwrap();
        memory.functions.insert("f".into(), (vec!["x".into()], tree));
        read(text, &memory, Angle::Radian)
    }

    fn curve(text: &str) -> Formula {
        match kind(text) {
            Ok(Kind::Curve(formula)) => formula,
            other => panic!("{text}: {other:?}"),
        }
    }

    #[test]
    fn angles_in_degrees_make_the_same_curves() {
        for angle in [Angle::Radian, Angle::Degree] {
            let Ok(Kind::Polar(r)) = read("r=2+cos(θ)", &Memory::default(), angle) else { panic!() };
            assert!((r.at(&[std::f64::consts::PI]) - 1.0).abs() < 1e-9);
            let Ok(Kind::Path(x, y)) = read("(cos(t),sin(t))", &Memory::default(), angle) else { panic!() };
            assert!((x.at(&[0.5]).hypot(y.at(&[0.5])) - 1.0).abs() < 1e-9 && (x.at(&[0.5]) - 0.5f64.cos()).abs() < 1e-9);
        }
    }

    #[test]
    fn every_kind_of_graph_is_known_by_how_it_is_written() {
        let name = |text: &str| match kind(text) {
            Ok(Kind::Curve(_)) => "curve",
            Ok(Kind::Polar(_)) => "polar",
            Ok(Kind::Path(..)) => "path",
            Ok(Kind::Steps { .. }) => "steps",
            Ok(Kind::Flow(..)) => "flow",
            Ok(Kind::Region { filled: false, .. }) => "line",
            Ok(Kind::Region { filled: true, .. }) => "region",
            Ok(Kind::Points(_)) => "points",
            Ok(Kind::Surface(_)) => "surface",
            Err(_) => "error",
        };
        for (text, wanted) in [
            ("x^2", "curve"), ("y=x^2", "curve"), ("g(x)=x^2", "curve"), ("f(x)+1", "curve"), ("5", "curve"),
            ("1+cos(θ)", "polar"), ("r=2", "polar"), ("(cos(t),sin(2t))", "path"), ("(1,2)", "path"),
            ("u(n)=u(n-1)/2,u(0)=8", "steps"), ("u(n)=n^2", "steps"), ("1/n", "steps"),
            ("y'=x-y", "flow"), ("y'=x-y,y(0)=1,y(1)=2", "flow"), ("x^2+y^2=4", "line"), ("x=3", "line"), ("y=x*y", "line"),
            ("y<x^2", "region"), ("x^2+y^2>=1", "region"), ("{(1,2),(3,4)}", "points"), ("x*y", "surface"), ("z=x^2-y^2", "surface"),
            ("x+q", "error"), ("u(n)=u(n-1)", "error"), ("u(n)=u(n-2),u(0)=1", "error"), ("y'=x,z(0)=1", "error"), ("(1,2,3)", "error"),
        ] {
            assert_eq!(name(text), wanted, "{text}: {:?}", kind(text));
        }
    }

    #[test]
    fn sequences_build_on_their_past() {
        let Ok(Kind::Steps { formula, back, begin, first }) = kind("u(n)=u(n-1)+u(n-2),u(1)=1,u(2)=1") else { panic!() };
        let values: Vec<f64> = steps(&formula, back, begin, &first, 10).iter().map(|(_, y)| *y).collect();
        assert_eq!(values, [1.0, 1.0, 2.0, 3.0, 5.0, 8.0, 13.0, 21.0, 34.0, 55.0]);
        assert!(steps(&formula, back, begin, &first, -5).is_empty());
    }

    #[test]
    fn the_points_that_matter_are_found_exactly() {
        let (parabola, line) = (curve("x^2-4"), curve("x+2"));
        let found = marks(&[(0, &parabola), (1, &line)], Window::default());
        let of = |what: What, curve: usize| -> Vec<(f64, f64)> {
            found.iter().filter(|mark| mark.what == what && mark.curve == curve).map(|mark| (mark.x, mark.y)).collect()
        };
        assert_eq!(of(What::Zero, 0), [(-2.0, 0.0), (2.0, 0.0)]);
        assert_eq!(of(What::Lowest, 0), [(0.0, -4.0)]);
        assert_eq!(of(What::Crossing, 0), [(-2.0, 0.0), (3.0, 5.0)]);
        assert_eq!(of(What::Start, 1), [(0.0, 2.0)]);
        // Poles are neither zeros nor turns.
        let pole = curve("1/x");
        assert_eq!(marks(&[(0, &pole)], Window::default()), []);
        let tangent = curve("tan(x)");
        assert!(marks(&[(0, &tangent)], Window::default()).iter().all(|mark| matches!(mark.what, What::Zero | What::Start)));
        let wave = curve("sin(x)");
        let top = marks(&[(0, &wave)], Window::default()).into_iter().find(|mark| mark.what == What::Highest && mark.x > 0.0).unwrap();
        assert!((top.x - std::f64::consts::FRAC_PI_2).abs() < 1e-9 && top.y == 1.0, "{top:?}");
    }

    #[test]
    fn a_window_shows_all_of_a_curve() {
        let fit = |text: &str| fitted(&[&kind(text).unwrap()], Window::default());
        let parabola = fit("x^2");
        assert!(parabola.y.0 < 0.0 && parabola.y.1 > 100.0 && parabola.x == (-10.0, 10.0));
        assert!(fit("1/x").y.1 < 20.0);
        assert!(fit("5").y.0 < 5.0);
        let circle = fit("r=3");
        assert!((circle.x.1 - 3.48).abs() < 0.01);
        assert_eq!(fit("√(-1-x^2)").y, (-10.0, 10.0));
        assert_eq!([grid(20.0, 8.0), grid(0.7, 8.0), grid(3000.0, 8.0)], [2.0, 0.1, 500.0]);
        let deep = Window { x: (1.0, 1.0 + 1e-14), y: (0.0, 1.0) };
        assert!(!deep.is_sound());
    }

    fn painted(text: &str) -> Canvas {
        let curves = [(0, kind(text).unwrap())];
        paint(&Scene { window: Window::default(), wide: 200, high: 200, density: 1.0, curves: &curves, area: None, light: false })
    }

    /// Whether the curve is seen at a point of the plane.
    fn is_at(canvas: &Canvas, x: f64, y: f64) -> bool {
        let pixel = canvas.pixels[((10.0 - y) * 10.0) as usize * 200 + ((x + 10.0) * 10.0) as usize];
        // Amber is far more red than blue.
        (pixel >> 16 & 0xff) > (pixel & 0xff) + 60
    }

    #[test]
    fn curves_are_painted_where_they_are() {
        let parabola = painted("x^2");
        assert!(is_at(&parabola, 2.05, 4.2) && is_at(&parabola, 0.0, 0.0) && !is_at(&parabola, 5.0, 5.0));
        // No line joins the two sides of a pole.
        let pole = painted("1/x");
        assert!(is_at(&pole, 1.0, 1.0) && !is_at(&pole, 0.0, 5.0) && !is_at(&pole, 0.0, -3.0));
        let steps = painted("floor(x)");
        assert!(is_at(&steps, 1.5, 1.0) && !is_at(&steps, 2.0, 1.5));
        // A steep piece is no jump.
        let steep = painted("atan(200x)*4");
        assert!(is_at(&steep, 0.0, 3.0));
        assert!(is_at(&painted("√(x)"), 0.05, 0.05));
        let circle = painted("x^2+y^2=25");
        assert!(is_at(&circle, 5.0, 0.0) && is_at(&circle, 3.0, 4.0) && !is_at(&circle, 0.0, 0.0));
        assert!(!is_at(&painted("1/(x-3)=0"), 3.0, 0.0));
        let polar = painted("r=5");
        assert!(is_at(&polar, 0.0, 5.0));
        // y' = y through (0, 1) is e^x.
        let flow = painted("y'=y,y(0)=1");
        assert!(is_at(&flow, 2.0, 2f64.exp()));
    }

    #[test]
    fn surfaces_fill_their_box() {
        let curves = [(0, kind("x^2-y^2").unwrap()), (1, kind("1/(x*y)").unwrap())];
        let (canvas, range) = paint_surfaces(&curves, Look::default(), 200, 200, 1.0, false);
        assert!(range.0 <= -24.0 && range.1 >= 24.0);
        let ground = canvas.pixels[0];
        assert!(canvas.pixels.iter().filter(|pixel| **pixel != ground).count() > 8000);
    }

    #[test]
    fn areas_count_below_the_axis_as_negative() {
        assert!((area(&curve("x"), 0.0, 4.0) - 8.0).abs() < 1e-9);
        assert!(area(&curve("x^3"), -1.0, 1.0).abs() < 1e-9);
        assert!(area(&curve("1/x"), -1.0, 1.0).is_nan());
    }
}
