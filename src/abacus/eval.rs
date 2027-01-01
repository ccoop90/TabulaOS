//! Decimal values of expressions, fast enough for thousands of points of a curve.

use super::expr::Expr;
use std::collections::BTreeMap;

/// How often functions of the user may call one another.
const DEEPEST: usize = 24;
/// More terms than this take too long for a curve.
const MOST_TERMS: f64 = 10_000.0;
const MOST_PARTS: usize = 20_000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Angle {
    #[default]
    Radian,
    Degree,
}

/// What the user has stored.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Memory {
    pub values: BTreeMap<String, Expr>,
    pub functions: BTreeMap<String, (Vec<String>, Expr)>,
}

#[derive(Debug)]
enum Node {
    Value(f64),
    Slot(usize),
    One(fn(f64) -> f64, Box<Node>),
    Two(fn(f64, f64) -> f64, Box<Node>, Box<Node>),
    When(Box<Node>, Box<Node>, Box<Node>),
    /// Something that lets a name run: its slot, the expression, and the numbers that say where.
    Run(Run, usize, Box<Node>, Vec<Node>),
}

#[derive(Clone, Copy, Debug)]
enum Run {
    Sum,
    Product,
    Integral,
    Slope(u32),
}

/// An expression that is ready to be worked out for many values of its names.
#[derive(Debug)]
pub struct Formula {
    node: Node,
    slots: usize,
}

struct Builder<'a> {
    memory: &'a Memory,
    angle: Angle,
    slots: Vec<String>,
    most: usize,
    depth: usize,
    parts: usize,
}

impl Formula {
    /// `names` are the values that are given later, in this order.
    pub fn new(expr: &Expr, names: &[&str], memory: &Memory, angle: Angle) -> Result<Self, String> {
        let slots: Vec<String> = names.iter().map(|name| name.to_string()).collect();
        let mut builder = Builder { memory, angle, most: slots.len(), slots, depth: 0, parts: 0 };
        let node = builder.build(expr)?;
        Ok(Self { node, slots: builder.most })
    }

    /// The value, or NaN where there is none.
    pub fn at(&self, values: &[f64]) -> f64 {
        let mut slots = [0.0; 12];
        if self.slots > slots.len() {
            let mut slots = vec![0.0; self.slots];
            slots[..values.len()].copy_from_slice(values);
            return self.node.value(&mut slots);
        }
        slots[..values.len()].copy_from_slice(values);
        self.node.value(&mut slots)
    }
}

fn truth(holds: bool) -> f64 {
    f64::from(u8::from(holds))
}

/// A power that is real wherever it can be: (-8)^(1/3) is -2, as a curve is expected to show it.
pub fn power(base: f64, exponent: f64) -> f64 {
    let value = base.powf(exponent);
    if !value.is_nan() || base.is_nan() || exponent.is_nan() {
        return value;
    }
    for root in [3.0, 5.0, 7.0, 9.0] {
        let over = exponent * root;
        if (over - over.round()).abs() < 1e-9 {
            let size = (-base).powf(exponent);
            return if over.round() % 2.0 == 0.0 { size } else { -size };
        }
    }
    f64::NAN
}

/// Lanczos's approximation.
pub fn gamma(x: f64) -> f64 {
    if x <= 0.0 && x == x.floor() {
        return f64::NAN;
    }
    if x < 0.5 {
        return std::f64::consts::PI / ((std::f64::consts::PI * x).sin() * gamma(1.0 - x));
    }
    if x == x.floor() && x <= 171.0 {
        return (1..x as u32).map(f64::from).product();
    }
    const PARTS: [f64; 9] = [
        0.999_999_999_999_809_9,
        676.520_368_121_885_1,
        -1_259.139_216_722_402_8,
        771.323_428_777_653_1,
        -176.615_029_162_140_6,
        12.507_343_278_686_905,
        -0.138_571_095_265_720_12,
        9.984_369_578_019_572e-6,
        1.505_632_735_149_311_6e-7,
    ];
    let x = x - 1.0;
    let sum = PARTS[1..].iter().enumerate().fold(PARTS[0], |sum, (place, part)| sum + part / (x + place as f64 + 1.0));
    let t = x + 7.5;
    // In two halves, because the power alone overflows first.
    let half = t.powf((x + 0.5) / 2.0);
    (2.0 * std::f64::consts::PI).sqrt() * half * (-t).exp() * half * sum
}

