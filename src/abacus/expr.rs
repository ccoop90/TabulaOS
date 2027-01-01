//! The language of Abacus: what can be typed, as a tree, and back as text.

use super::catalog;
use serde_json::{json, Value};

/// Everything but numbers, names, lists and texts is a call, also of an operator: `a+b` is `+` of two.
#[derive(Clone, Debug, PartialEq)]
pub enum Expr {
    Number(String),
    Name(String),
    Text(String),
    List(Vec<Expr>),
    Call(String, Vec<Expr>),
}

use Expr::{Call, List, Name, Number, Text};

/// Brackets inside one another, as deep as anybody types and no deeper than the stack allows.
const DEEPEST: usize = 120;

pub fn call(name: &str, parts: Vec<Expr>) -> Expr {
    Call(name.to_string(), parts)
}

pub fn name(text: &str) -> Expr {
    Name(text.to_string())
}

#[derive(Clone, Debug, PartialEq)]
enum Token {
    Number(String),
    Name(String),
    Sign(&'static str),
}

/// Longer signs come first. The second text is what the sign means.
const SIGNS: [(&str, &str); 44] = [
    (":=", ":="),
    ("<=", "<="),
    (">=", ">="),
    ("!=", "!="),
    ("/=", "!="),
    ("->", "->"),
    ("→", "->"),
    ("≤", "<="),
    ("≥", ">="),
    ("≠", "!="),
    ("+", "+"),
    ("-", "-"),
    ("−", "-"),
    ("*", "*"),
    ("×", "*"),
    ("·", "*"),
    ("/", "/"),
    ("÷", "/"),
    ("^", "^"),
    ("²", "²"),
    ("³", "³"),
    ("(", "("),
    (")", ")"),
    ("[", "["),
    ("]", "]"),
    ("{", "{"),
    ("}", "}"),
    (",", ","),
    (";", ";"),
    ("=", "="),
    ("<", "<"),
    (">", ">"),
    ("|", "|"),
    ("!", "!"),
    ("%", "%"),
    ("°", "°"),
    ("√", "√"),
    ("∫", "∫"),
    ("Σ", "Σ"),
    ("∑", "Σ"),
    ("Π", "Π"),
    ("∞", "∞"),
    ("π", "π"),
    (":", ":"),
];

fn is_letter(sign: char) -> bool {
    (sign.is_alphabetic() || sign == '_') && !"ΣΠπ".contains(sign)
}

fn tokens(text: &str) -> Result<Vec<Token>, String> {
    let mut found = Vec::new();
    let mut rest = text;
    while let Some(first) = rest.chars().next() {
        if first.is_whitespace() {
            rest = &rest[first.len_utf8()..];
            continue;
        }
        if first.is_ascii_digit() || first == '.' {
            let length = number_length(rest);
            if length == 1 && first == '.' {
                return Err("A point needs digits.".to_string());
            }
            found.push(Token::Number(rest[..length].to_string()));
            rest = &rest[length..];
            continue;
        }
        if is_letter(first) {
            let end = rest.find(|sign: char| !is_letter(sign) && !sign.is_ascii_digit()).unwrap_or(rest.len());
            // y' is the derivative of y.
            let primes = rest[end..].chars().take_while(|sign| *sign == '\'').count();
            found.push(Token::Name(rest[..end + primes].to_string()));
            rest = &rest[end + primes..];
            continue;
        }
        let Some((typed, sign)) = SIGNS.iter().find(|(typed, _)| rest.starts_with(typed)) else {
            return Err(format!("{first} means nothing here."));
        };
        found.push(Token::Sign(sign));
        rest = &rest[typed.len()..];
    }
    Ok(found)
}

/// 12, 1.5, .5, 6.02E23
fn number_length(text: &str) -> usize {
    let bytes = text.as_bytes();
    let digits = |mut at: usize| {
        while bytes.get(at).is_some_and(u8::is_ascii_digit) {
            at += 1;
        }
        at
    };
    let mut end = digits(0);
    if bytes.get(end) == Some(&b'.') {
        end = digits(end + 1);
    }
    if bytes.get(end) == Some(&b'E') {
        let signed = end + 1 + usize::from(matches!(bytes.get(end + 1), Some(b'-' | b'+')));
        if digits(signed) > signed {
            end = digits(signed);
        }
    }
    end
}

/// Which names are functions, besides those of the catalog.
pub trait Known {
    fn is_function(&self, name: &str) -> bool;
}

impl<F: Fn(&str) -> bool> Known for F {
    fn is_function(&self, name: &str) -> bool {
        self(name)
    }
}

struct Parser<'a> {
    tokens: Vec<Token>,
    at: usize,
    depth: usize,
    known: &'a dyn Known,
}

