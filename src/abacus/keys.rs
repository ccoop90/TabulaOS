//! The keys of both calculators.

use super::pocket::{Key as PocketKey, Sign};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    Pocket(PocketKey),
    /// Puts a text where the cursor is.
    Put(&'static str),
    Enter,
    /// Enter, with a decimal answer.
    Near,
    Back,
    Left,
    Right,
    Clear,
    Page(Page),
    /// Capital letters for one letter.
    Shift,
    /// The list of all functions.
    Catalog,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Page {
    #[default]
    Numbers,
    Functions,
    Algebra,
    Letters,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Digit,
    Sign,
    Quiet,
    Main,
    /// The page that is open.
    Open,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Key {
    pub label: &'static str,
    pub act: Act,
    pub tone: Tone,
    /// How many columns it takes.
    pub wide: f64,
}

const fn digit(label: &'static str) -> Key {
    Key { label, act: Act::Put(label), tone: Tone::Digit, wide: 1.0 }
}

const fn sign(label: &'static str, put: &'static str) -> Key {
    Key { label, act: Act::Put(put), tone: Tone::Sign, wide: 1.0 }
}

/// A key whose label is not what it writes.
const fn quiet(label: &'static str, put: &'static str) -> Key {
    Key { label, act: Act::Put(put), tone: Tone::Quiet, wide: 1.0 }
}

const fn act(label: &'static str, act: Act, tone: Tone) -> Key {
    Key { label, act, tone, wide: 1.0 }
}

const fn pocket(label: &'static str, key: PocketKey, tone: Tone) -> Key {
    Key { label, act: Act::Pocket(key), tone, wide: 1.0 }
}

const fn number(label: &'static str, number: u8) -> Key {
    pocket(label, PocketKey::Digit(number), Tone::Digit)
}

pub const POCKET: &[&[Key]] = &[
    &[
        pocket("MC", PocketKey::MemoryClear, Tone::Quiet),
        pocket("MR", PocketKey::MemoryRecall, Tone::Quiet),
        pocket("M−", PocketKey::MemorySubtract, Tone::Quiet),
        pocket("M+", PocketKey::MemoryAdd, Tone::Quiet),
    ],
    &[
        pocket("C", PocketKey::Clear, Tone::Sign),
        pocket("CE", PocketKey::ClearEntry, Tone::Sign),
        pocket("√", PocketKey::Root, Tone::Sign),
        pocket("÷", PocketKey::Sign(Sign::Over), Tone::Sign),
    ],
    &[number("7", 7), number("8", 8), number("9", 9), pocket("×", PocketKey::Sign(Sign::Times), Tone::Sign)],
    &[number("4", 4), number("5", 5), number("6", 6), pocket("−", PocketKey::Sign(Sign::Minus), Tone::Sign)],
    &[number("1", 1), number("2", 2), number("3", 3), pocket("+", PocketKey::Sign(Sign::Plus), Tone::Sign)],
    &[
        number("0", 0),
        pocket(".", PocketKey::Point, Tone::Digit),
        pocket("±", PocketKey::Negate, Tone::Digit),
        pocket("%", PocketKey::Percent, Tone::Sign),
    ],
    &[
        pocket("⌫", PocketKey::Back, Tone::Quiet),
        Key { label: "=", act: Act::Pocket(PocketKey::Equals), tone: Tone::Main, wide: 3.0 },
    ],
];

const fn page(label: &'static str, page: Page) -> Key {
    act(label, Act::Page(page), Tone::Quiet)
}

const PAGES: &[Key] = &[
    page("123", Page::Numbers),
    page("F(X)", Page::Functions),
    page("ALG", Page::Algebra),
    page("ABC", Page::Letters),
    act("‹", Act::Left, Tone::Quiet),
    act("›", Act::Right, Tone::Quiet),
    act("⌫", Act::Back, Tone::Quiet),
];

const ENTER: Key = act("ENTER", Act::Enter, Tone::Main);

const NUMBERS: &[&[Key]] = &[
    PAGES,
    &[digit("x"), digit("y"), sign("(", "("), sign(")", ")"), sign(",", ","), sign("=", "=")],
    &[quiet("sin", "sin("), quiet("cos", "cos("), quiet("tan", "tan("), quiet("ln", "ln("), sign("√", "√("), sign("^", "^")],
    &[digit("7"), digit("8"), digit("9"), sign("÷", "÷"), digit("π"), digit("e")],
    &[digit("4"), digit("5"), digit("6"), sign("×", "×"), sign("x²", "²"), digit("i")],
    &[digit("1"), digit("2"), digit("3"), sign("−", "−"), sign("→", "→"), quiet("ANS", "ans")],
    &[digit("0"), digit("."), quiet("EE", "E"), sign("+", "+"), act("≈", Act::Near, Tone::Sign), ENTER],
];

const FUNCTIONS: &[&[Key]] = &[
    PAGES,
    &[quiet("asin", "asin("), quiet("acos", "acos("), quiet("atan", "atan("), digit("t"), digit("θ"), digit("n")],
    &[quiet("sinh", "sinh("), quiet("cosh", "cosh("), quiet("tanh", "tanh("), quiet("log", "log("), quiet("e^", "e^("), quiet("root", "root(")],
    &[quiet("abs", "abs("), quiet("round", "round("), quiet("floor", "floor("), quiet("mod", "mod("), quiet("gcd", "gcd("), quiet("lcm", "lcm(")],
    &[quiet("nCr", "ncr("), quiet("nPr", "npr("), quiet("rand", "rand("), sign("!", "!"), sign("%", "%"), sign("°", "°")],
    &[sign("{", "{"), sign("}", "}"), sign("[", "["), sign("]", "]"), sign(";", ";"), digit("∞")],
    &[sign("<", "<"), sign(">", ">"), sign("≤", "≤"), sign("≥", "≥"), sign("|", "|"), act("CLEAR", Act::Clear, Tone::Sign)],
];

const ALGEBRA: &[&[Key]] = &[
    PAGES,
    &[quiet("solve", "solve("), quiet("csolve", "csolve("), quiet("nsolve", "nsolve("), quiet("zeros", "zeros(")],
    &[quiet("factor", "factor("), quiet("expand", "expand("), quiet("simplify", "simplify("), quiet("partfrac", "partfrac(")],
    &[quiet("d/dx", "diff("), quiet("∫", "∫("), quiet("lim", "limit("), quiet("Σ", "Σ(")],
    &[quiet("taylor", "taylor("), quiet("tangent", "tangent("), quiet("desolve", "desolve("), quiet("y'", "y'")],
    &[quiet("det", "det("), quiet("inv", "inv("), quiet("rref", "rref("), quiet("eigenvals", "eigenvals(")],
    &[quiet("convert", "convert("), quiet("seq", "seq("), act("CATALOG", Act::Catalog, Tone::Sign), ENTER],
];

const LETTERS: &[&[Key]] = &[
    PAGES,
    &[digit("q"), digit("w"), digit("e"), digit("r"), digit("t"), digit("y"), digit("u"), digit("i"), digit("o"), digit("p")],
    &[digit("a"), digit("s"), digit("d"), digit("f"), digit("g"), digit("h"), digit("j"), digit("k"), digit("l"), digit("θ")],
    &[act("⇧", Act::Shift, Tone::Sign), digit("z"), digit("x"), digit("c"), digit("v"), digit("b"), digit("n"), digit("m"), sign("'", "'"), sign("_", "_")],
    &[sign("(", "("), sign(")", ")"), sign("[", "["), sign("]", "]"), sign(":=", ":="), sign("=", "="), sign(",", ",")],
    &[sign("and", " and "), sign("or", " or "), sign("≠", "≠"), sign(":", ":"), Key { wide: 2.0, ..ENTER }],
];

pub fn of_page(page: Page) -> &'static [&'static [Key]] {
    match page {
        Page::Numbers => NUMBERS,
        Page::Functions => FUNCTIONS,
        Page::Algebra => ALGEBRA,
        Page::Letters => LETTERS,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::abacus::{catalog, expr};

    #[test]
    fn every_key_writes_something_that_can_be_read() {
        for page in [Page::Numbers, Page::Functions, Page::Algebra, Page::Letters] {
            for key in of_page(page).iter().copied().flatten() {
                let Act::Put(text) = key.act else {
                    continue;
                };
                if let Some(name) = text.strip_suffix('(').filter(|name| name.chars().all(|sign| sign.is_ascii_alphabetic())) {
                    assert!(name.is_empty() || catalog::find(name).is_some(), "{name}");
                }
                // At least its signs are known, whether or not it is a whole expression.
                let error = expr::parse(text, &|_: &str| false).err().unwrap_or_default();
                assert!(!error.contains("means nothing") || matches!(text, "'"), "{text}: {error}");
            }
        }
    }
}