/// The error function, by its series near 0 and a continued fraction far from it.
pub fn erf(x: f64) -> f64 {
    let size = x.abs();
    let value = if size < 2.5 {
        let (mut term, mut sum) = (size, size);
        for n in 1..80 {
            term *= -size * size / f64::from(n);
            sum += term / f64::from(2 * n + 1);
        }
        sum * 2.0 / std::f64::consts::PI.sqrt()
    } else {
        let mut fraction = 0.0;
        for n in (1..60).rev() {
            fraction = f64::from(n) / 2.0 / (size + fraction);
        }
        1.0 - (-size * size).exp() / std::f64::consts::PI.sqrt() / (size + fraction)
    };
    value.copysign(x)
}

fn greatest(mut a: f64, mut b: f64) -> f64 {
    if a != a.trunc() || b != b.trunc() || !a.is_finite() || !b.is_finite() {
        return f64::NAN;
    }
    while b != 0.0 {
        (a, b) = (b, a % b);
    }
    a.abs()
}

fn rest(a: f64, b: f64) -> f64 {
    if b == 0.0 { a } else { a - b * (a / b).floor() }
}

fn rounded(x: f64, digits: f64) -> f64 {
    let scale = 10f64.powi(digits.clamp(-300.0, 300.0) as i32);
    let value = (x * scale).round() / scale;
    if value.is_finite() { value } else { x }
}

fn chosen(n: f64, r: f64) -> f64 {
    if n < 0.0 || r < 0.0 || n != n.floor() || r != r.floor() || r > n {
        return if r == r.floor() && n == n.floor() && n >= 0.0 { 0.0 } else { f64::NAN };
    }
    let r = r.min(n - r);
    if r > MOST_TERMS {
        return f64::NAN;
    }
    let value = (1..=r as u32).fold(1.0, |value, step| value * (n - r + f64::from(step)) / f64::from(step));
    if value < 1e15 { value.round() } else { value }
}

fn plain_function(name: &str) -> Option<fn(f64) -> f64> {
    Some(match name {
        "sinh" => f64::sinh,
        "cosh" => f64::cosh,
        "tanh" => f64::tanh,
        "asinh" => f64::asinh,
        "acosh" => f64::acosh,
        "atanh" => f64::atanh,
        "exp" => f64::exp,
        "ln" => f64::ln,
        "sqrt" => f64::sqrt,
        "abs" | "norm" => f64::abs,
        "sign" => |x| if x == 0.0 { 0.0 } else { x.signum() },
        "floor" => f64::floor,
        "ceil" => f64::ceil,
        "gamma" => gamma,
        "erf" => erf,
        "!" => |x| if x < 0.0 && x == x.floor() { f64::NAN } else { gamma(x + 1.0) },
        "neg" => |x| -x,
        "not" => |x| truth(x == 0.0),
        "approx" | "exact" | "simplify" | "factor" | "expand" | "re" | "conj" => |x| x,
        "im" => |x| x * 0.0,
        "normpdf" => |x| (-x * x / 2.0).exp() / (2.0 * std::f64::consts::PI).sqrt(),
        _ => return None,
    })
}