pub fn parse(text: &str, known: &dyn Known) -> Result<Expr, String> {
    let mut parser = Parser { tokens: tokens(text)?, at: 0, depth: 0, known };
    if parser.tokens.is_empty() {
        return Err("Nothing was entered.".to_string());
    }
    let found = parser.statement()?;
    match parser.peek() {
        None => Ok(found),
        Some(token) => Err(unexpected(Some(token))),
    }
}

fn unexpected(token: Option<&Token>) -> String {
    match token {
        None => "Something is missing at the end.".to_string(),
        Some(Token::Number(text) | Token::Name(text)) => format!("{text} does not fit where it is."),
        Some(Token::Sign(")")) => "There is a ) too many, or something missing before it.".to_string(),
        Some(Token::Sign(sign)) => format!("{sign} does not fit where it is."),
    }
}

impl Parser<'_> {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.at)
    }

    fn sign(&self) -> &'static str {
        match self.peek() {
            Some(Token::Sign(sign)) => sign,
            _ => "",
        }
    }

    fn take(&mut self, sign: &str) -> bool {
        let here = self.sign() == sign;
        self.at += usize::from(here);
        here
    }

    fn close(&mut self, sign: &str) -> Result<(), String> {
        // What is open at the end closes by itself, as on a calculator.
        if self.take(sign) || self.peek().is_none() {
            return Ok(());
        }
        Err(unexpected(self.peek()))
    }

    fn is_function(&self, name: &str) -> bool {
        catalog::find(name).is_some() || self.known.is_function(name)
    }

    fn statement(&mut self) -> Result<Expr, String> {
        let first = self.with()?;
        if self.take("->") {
            let target = self.with()?;
            return Ok(call("store", vec![first, target]));
        }
        if self.take(":=") {
            let value = self.with()?;
            return Ok(call("store", vec![value, first]));
        }
        Ok(first)
    }

    fn with(&mut self) -> Result<Expr, String> {
        let mut left = self.either()?;
        while self.take("|") {
            left = call("|", vec![left, self.either()?]);
        }
        Ok(left)
    }

    fn word(&mut self, word: &str) -> bool {
        let here = matches!(self.peek(), Some(Token::Name(name)) if name == word);
        self.at += usize::from(here);
        here
    }

    fn either(&mut self) -> Result<Expr, String> {
        let mut left = self.both()?;
        while self.word("or") {
            left = call("or", vec![left, self.both()?]);
        }
        Ok(left)
    }

    fn both(&mut self) -> Result<Expr, String> {
        let mut left = self.relation()?;
        while self.word("and") {
            left = call("and", vec![left, self.relation()?]);
        }
        Ok(left)
    }

    fn relation(&mut self) -> Result<Expr, String> {
        if self.word("not") {
            return Ok(call("not", vec![self.relation()?]));
        }
        let first = self.sum()?;
        let mut found: Option<Expr> = None;
        let mut left = first.clone();
        while let sign @ ("=" | "!=" | "<" | "<=" | ">" | ">=") = self.sign() {
            self.at += 1;
            let right = self.sum()?;
            let one = call(sign, vec![left, right.clone()]);
            // 0<x<1 is two relations.
            found = Some(match found {
                Some(before) => call("and", vec![before, one]),
                None => one,
            });
            left = right;
        }
        Ok(found.unwrap_or(first))
    }

    fn sum(&mut self) -> Result<Expr, String> {
        let mut left = self.product()?;
        while let sign @ ("+" | "-") = self.sign() {
            self.at += 1;
            left = call(sign, vec![left, self.product()?]);
        }
        Ok(left)
    }

    fn product(&mut self) -> Result<Expr, String> {
        let mut left = self.signed()?;
        loop {
            match self.sign() {
                sign @ ("*" | "/") => {
                    self.at += 1;
                    left = call(sign, vec![left, self.signed()?]);
                }
                _ if self.goes_on() => left = call("*", vec![left, self.power()?]),
                _ => return Ok(left),
            }
        }
    }

    /// Whether a factor follows without a sign between: 2x, 3(x+1), xπ.
    fn goes_on(&self) -> bool {
        match self.peek() {
            Some(Token::Name(name)) => !matches!(name.as_str(), "and" | "or" | "not"),
            Some(Token::Number(_)) => !matches!(self.tokens.get(self.at.wrapping_sub(1)), Some(Token::Number(_))),
            // The rows of [[1,2][3,4]] are not multiplied.
            Some(Token::Sign("[")) => !matches!(self.tokens.get(self.at.wrapping_sub(1)), Some(Token::Sign("]"))),
            Some(Token::Sign(sign)) => matches!(*sign, "(" | "{" | "√" | "∫" | "Σ" | "Π" | "∞" | "π"),
            None => false,
        }
    }

    fn signed(&mut self) -> Result<Expr, String> {
        self.deeper(|parser| {
            if parser.take("-") {
                return Ok(call("neg", vec![parser.signed()?]));
            }
            if parser.take("+") {
                return parser.signed();
            }
            parser.power()
        })
    }

    fn deeper(&mut self, work: impl FnOnce(&mut Self) -> Result<Expr, String>) -> Result<Expr, String> {
        if self.depth >= DEEPEST {
            return Err("This is nested too deeply.".to_string());
        }
        self.depth += 1;
        let found = work(self);
        self.depth -= 1;
        found
    }

    fn power(&mut self) -> Result<Expr, String> {
        let base = self.postfix()?;
        if self.take("^") {
            // 2^-3 and 2^3^2, which is 2^9.
            let exponent = self.signed()?;
            return Ok(call("^", vec![base, exponent]));
        }
        Ok(base)
    }

    fn postfix(&mut self) -> Result<Expr, String> {
        let mut inner = self.primary()?;
        loop {
            inner = match self.sign() {
                "!" => call("!", vec![inner]),
                "%" => call("/", vec![inner, Number("100".into())]),
                "°" => call("°", vec![inner]),
                "²" => call("^", vec![inner, Number("2".into())]),
                "³" => call("^", vec![inner, Number("3".into())]),
                _ => return Ok(inner),
            };
            self.at += 1;
        }
    }

    fn list(&mut self, end: &str) -> Result<Vec<Expr>, String> {
        let mut parts = Vec::new();
        if self.take(end) {
            return Ok(parts);
        }
        loop {
            parts.push(self.with()?);
            if !self.take(",") {
                self.close(end)?;
                return Ok(parts);
            }
        }
    }

    fn primary(&mut self) -> Result<Expr, String> {
        let Some(token) = self.peek().cloned() else {
            return Err(unexpected(None));
        };
        self.at += 1;
        match token {
            Token::Number(text) => Ok(Number(text)),
            Token::Name(text) => self.named(text),
            Token::Sign("π") => Ok(name("π")),
            Token::Sign("∞") => Ok(name("∞")),
            Token::Sign("√") => {
                let inner = self.deeper(Self::postfix)?;
                Ok(call("sqrt", vec![inner]))
            }
            Token::Sign(sign @ ("∫" | "Σ" | "Π")) => {
                let function = match sign {
                    "∫" => "integrate",
                    "Σ" => "sum",
                    _ => "product",
                };
                if !self.take("(") {
                    return Err(format!("{sign} needs its parts in brackets."));
                }
                let parts = self.deeper(|parser| Ok(List(parser.list(")")?)))?;
                let List(parts) = parts else { unreachable!() };
                Ok(Call(function.to_string(), parts))
            }
            Token::Sign("(") => {
                let parts = self.deeper(|parser| Ok(List(parser.list(")")?)))?;
                let List(mut parts) = parts else { unreachable!() };
                match parts.len() {
                    0 => Err("There is nothing in the brackets.".to_string()),
                    1 => Ok(parts.remove(0)),
                    _ => Ok(Call("point".to_string(), parts)),
                }
            }
            Token::Sign("{") => self.deeper(|parser| Ok(List(parser.list("}")?))),
            Token::Sign("[") => self.deeper(Self::matrix),
            token => Err(unexpected(Some(&token))),
        }
    }

    /// [1,2;3,4], and [[1,2],[3,4]] or [[1,2][3,4]] as others write it.
    fn matrix(&mut self) -> Result<Expr, String> {
        let mut rows = vec![Vec::new()];
        loop {
            if self.take("]") || self.peek().is_none() {
                break;
            }
            let part = self.with()?;
            if let Some(row) = rows.last_mut() {
                row.push(part);
            }
            if self.take(";") {
                rows.push(Vec::new());
            } else if !self.take(",") && self.sign() != "[" {
                self.close("]")?;
                break;
            }
        }
        if rows.len() == 1 {
            return Ok(List(rows.remove(0)));
        }
        Ok(List(rows.into_iter().map(List).collect()))
    }

    fn named(&mut self, text: String) -> Result<Expr, String> {
        if text == "pi" {
            return Ok(name("π"));
        }
        if matches!(text.as_str(), "and" | "or" | "not") {
            return Err(format!("{text} does not fit where it is."));
        }
        if self.sign() != "(" {
            return Ok(Name(text));
        }
        if self.is_function(&text) {
            self.at += 1;
            let parts = self.deeper(|parser| Ok(List(parser.list(")")?)))?;
            let List(parts) = parts else { unreachable!() };
            return Ok(Call(text, parts));
        }
        // xsin(x) is x times sin(x).
        for (at, _) in text.char_indices().skip(1) {
            if self.is_function(&text[at..]) {
                self.at -= 1;
                self.tokens[self.at] = Token::Name(text[at..].to_string());
                return Ok(Name(text[..at].to_string()));
            }
        }
        // f(x):=… and the like name a function that does not exist yet.
        if self.defines_function() {
            self.at += 1;
            let parts = self.list(")")?;
            return Ok(Call(text, parts));
        }
        if text.chars().count() > 2 {
            return Err(format!("There is no function {text}."));
        }
        Ok(Name(text))
    }

    /// Whether the brackets ahead are followed by the sign of a definition, or come at the end of one.
    fn defines_function(&self) -> bool {
        let mut depth = 0;
        for (at, token) in self.tokens.iter().enumerate().skip(self.at) {
            match token {
                Token::Sign("(") => depth += 1,
                Token::Sign(")") => {
                    depth -= 1;
                    if depth == 0 {
                        let after = matches!(self.tokens.get(at + 1), Some(Token::Sign(":=")));
                        let before = self.at >= 2 && matches!(self.tokens[self.at - 2], Token::Sign("->"));
                        return after || before && at + 1 == self.tokens.len();
                    }
                }
                _ => {}
            }
        }
        false
    }
}

