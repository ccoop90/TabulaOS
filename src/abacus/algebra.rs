//! What goes to `scripts/abacus-service.py`, and what comes back.

use super::eval::{Angle, Memory};
use super::expr::Expr;
use serde_json::{json, Map, Value};

#[derive(Clone, Debug, PartialEq)]
pub struct Answer {
    pub exact: Expr,
    /// The same in decimals, if that is something else.
    pub near: Option<Expr>,
    /// The question had decimal numbers, so the answer has too.
    pub decimal: bool,
}

impl Answer {
    pub fn read(event: &Value) -> Option<Self> {
        let near = match &event["near"] {
            Value::Null => None,
            near => Some(Expr::from_json(near)?),
        };
        Some(Self { exact: Expr::from_json(&event["exact"])?, near, decimal: event["decimal"] == true })
    }

    /// What is shown large: the exact answer, or the decimal one where decimals were asked for.
    pub fn main(&self, decimal: bool) -> &Expr {
        match &self.near {
            Some(near) if self.decimal || decimal => near,
            _ => &self.exact,
        }
    }
}

/// Asks for a calculation. Only what it needs of the memory goes along.
pub fn request(id: u64, expr: &Expr, memory: &Memory, angle: Angle) -> Value {
    let (mut values, mut functions) = (Map::new(), Map::new());
    let mut left = vec![expr];
    while let Some(expr) = left.pop() {
        match expr {
            Expr::Name(name) => {
                if let Some(value) = memory.values.get(name).filter(|_| !values.contains_key(name)) {
                    values.insert(name.clone(), value.to_json());
                    left.push(value);
                }
            }
            Expr::List(parts) => left.extend(parts),
            Expr::Call(name, parts) => {
                left.extend(parts);
                if let Some((names, body)) = memory.functions.get(name).filter(|_| !functions.contains_key(name)) {
                    functions.insert(name.clone(), json!([names, body.to_json()]));
                    left.push(body);
                }
            }
            Expr::Number(_) | Expr::Text(_) => {}
        }
    }
    let angle = if angle == Angle::Degree { "degree" } else { "radian" };
    json!({"do": "work", "id": id, "input": expr.to_json(), "angle": angle, "values": values, "functions": functions})
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::abacus::eval::show;
    use crate::abacus::expr::parse;
    use crate::abacus::tidy;
    use std::io::{BufRead, BufReader, Write};
    use std::process::{Child, ChildStdout, Command, Stdio};

    struct Helper(Child, BufReader<ChildStdout>);

    impl Helper {
        /// Nothing if this machine has no SymPy.
        fn start(seconds: &str) -> Option<Self> {
            let script = concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/abacus-service.py");
            let mut child = Command::new("/usr/bin/python3")
                .arg(script)
                .env("TABULA_ABACUS_SECONDS", seconds)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .ok()?;
            let output = BufReader::new(child.stdout.take()?);
            let mut helper = Self(child, output);
            (helper.event()["event"] == "ready").then_some(helper)
        }

        fn event(&mut self) -> Value {
            let mut line = String::new();
            self.1.read_line(&mut line).unwrap();
            serde_json::from_str(&line).unwrap()
        }

        fn ask(&mut self, text: &str, memory: &Memory, angle: Angle) -> String {
            let expr = match parse(text, &|name: &str| memory.functions.contains_key(name)) {
                Ok(expr) => expr,
                Err(error) => return format!("? {error}"),
            };
            writeln!(self.0.stdin.as_ref().unwrap(), "{}", request(1, &expr, memory, angle)).unwrap();
            let event = self.event();
            match Answer::read(&event) {
                Some(answer) => tidy(answer.main(false), 10).to_string(),
                None => format!("! {}", event["message"].as_str().unwrap_or_default()),
            }
        }
    }

    impl Drop for Helper {
        fn drop(&mut self) {
            self.0.stdin.take();
            let _ = self.0.wait();
        }
    }

    #[test]
    fn algebra_works_from_text_to_text() {
        let Some(mut helper) = Helper::start("60") else {
            return;
        };
        let mut memory = Memory::default();
        let tree = |text: &str| parse(text, &|_: &str| false).unwrap();
        memory.values.insert("k".into(), tree("3"));
        memory.functions.insert("f".into(), (vec!["x".into()], tree("x^2+k")));
        let mut wrong = Vec::new();
        for line in include_str!("examples.txt").lines().filter(|line| !line.trim().is_empty() && !line.starts_with('#')) {
            let (text, wanted) = line.split_once(" => ").unwrap();
            let found = helper.ask(text.trim(), &memory, Angle::Radian);
            if found != wanted.trim() {
                wrong.push(format!("{} => {found}   (not {})", text.trim(), wanted.trim()));
            }
        }
        assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
        assert_eq!(helper.ask("sin(30)", &memory, Angle::Degree), "1/2");
        assert_eq!(helper.ask("acos(1/2)", &memory, Angle::Degree), "60");
    }

    #[test]
    fn a_calculation_without_an_end_is_stopped() {
        let Some(mut helper) = Helper::start("0.4") else {
            return;
        };
        let memory = Memory::default();
        assert_eq!(helper.ask("factor(nextprime(10^28)*nextprime(10^29))", &memory, Angle::Radian), "! This takes too long.");
        assert_eq!(helper.ask("1+1", &memory, Angle::Radian), "2");
    }

    #[test]
    fn decimal_values_agree_with_algebra() {
        let Some(mut helper) = Helper::start("60") else {
            return;
        };
        let memory = Memory::default();
        for text in ["sin(2)+ln(3)", "10!/3.5", "gamma(4.5)", "erf(0.3)", "normcdf(-1,2)", "(-8)^2/7", "mod(17,5)+gcd(12,18)", "log(50)"] {
            let expr = parse(text, &|_: &str| false).unwrap();
            let value = crate::abacus::eval::Formula::new(&expr, &[], &memory, Angle::Radian).unwrap().at(&[]);
            let found = helper.ask(&format!("approx({text})"), &memory, Angle::Radian);
            assert_eq!(found, show(value, 10), "{text}");
        }
    }
}