fn pair_function(name: &str) -> Option<fn(f64, f64) -> f64> {
    Some(match name {
        "+" => |a, b| a + b,
        "-" => |a, b| a - b,
        "*" => |a, b| a * b,
        "/" => |a, b| a / b,
        "^" => power,
        "root" => |a, b| power(a, 1.0 / b),
        "log" => |a, b| a.ln() / b.ln(),
        "mod" => rest,
        "gcd" => greatest,
        "lcm" => |a, b| (a * b).abs() / greatest(a, b),
        "min" => f64::min,
        "max" => f64::max,
        "round" => rounded,
        "ncr" => chosen,
        "npr" => |n, r| chosen(n, r) * gamma(r + 1.0),
        "=" => |a, b| truth(a == b),
        "!=" => |a, b| truth(a != b),
        "<" => |a, b| truth(a < b),
        "<=" => |a, b| truth(a <= b),
        ">" => |a, b| truth(a > b),
        ">=" => |a, b| truth(a >= b),
        "and" => |a, b| truth(a != 0.0 && b != 0.0),
        "or" => |a, b| truth(a != 0.0 || b != 0.0),
        "normcdf" => |a, b| (erf(b / 2f64.sqrt()) - erf(a / 2f64.sqrt())) / 2.0,
        _ => return None,
    })
}