/// How tightly the signs bind. Higher is tighter.
fn strength(expr: &Expr) -> u8 {
    match expr {
        Call(name, _) => match name.as_str() {
            "store" => 0,
            "|" => 1,
            "or" => 2,
            "and" => 3,
            "not" | "=" | "!=" | "<" | "<=" | ">" | ">=" => 4,
            "+" | "-" => 5,
            "neg" => 6,
            "*" | "/" => 7,
            "^" => 8,
            "!" | "°" => 9,
            _ => 10,
        },
        Number(text) if text.starts_with('-') => 6,
        // 2E5^2 would be read well, but not seen well.
        Number(text) if text.contains('E') => 7,
        _ => 10,
    }
}

/// The sign that is shown for an operator of two parts.
pub fn sign_of(name: &str) -> Option<&'static str> {
    Some(match name {
        "+" => "+",
        "-" => "−",
        "*" => "·",
        "/" => "/",
        "^" => "^",
        "=" => "=",
        "!=" => "≠",
        "<" => "<",
        "<=" => "≤",
        ">" => ">",
        ">=" => "≥",
        "|" => "|",
        "and" => " and ",
        "or" => " or ",
        _ => return None,
    })
}

/// Which parts of an operator need brackets around them.
pub fn needs_brackets(parent: &str, place: usize, part: &Expr) -> bool {
    let inner = strength(part);
    match (parent, place) {
        ("+", 0) | ("-", 0) => inner < 5,
        ("+", _) => inner < 5,
        ("-", _) => inner < 7 && !matches!(part, Call(name, _) if name == "*"),
        ("*", 0) => inner < 6,
        ("*", _) => inner < 7 || inner == 7 && matches!(part, Call(name, _) if name == "/"),
        ("/", 0) => inner < 6,
        ("/", _) => inner < 8,
        ("^", 0) => inner < 9,
        // 2^−3, but 2^(−a·b).
        ("^", _) => match part {
            Call(name, of) if name == "neg" => of.first().is_none_or(|of| strength(of) < 8),
            _ => inner < 8 && !matches!(part, Number(text) if text.starts_with('-') && !text.contains('E')),
        },
        ("neg", _) => inner < 7,
        ("!" | "°", _) => inner < 9,
        ("=" | "!=" | "<" | "<=" | ">" | ">=", _) => inner < 5,
        ("and", _) => inner < 3,
        ("or", _) => inner < 2,
        ("|", 0) => inner < 1,
        ("|", _) => inner < 2,
        ("not", _) => inner < 4,
        _ => false,
    }
}