impl Builder<'_> {
    fn one(&mut self, function: fn(f64) -> f64, part: &Expr) -> Result<Node, String> {
        Ok(Node::One(function, Box::new(self.build(part)?)))
    }

    fn build(&mut self, expr: &Expr) -> Result<Node, String> {
        self.parts += 1;
        if self.parts > MOST_PARTS {
            return Err("This is too long.".to_string());
        }
        match expr {
            Expr::Number(text) => text.parse().map(Node::Value).map_err(|_| format!("{text} is not a number.")),
            Expr::Name(name) => self.name(name),
            Expr::Text(_) | Expr::List(_) => Err("This has no single value.".to_string()),
            Expr::Call(name, parts) => self.call(name, parts),
        }
    }

    fn name(&mut self, name: &str) -> Result<Node, String> {
        if let Some(slot) = self.slots.iter().rposition(|known| known == name) {
            return Ok(Node::Slot(slot));
        }
        match name {
            "π" => return Ok(Node::Value(std::f64::consts::PI)),
            "e" => return Ok(Node::Value(std::f64::consts::E)),
            "∞" => return Ok(Node::Value(f64::INFINITY)),
            _ => {}
        }
        let Some(value) = self.memory.values.get(name) else {
            return Err(format!("{name} has no value."));
        };
        self.inside(|builder| {
            // A stored value knows nothing of the names that run here.
            let slots = std::mem::take(&mut builder.slots);
            let node = builder.build(value);
            builder.slots = slots;
            node
        })
    }

    fn inside<R>(&mut self, work: impl FnOnce(&mut Self) -> Result<R, String>) -> Result<R, String> {
        if self.depth >= DEEPEST {
            return Err("This calls itself.".to_string());
        }
        self.depth += 1;
        let found = work(self);
        self.depth -= 1;
        found
    }

    /// Builds with one more name, and returns its slot.
    fn running(&mut self, name: &Expr, expr: &Expr) -> Result<(usize, Node), String> {
        let Expr::Name(name) = name else {
            return Err("The second part has to be a name such as x.".to_string());
        };
        self.slots.push(name.clone());
        self.most = self.most.max(self.slots.len());
        let node = self.build(expr);
        self.slots.pop();
        Ok((self.slots.len(), node?))
    }

    fn call(&mut self, name: &str, parts: &[Expr]) -> Result<Node, String> {
        if let Some((names, body)) = self.memory.functions.get(name) {
            if names.len() != parts.len() {
                return Err(format!("{name} takes {} values.", names.len()));
            }
            let values: Vec<_> = names.iter().cloned().zip(parts.iter().cloned()).collect();
            let body = body.with_names(&values);
            return self.inside(|builder| builder.build(&body));
        }
        let degrees = self.angle == Angle::Degree;
        match (name, parts) {
            ("sin" | "cos" | "tan" | "sec" | "csc" | "cot", [x]) => {
                let function: fn(f64) -> f64 = match name {
                    "sin" => f64::sin,
                    "cos" => f64::cos,
                    "tan" => f64::tan,
                    "sec" => |x| 1.0 / x.cos(),
                    "csc" => |x| 1.0 / x.sin(),
                    _ => |x| 1.0 / x.tan(),
                };
                // sin(30°) is a half in both modes.
                let x = match x {
                    Expr::Call(sign, inner) if sign == "°" && inner.len() == 1 => self.one(f64::to_radians, &inner[0])?,
                    x if degrees => self.one(f64::to_radians, x)?,
                    x => self.build(x)?,
                };
                Ok(Node::One(function, Box::new(x)))
            }
            ("asin" | "acos" | "atan", [x]) => {
                let function: fn(f64) -> f64 = match name {
                    "asin" => f64::asin,
                    "acos" => f64::acos,
                    _ => f64::atan,
                };
                let angle = self.one(function, x)?;
                Ok(if degrees { Node::One(f64::to_degrees, Box::new(angle)) } else { angle })
            }
            ("°", [x]) => if degrees { self.build(x) } else { self.one(f64::to_radians, x) },
            ("log", [x]) => self.one(f64::log10, x),
            ("round", [x]) => self.one(f64::round, x),
            ("when", [condition, yes, no @ ..]) => {
                let no = match no {
                    [no] => self.build(no)?,
                    _ => Node::Value(f64::NAN),
                };
                Ok(Node::When(Box::new(self.build(condition)?), Box::new(self.build(yes)?), Box::new(no)))
            }
            // x^2|x>0 is only there where the condition holds.
            ("|", [inner, condition]) => Ok(Node::When(
                Box::new(self.build(condition)?),
                Box::new(self.build(inner)?),
                Box::new(Node::Value(f64::NAN)),
            )),
            ("diff", [inner, x, times @ ..]) if times.len() <= 1 => {
                let times = match times {
                    [Expr::Number(times)] => times.parse().ok().filter(|times| (1..=4).contains(times)),
                    [] => Some(1),
                    _ => None,
                };
                let times = times.ok_or("As a decimal number, a derivative goes up to the fourth.")?;
                let at = self.build(x)?;
                let (slot, inner) = self.running(x, inner)?;
                Ok(Node::Run(Run::Slope(times), slot, Box::new(inner), vec![at]))
            }
            ("integrate" | "nint" | "sum" | "product", [inner, x, from, to]) => {
                let run = match name {
                    "sum" => Run::Sum,
                    "product" => Run::Product,
                    _ => Run::Integral,
                };
                let limits = vec![self.build(from)?, self.build(to)?];
                let (slot, inner) = self.running(x, inner)?;
                Ok(Node::Run(run, slot, Box::new(inner), limits))
            }
            (_, [x]) => match plain_function(name) {
                Some(function) => self.one(function, x),
                None => Err(format!("{name} is not for decimal values.")),
            },
            (_, [a, b]) => match pair_function(name) {
                Some(function) => Ok(Node::Two(function, Box::new(self.build(a)?), Box::new(self.build(b)?))),
                None => Err(format!("{name} is not for decimal values.")),
            },
            _ => Err(format!("{name} is not for decimal values.")),
        }
    }
}