/// Whether a product reads well without a sign: 2x, 3√(2), but not 2·3 or x·(y).
pub fn joins(left: &Expr, right: &Expr) -> bool {
    let number = matches!(left, Number(text) if !text.contains('E'));
    let plain = match right {
        // 2e3 is not 2000.
        Name(_) => true,
        Call(name, parts) if name == "^" => matches!(parts.first(), Some(Name(_))),
        Call(name, _) => sign_of(name).is_none() && !matches!(name.as_str(), "neg" | "!" | "°" | "not"),
        _ => false,
    };
    number && plain
}

impl Expr {
    pub fn to_json(&self) -> Value {
        let all = |first: &str, parts: &[Expr]| {
            let mut list = vec![json!(first)];
            list.extend(parts.iter().map(Expr::to_json));
            Value::Array(list)
        };
        match self {
            Number(text) => json!(["#", text]),
            Name(text) => json!(["$", text]),
            Text(text) => json!(["\"", text]),
            List(parts) => all("[]", parts),
            Call(name, parts) => all(name, parts),
        }
    }

    pub fn from_json(value: &Value) -> Option<Self> {
        let parts = value.as_array()?;
        let first = parts.first()?.as_str()?;
        let text = || Some(parts.get(1)?.as_str()?.to_string());
        let rest = || parts[1..].iter().map(Expr::from_json).collect::<Option<Vec<_>>>();
        Some(match first {
            "#" => Number(text()?),
            "$" => Name(text()?),
            "\"" => Text(text()?),
            "[]" => List(rest()?),
            name => Call(name.to_string(), rest()?),
        })
    }

    /// The rows of a matrix: a list of lists of the same length.
    pub fn rows(&self) -> Option<Vec<&[Expr]>> {
        let List(rows) = self else {
            return None;
        };
        let rows: Option<Vec<&[Expr]>> = rows
            .iter()
            .map(|row| match row {
                List(row) => Some(row.as_slice()),
                _ => None,
            })
            .collect();
        rows.filter(|rows| rows.first().is_some_and(|first| !first.is_empty() && rows.iter().all(|row| row.len() == first.len())))
    }

    pub fn has(&self, wanted: &str) -> bool {
        match self {
            Name(name) => name == wanted,
            List(parts) => parts.iter().any(|part| part.has(wanted)),
            Call(name, parts) => name == wanted || parts.iter().any(|part| part.has(wanted)),
            _ => false,
        }
    }

    /// The same with other expressions in the place of some names.
    pub fn with_names(&self, values: &[(String, Expr)]) -> Expr {
        let all = |parts: &[Expr]| parts.iter().map(|part| part.with_names(values)).collect();
        match self {
            Name(name) => values.iter().find(|(known, _)| known == name).map_or_else(|| self.clone(), |(_, value)| value.clone()),
            List(parts) => List(all(parts)),
            Call(name, parts) => Call(name.clone(), all(parts)),
            _ => self.clone(),
        }
    }
}