impl Node {
    fn value(&self, slots: &mut [f64]) -> f64 {
        match self {
            Node::Value(value) => *value,
            Node::Slot(slot) => slots[*slot],
            Node::One(function, part) => function(part.value(slots)),
            Node::Two(function, a, b) => {
                let (a, b) = (a.value(slots), b.value(slots));
                // min, max and comparisons would hide that a part is missing.
                if a.is_nan() || b.is_nan() { f64::NAN } else { function(a, b) }
            }
            Node::When(condition, yes, no) => {
                let holds = condition.value(slots);
                if holds.is_nan() {
                    f64::NAN
                } else if holds != 0.0 {
                    yes.value(slots)
                } else {
                    no.value(slots)
                }
            }
            Node::Run(run, slot, inner, limits) => {
                let kept = slots[*slot];
                let limits: Vec<f64> = limits.iter().map(|limit| limit.value(slots)).collect();
                let mut at = |value: f64| {
                    slots[*slot] = value;
                    inner.value(slots)
                };
                let found = match run {
                    Run::Slope(times) => slope(&mut at, limits[0], *times),
                    Run::Integral => integral(&mut at, limits[0], limits[1]),
                    Run::Sum | Run::Product => {
                        let (from, to) = (limits[0], limits[1]);
                        if from != from.floor() || !(to - from < MOST_TERMS) {
                            f64::NAN
                        } else {
                            let terms = (0..=(to - from).floor() as i64).map(|step| at(from + step as f64));
                            if matches!(run, Run::Sum) { terms.sum() } else { terms.product() }
                        }
                    }
                };
                slots[*slot] = kept;
                found
            }
        }
    }
}

/// A derivative from values on both sides, made sharper by a second look from half as far.
pub fn slope(at: &mut dyn FnMut(f64) -> f64, x: f64, times: u32) -> f64 {
    let wide = [0.0, 1e-3, 3e-3, 1e-2, 3e-2][times.min(4) as usize] * x.abs().max(1.0);
    let mut plain = |step: f64| match times {
        1 => (at(x + step) - at(x - step)) / (2.0 * step),
        2 => (at(x + step) - 2.0 * at(x) + at(x - step)) / (step * step),
        3 => (at(x + 2.0 * step) - 2.0 * at(x + step) + 2.0 * at(x - step) - at(x - 2.0 * step)) / (2.0 * step.powi(3)),
        _ => (at(x + 2.0 * step) - 4.0 * at(x + step) + 6.0 * at(x) - 4.0 * at(x - step) + at(x - 2.0 * step)) / step.powi(4),
    };
    (4.0 * plain(wide / 2.0) - plain(wide)) / 3.0
}

const POINTS: [f64; 8] = [
    0.991_455_371_120_812_6, 0.949_107_912_342_758_5, 0.864_864_423_359_769_1, 0.741_531_185_599_394_4,
    0.586_087_235_467_691_1, 0.405_845_151_377_397_2, 0.207_784_955_007_898_47, 0.0,
];
const WEIGHTS: [f64; 8] = [
    0.022_935_322_010_529_224, 0.063_092_092_629_978_56, 0.104_790_010_322_250_18, 0.140_653_259_715_525_92,
    0.169_004_726_639_267_9, 0.190_350_578_064_785_4, 0.204_432_940_075_298_89, 0.209_482_141_084_727_82,
];
const FEWER: [f64; 4] = [0.129_484_966_168_869_7, 0.279_705_391_489_276_64, 0.381_830_050_505_118_93, 0.417_959_183_673_469_4];

/// An integral by Gauss and Kronrod, in halves until they agree.
pub fn integral(at: &mut dyn FnMut(f64) -> f64, from: f64, to: f64) -> f64 {
    if from.is_nan() || to.is_nan() {
        return f64::NAN;
    }
    if from == to {
        return 0.0;
    }
    if from > to {
        return -integral(at, to, from);
    }
    if from.is_infinite() || to.is_infinite() {
        // x = t/(1-t²) makes the infinite short.
        let place = |x: f64| if x.is_infinite() { x.signum() } else if x == 0.0 { 0.0 } else { (-1.0 + (1.0 + 4.0 * x * x).sqrt()) / (2.0 * x) };
        let mut inner = |t: f64| {
            let left = 1.0 - t * t;
            at(t / left) * (1.0 + t * t) / (left * left)
        };
        return adaptive(&mut inner, place(from), place(to));
    }
    adaptive(at, from, to)
}