impl std::fmt::Display for Expr {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let listed = |parts: &[Expr]| parts.iter().map(Expr::to_string).collect::<Vec<_>>().join(", ");
        match self {
            Number(text) => write!(out, "{}", text.replace('-', "−")),
            Name(text) => write!(out, "{text}"),
            Text(text) => write!(out, "{text}"),
            List(parts) => match self.rows() {
                Some(rows) => write!(out, "[{}]", rows.iter().map(|row| listed(row)).collect::<Vec<_>>().join("; ")),
                None => write!(out, "{{{}}}", listed(parts)),
            },
            Call(name, parts) => {
                let part = |place: usize| {
                    let text = parts[place].to_string();
                    if needs_brackets(name, place, &parts[place]) { format!("({text})") } else { text }
                };
                match (name.as_str(), parts.len()) {
                    ("neg", 1) => write!(out, "−{}", part(0)),
                    ("not", 1) => write!(out, "not {}", part(0)),
                    ("!" | "°", 1) => write!(out, "{}{name}", part(0)),
                    ("store", 2) => write!(out, "{} → {}", parts[0], parts[1]),
                    ("point", _) => write!(out, "({})", listed(parts)),
                    ("sqrt", 1) => write!(out, "√({})", parts[0]),
                    ("*", 2) if joins(&parts[0], &parts[1]) => write!(out, "{}{}", part(0), part(1)),
                    (_, 2) if sign_of(name).is_some() => write!(out, "{}{}{}", part(0), sign_of(name).unwrap_or_default(), part(1)),
                    _ => write!(out, "{name}({})", listed(parts)),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str) -> String {
        parse(text, &|name: &str| name == "f").map_or_else(|error| format!("! {error}"), |expr| expr.to_string())
    }

    fn tree(text: &str) -> Expr {
        parse(text, &|_: &str| false).unwrap()
    }

    #[test]
    fn signs_bind_as_in_writing() {
        for (typed, shown) in [
            ("2+3*4", "2+3·4"),
            ("(2+3)*4", "(2+3)·4"),
            ("-2^2", "−2^2"),
            ("(-2)^2", "(−2)^2"),
            ("2^3^2", "2^3^2"),
            ("(2^3)^2", "(2^3)^2"),
            ("2^-3", "2^−3"),
            ("a-(b-c)", "a−(b−c)"),
            ("a-b-c", "a−b−c"),
            ("a/(b*c)", "a/(b·c)"),
            ("1/2x", "1/2·x"),
            ("2x(x+1)", "2x·(x+1)"),
            ("xsin(x)", "x·sin(x)"),
            ("2sin(x)cos(x)", "2sin(x)·cos(x)"),
            ("√2x", "√(2)·x"),
            ("x²+1", "x^2+1"),
            ("5!/3!", "5!/3!"),
            ("0<x<=1", "0<x and x≤1"),
            ("x^2|x=3", "x^2|x=3"),
            ("3→a", "3 → a"),
            ("f(x+1)", "f(x+1)"),
            ("g(x):=x^2", "x^2 → g(x)"),
            ("x^2→g(x)", "x^2 → g(x)"),
            ("x(x+1)", "x·(x+1)"),
            ("50%", "50/100"),
            ("sin(30°", "sin(30°)"),
            ("y''+y=0", "y''+y=0"),
            ("∫(x^2,x,0,1)", "integrate(x^2, x, 0, 1)"),
            ("[1,2;3,4]", "[1, 2; 3, 4]"),
            ("[[1,2][3,4]]", "[1, 2; 3, 4]"),
            ("{1,2,3}", "{1, 2, 3}"),
            ("(cos(t),sin(t))", "(cos(t), sin(t))"),
            ("6.02E23*2", "6.02E23·2"),
            ("1.5E-3", "1.5E−3"),
            ("2pi", "2π"),
        ] {
            assert_eq!(read(typed), shown, "{typed}");
        }
    }

    #[test]
    fn what_is_shown_can_be_typed_again() {
        for text in [
            "a−(b−c)·d/(e·f)", "−(a+b)^−2", "(a/b)/c", "a/(b/c)", "((a+b)·c)!", "(−x)!", "2^(a+b)", "(x=1 or x=2) and y",
            "a·(b/c)", "−(−x)", "3·(−x)", "a−(−b)", "√(x)^2", "√(x^2)", "1E5·x", "a·−b", "not (a and b)", "(a=b)=c",
        ] {
            let once = tree(text);
            assert_eq!(tree(&once.to_string()), once, "{text} became {once}");
        }
    }

    #[test]
    fn mistakes_are_named() {
        for (typed, error) in [
            ("", "Nothing was entered."),
            ("2+", "Something is missing at the end."),
            ("2)", "There is a ) too many, or something missing before it."),
            ("()", "There is nothing in the brackets."),
            ("2 3", "3 does not fit where it is."),
            ("foo(2)", "There is no function foo."),
            ("2#3", "# means nothing here."),
            (".", "A point needs digits."),
        ] {
            assert_eq!(read(typed), format!("! {error}"));
        }
        assert!(read(&"(".repeat(5000)).contains("too deeply"));
        assert!(read(&"-".repeat(5000)).contains("too deeply"));
        assert!(read(&"√".repeat(5000)).contains("too deeply"));
        assert!(read(&format!("2{}2", "^2".repeat(5000))).contains("too deeply"));
    }

    #[test]
    fn trees_travel_as_json() {
        let expr = tree("solve({x+y=3,x-y=1},{x,y})");
        assert_eq!(Expr::from_json(&expr.to_json()), Some(expr));
        assert_eq!(Expr::from_json(&json!(["#"])), None);
        assert_eq!(Expr::from_json(&json!([])), None);
    }

    #[test]
    fn names_are_replaced() {
        let expr = tree("a*x+x^2");
        assert_eq!(expr.with_names(&[("x".into(), tree("t+1"))]).to_string(), "a·(t+1)+(t+1)^2");
    }
}