fn adaptive(at: &mut dyn FnMut(f64) -> f64, from: f64, to: f64) -> f64 {
    fn rule(at: &mut dyn FnMut(f64) -> f64, from: f64, to: f64) -> (f64, f64) {
        let (middle, half) = ((from + to) / 2.0, (to - from) / 2.0);
        let (mut more, mut fewer) = (0.0, 0.0);
        for (place, (point, weight)) in POINTS.iter().zip(WEIGHTS).enumerate() {
            let value = if *point == 0.0 { at(middle) } else { at(middle - half * point) + at(middle + half * point) };
            more += weight * value;
            if place % 2 == 1 {
                fewer += FEWER[place / 2] * value;
            }
        }
        if !more.is_finite() {
            // A single point without a value, such as 0 for sin(x)/x, is gone in the halves.
            return (0.0, f64::INFINITY);
        }
        (more * half, (more - fewer).abs() * half)
    }
    let first = rule(at, from, to);
    let mut pieces = vec![(from, to, first.0, first.1)];
    for _ in 0..400 {
        let (sum, error) = pieces.iter().fold((0.0, 0.0), |(sum, error), piece| (sum + piece.2, error + piece.3));
        if !(error > 1e-11 * f64::abs(sum).max(1e-3)) {
            break;
        }
        let worst = (0..pieces.len()).max_by(|a, b| pieces[*a].3.total_cmp(&pieces[*b].3)).unwrap_or(0);
        let (from, to, ..) = pieces.swap_remove(worst);
        let middle = (from + to) / 2.0;
        if middle <= from || middle >= to {
            return f64::NAN;
        }
        for (from, to) in [(from, middle), (middle, to)] {
            let (value, error) = rule(at, from, to);
            pieces.push((from, to, value, error));
        }
    }
    let (sum, error) = pieces.iter().fold((0.0, 0.0), |(sum, error), piece| (sum + piece.2, error + piece.3));
    // One that never settles has no value, such as 1/x from 0.
    if error > 1e-4 * f64::abs(sum).max(1e-3) { f64::NAN } else { sum }
}

/// A number as a calculator shows it, with at most this many digits.
pub fn show(value: f64, digits: usize) -> String {
    if value.is_nan() {
        return "undefined".to_string();
    }
    if value.is_infinite() {
        return if value > 0.0 { "∞".to_string() } else { "−∞".to_string() };
    }
    if value == 0.0 {
        return "0".to_string();
    }
    let digits = digits.clamp(1, 17);
    let written = format!("{:.*e}", digits - 1, value);
    let (number, exponent) = written.split_once('e').unwrap_or((&written, "0"));
    let exponent: i32 = exponent.parse().unwrap_or(0);
    let trim = |text: &str| {
        if text.contains('.') { text.trim_end_matches('0').trim_end_matches('.').to_string() } else { text.to_string() }
    };
    let text = if exponent < -5 || exponent >= digits as i32 {
        format!("{}E{exponent}", trim(number))
    } else {
        trim(&format!("{:.*}", (digits as i32 - 1 - exponent).max(0) as usize, value))
    };
    text.replace('-', "−")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::abacus::expr::parse;

    fn memory() -> Memory {
        let tree = |text: &str| parse(text, &|name: &str| matches!(name, "f" | "g")).unwrap();
        Memory {
            values: [("a".to_string(), tree("3")), ("loop".to_string(), tree("loop+1"))].into(),
            functions: [
                ("f".to_string(), (vec!["x".to_string()], tree("x^2+a"))),
                ("g".to_string(), (vec!["x".to_string()], tree("g(x)+1"))),
            ]
            .into(),
        }
    }

    fn value(text: &str) -> f64 {
        let memory = memory();
        let expr = parse(text, &|name: &str| memory.functions.contains_key(name)).unwrap();
        Formula::new(&expr, &["x"], &memory, Angle::Radian).unwrap().at(&[2.0])
    }

    #[test]
    fn values_are_right() {
        for (text, wanted) in [
            ("2+3*4", 14.0),
            ("f(x+1)", 12.0),
            ("f(f(1))", 19.0),
            ("sin(30°)", 0.5),
            ("(-8)^(1/3)", -2.0),
            ("(-8)^(2/3)", 4.0),
            ("log(1000)+log(8,2)", 6.0),
            ("10!", 3628800.0),
            ("gamma(1/2)^2", std::f64::consts::PI),
            ("mod(-7,3)", 2.0),
            ("gcd(12,18)+lcm(4,6)", 18.0),
            ("ncr(5,2)+npr(5,2)", 30.0),
            ("when(x>1,10,20)", 10.0),
            ("sum(n^2,n,1,10)", 385.0),
            ("product(n,n,1,5)", 120.0),
            ("integrate(t^2,t,0,3)", 9.0),
            ("integrate(e^(-t^2),t,-∞,∞)^2", std::f64::consts::PI),
            ("integrate(1/√(t),t,0,1)", 2.0),
            ("integrate(sin(t)/t,t,-1,1)", 1.892_166_140_734_366),
            ("diff(x^3,x)", 12.0),
            ("diff(x^3,x,2)", 12.0),
            ("diff(x^3,x,3)", 6.0),
            ("erf(1)", 0.842_700_792_949_714_9),
            ("erf(3)", 0.999_977_909_503_001_4),
            ("normcdf(-1,1)", 0.682_689_492_137_085_9),
            ("root(27,3)", 3.0),
            ("sum(sum(n*m,m,1,3),n,1,3)", 36.0),
        ] {
            let found = value(text);
            assert!((found - wanted).abs() < 1e-7 * wanted.abs().max(1.0), "{text} is {found}");
        }
        for text in ["√(-1)", "0/0", "ln(-1)", "(-1)!", "integrate(1/t,t,0,1)", "(-2)^(1/2)", "x^2|x>5", "max(√(-1),1)"] {
            assert!(value(text).is_nan(), "{text} is {}", value(text));
        }
    }

    #[test]
    fn degrees_count_both_ways() {
        let memory = Memory::default();
        let at = |text: &str| {
            let expr = parse(text, &|_: &str| false).unwrap();
            Formula::new(&expr, &[], &memory, Angle::Degree).unwrap().at(&[])
        };
        assert!((at("sin(30)") - 0.5).abs() < 1e-12);
        assert!((at("sin(30°)") - 0.5).abs() < 1e-12);
        assert!((at("atan(1)") - 45.0).abs() < 1e-12);
    }

    #[test]
    fn what_cannot_be_a_number_says_so() {
        let memory = memory();
        let error = |text: &str| {
            let expr = parse(text, &|name: &str| memory.functions.contains_key(name)).unwrap();
            Formula::new(&expr, &["x"], &memory, Angle::Radian).unwrap_err()
        };
        assert_eq!(error("x+q"), "q has no value.");
        assert_eq!(error("g(1)"), "This calls itself.");
        assert_eq!(error("loop"), "This calls itself.");
        assert_eq!(error("f(1,2)"), "f takes 1 values.");
        assert_eq!(error("{1,2}"), "This has no single value.");
    }

    #[test]
    fn numbers_read_like_on_a_calculator() {
        for (value, digits, text) in [
            (0.1 + 0.2, 12, "0.3"),
            (1.0 / 3.0, 6, "0.333333"),
            (-2.5, 12, "−2.5"),
            (1e12, 12, "1E12"),
            (123_456_789_012.0, 12, "123456789012"),
            (0.000_012_5, 12, "0.0000125"),
            (1.25e-7, 12, "1.25E−7"),
            (999_999.5, 6, "1E6"),
            (100.0, 12, "100"),
            (f64::INFINITY, 12, "∞"),
            (f64::NAN, 12, "undefined"),
        ] {
            assert_eq!(show(value, digits), text);
        }
    }
}
