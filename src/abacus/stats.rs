//! Lists of numbers: what is said about them, and curves that fit them.

use super::eval::show;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fit {
    Line,
    Square,
    Cube,
    Exponential,
    Logarithm,
    Power,
    Sine,
}

pub const FITS: [(Fit, &str); 7] = [
    (Fit::Line, "LINE"),
    (Fit::Square, "X²"),
    (Fit::Cube, "X³"),
    (Fit::Exponential, "AB^X"),
    (Fit::Logarithm, "LN"),
    (Fit::Power, "AX^B"),
    (Fit::Sine, "SIN"),
];

#[derive(Clone, Debug, PartialEq)]
pub struct Fitted {
    /// As it can be typed.
    pub text: String,
    /// How much of the spread it explains, up to 1.
    pub quality: f64,
}

/// Solves as many equations as there are unknown numbers.
fn solved(mut rows: Vec<Vec<f64>>) -> Option<Vec<f64>> {
    let size = rows.len();
    for column in 0..size {
        let best = (column..size).max_by(|a, b| rows[*a][column].abs().total_cmp(&rows[*b][column].abs()))?;
        rows.swap(column, best);
        let largest = rows[column].iter().take(size).fold(0.0f64, |largest, value| largest.max(value.abs()));
        if !(rows[column][column].abs() > 1e-12 * largest) {
            return None;
        }
        for row in 0..size {
            if row != column {
                let part = rows[row][column] / rows[column][column];
                for place in column..=size {
                    rows[row][place] -= part * rows[column][place];
                }
            }
        }
    }
    Some((0..size).map(|row| rows[row][size] / rows[row][row]).collect())
}

/// The factors with which these functions come closest to the values.
fn closest(functions: &[&dyn Fn(f64) -> f64], points: &[(f64, f64)]) -> Option<Vec<f64>> {
    let rows = functions
        .iter()
        .map(|one| {
            let mut row: Vec<f64> =
                functions.iter().map(|other| points.iter().map(|(x, _)| one(*x) * other(*x)).sum()).collect();
            row.push(points.iter().map(|(x, y)| one(*x) * y).sum());
            row
        })
        .collect();
    solved(rows).filter(|found| found.iter().all(|value| value.is_finite()))
}

fn errors(points: &[(f64, f64)], curve: impl Fn(f64) -> f64) -> f64 {
    points.iter().map(|(x, y)| (y - curve(*x)).powi(2)).sum()
}

fn quality(points: &[(f64, f64)], curve: impl Fn(f64) -> f64) -> f64 {
    let mean = points.iter().map(|(_, y)| y).sum::<f64>() / points.len() as f64;
    let spread = points.iter().map(|(_, y)| (y - mean).powi(2)).sum::<f64>();
    if spread == 0.0 { 1.0 } else { 1.0 - errors(points, curve) / spread }
}

/// Writes a sum such as 2.5x^2−x+1 from its factors.
fn sum_text(parts: &[(f64, &str)]) -> String {
    let mut text = String::new();
    let largest = parts.iter().fold(0.0f64, |largest, (factor, _)| largest.max(factor.abs()));
    for (factor, rest) in parts {
        // What is only an error of rounding is left out.
        if factor.abs() <= largest * 1e-12 {
            continue;
        }
        let number = show(factor.abs(), 10);
        text += if *factor < 0.0 { "−" } else if text.is_empty() { "" } else { "+" };
        text += &match (number.as_str(), rest.is_empty()) {
            ("1", false) => rest.to_string(),
            // 2E5x would be read as a name.
            (_, false) if number.contains('E') => format!("{number}·{rest}"),
            _ => format!("{number}{rest}"),
        };
    }
    if text.is_empty() { "0".to_string() } else { text }
}

pub fn fit(kind: Fit, points: &[(f64, f64)]) -> Result<Fitted, String> {
    let least = match kind {
        Fit::Cube | Fit::Sine => 4,
        Fit::Square => 3,
        _ => 2,
    };
    if points.len() < least {
        return Err(format!("This needs at least {least} points."));
    }
    let above = |what: &str| format!("This only works if every {what} is above 0.");
    if matches!(kind, Fit::Exponential | Fit::Power) && points.iter().any(|(_, y)| *y <= 0.0) {
        return Err(above("y"));
    }
    if matches!(kind, Fit::Logarithm | Fit::Power) && points.iter().any(|(x, _)| *x <= 0.0) {
        return Err(above("x"));
    }
    let none = || "No curve fits. Several points need a different x.".to_string();
    let one: &dyn Fn(f64) -> f64 = &|_| 1.0;
    let found = match kind {
        Fit::Line | Fit::Square | Fit::Cube => {
            // Around the middle and in units of the spread, so that years can be x too.
            let middle = points.iter().map(|(x, _)| x).sum::<f64>() / points.len() as f64;
            let wide = points.iter().map(|(x, _)| (x - middle).abs()).fold(0.0, f64::max);
            if wide == 0.0 {
                return Err(none());
            }
            let degree = match kind {
                Fit::Line => 1,
                Fit::Square => 2,
                _ => 3,
            };
            let powers: Vec<Box<dyn Fn(f64) -> f64>> =
                (0..=degree).map(|power| Box::new(move |u: f64| u.powi(power)) as Box<dyn Fn(f64) -> f64>).collect();
            let functions: Vec<&dyn Fn(f64) -> f64> = powers.iter().map(|power| &**power).collect();
            let near: Vec<_> = points.iter().map(|(x, y)| ((x - middle) / wide, *y)).collect();
            let found = closest(&functions, &near).ok_or_else(none)?;
            let quality = quality(&near, |u| found.iter().rev().fold(0.0, |sum, factor| sum * u + factor));
            // Multiplied out again.
            let mut whole = vec![0.0; found.len()];
            for factor in found.iter().rev() {
                let mut next = vec![0.0; whole.len()];
                for (power, value) in whole.iter().enumerate() {
                    next[power] += value * -middle / wide;
                    if power + 1 < next.len() {
                        next[power + 1] += value / wide;
                    }
                }
                next[0] += factor;
                whole = next;
            }
            let names = ["", "x", "x^2", "x^3"];
            let parts: Vec<_> = whole.iter().zip(names).map(|(factor, name)| (*factor, name)).rev().collect();
            Fitted { text: sum_text(&parts), quality }
        }
        Fit::Exponential => {
            let logs: Vec<_> = points.iter().map(|(x, y)| (*x, y.ln())).collect();
            let found = closest(&[one, &|x| x], &logs).ok_or_else(none)?;
            let (a, b) = (found[0].exp(), found[1].exp());
            Fitted { text: format!("{}·{}^x", show(a, 10), show(b, 10)), quality: quality(&logs, |x| found[0] + found[1] * x) }
        }
        Fit::Logarithm => {
            let found = closest(&[one, &f64::ln], points).ok_or_else(none)?;
            let text = sum_text(&[(found[1], "ln(x)"), (found[0], "")]);
            Fitted { text, quality: quality(points, |x| found[0] + found[1] * x.ln()) }
        }
        Fit::Power => {
            let logs: Vec<_> = points.iter().map(|(x, y)| (x.ln(), y.ln())).collect();
            let found = closest(&[one, &|x| x], &logs).ok_or_else(none)?;
            let text = format!("{}·x^({})", show(found[0].exp(), 10), show(found[1], 10));
            Fitted { text, quality: quality(&logs, |x| found[0] + found[1] * x) }
        }
        Fit::Sine => {
            let (from, to) = points.iter().fold((f64::MAX, f64::MIN), |(from, to), (x, _)| (from.min(*x), to.max(*x)));
            let wide = to - from;
            if wide <= 0.0 {
                return Err(none());
            }
            let wave = |speed: f64| {
                let found = closest(&[one, &|x| (speed * x).sin(), &|x| (speed * x).cos()], points)?;
                let errors = errors(points, |x| found[0] + found[1] * (speed * x).sin() + found[2] * (speed * x).cos());
                Some((errors, found))
            };
            let error = |speed: f64| wave(speed).map_or(f64::INFINITY, |(error, _)| error);
            // From half a wave over all points to one wave over two of them.
            let most = std::f64::consts::PI * (points.len() - 1) as f64 / wide;
            let step = most / 400.0;
            let best = (20..=400).map(|place| f64::from(place) * step).min_by(|a, b| error(*a).total_cmp(&error(*b)));
            let (mut low, mut high) = best.map(|best| (best - step, best + step)).ok_or_else(none)?;
            for _ in 0..80 {
                let (a, b) = (low + (high - low) * 0.382, low + (high - low) * 0.618);
                if error(a) < error(b) { high = b } else { low = a }
            }
            let speed = (low + high) / 2.0;
            let (_, found) = wave(speed).ok_or_else(none)?;
            let (size, turn) = (found[1].hypot(found[2]), found[2].atan2(found[1]));
            let inner = sum_text(&[(speed, "x"), (turn, "")]);
            let text = sum_text(&[(size, &format!("sin({inner})")), (found[0], "")]);
            let quality = quality(points, |x| found[0] + found[1] * (speed * x).sin() + found[2] * (speed * x).cos());
            Fitted { text, quality }
        }
    };
    Ok(found)
}

/// The middle of sorted values.
fn middle(values: &[f64]) -> f64 {
    let half = values.len() / 2;
    if values.len() % 2 == 1 { values[half] } else { (values[half - 1] + values[half]) / 2.0 }
}

/// What a TI says about one variable, as names and values.
pub fn about(values: &[f64]) -> Vec<(&'static str, f64)> {
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    let (Some(first), Some(last)) = (sorted.first(), sorted.last()) else {
        return Vec::new();
    };
    let count = sorted.len() as f64;
    let sum: f64 = sorted.iter().sum();
    let mean = sum / count;
    let spread: f64 = sorted.iter().map(|value| (value - mean).powi(2)).sum();
    let half = sorted.len() / 2;
    let mut found = vec![("Count", count), ("Mean", mean), ("Sum", sum), ("Sum of squares", sorted.iter().map(|value| value * value).sum())];
    if sorted.len() > 1 {
        found.push(("Deviation of a sample", (spread / (count - 1.0)).sqrt()));
    }
    found.extend([("Deviation of all", (spread / count).sqrt()), ("Smallest", *first)]);
    if sorted.len() > 1 {
        found.push(("First quartile", middle(&sorted[..half])));
    }
    found.push(("Median", middle(&sorted)));
    if sorted.len() > 1 {
        found.push(("Third quartile", middle(&sorted[sorted.len() - half..])));
    }
    found.push(("Largest", *last));
    found
}

/// How closely two lists go together, from -1 to 1.
pub fn correlation(points: &[(f64, f64)]) -> f64 {
    let count = points.len() as f64;
    let (x, y) = points.iter().fold((0.0, 0.0), |(a, b), (x, y)| (a + x / count, b + y / count));
    let sum = |of: &dyn Fn(&(f64, f64)) -> f64| points.iter().map(of).sum::<f64>();
    sum(&|point| (point.0 - x) * (point.1 - y)) / (sum(&|point| (point.0 - x).powi(2)) * sum(&|point| (point.1 - y).powi(2))).sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn points(curve: impl Fn(f64) -> f64, from: i32, to: i32) -> Vec<(f64, f64)> {
        (from..=to).map(|x| (f64::from(x), curve(f64::from(x)))).collect()
    }

    fn text(kind: Fit, points: &[(f64, f64)]) -> String {
        let found = fit(kind, points).unwrap();
        assert!((found.quality - 1.0).abs() < 1e-9, "{kind:?} {found:?}");
        found.text
    }

    #[test]
    fn curves_are_found_again() {
        assert_eq!(text(Fit::Line, &points(|x| 2.5 * x - 4.0, 0, 5)), "2.5x−4");
        assert_eq!(text(Fit::Square, &points(|x| x * x - x, -3, 3)), "x^2−x");
        assert_eq!(text(Fit::Cube, &points(|x| -0.5 * x.powi(3) + 2.0, -3, 3)), "−0.5x^3+2");
        assert_eq!(text(Fit::Exponential, &points(|x| 3.0 * 1.5f64.powf(x), 0, 6)), "3·1.5^x");
        assert_eq!(text(Fit::Logarithm, &points(|x| 2.0 * x.ln() + 1.0, 1, 6)), "2ln(x)+1");
        assert_eq!(text(Fit::Power, &points(|x| 4.0 * x.powf(-0.5), 1, 6)), "4·x^(−0.5)");
        let sine = fit(Fit::Sine, &points(|x| 3.0 * (0.5 * x + 1.0).sin() + 7.0, 0, 20)).unwrap();
        assert!(sine.quality > 0.999_999 && sine.text.starts_with("3sin(0.5"), "{sine:?}");
        // Years are far from 0 and close to one another.
        let years = fit(Fit::Line, &points(|x| 2.0 * (x - 2000.0) + 5.0, 2020, 2026)).unwrap();
        assert_eq!(years.text, "2x−3995");
    }

    #[test]
    fn points_that_do_not_suit_a_curve_are_refused() {
        assert!(fit(Fit::Line, &[(1.0, 2.0)]).is_err());
        assert!(fit(Fit::Line, &[(1.0, 2.0), (1.0, 3.0)]).is_err());
        assert!(fit(Fit::Power, &points(|x| x, 0, 5)).is_err());
        assert!(fit(Fit::Exponential, &points(|x| x, -5, 5)).is_err());
        assert!(fit(Fit::Sine, &[(1.0, 2.0); 9]).is_err());
    }

    #[test]
    fn lists_are_summed_up_as_on_a_ti() {
        let found = about(&[2.0, 4.0, 4.0, 4.0, 5.0, 5.0, 7.0, 9.0]);
        let value = |name: &str| found.iter().find(|(known, _)| *known == name).unwrap().1;
        assert_eq!((value("Mean"), value("Deviation of all"), value("Median")), (5.0, 2.0, 4.5));
        assert_eq!((value("First quartile"), value("Third quartile")), (4.0, 6.0));
        assert!((value("Deviation of a sample") - 2.138_089_935).abs() < 1e-8);
        assert_eq!(about(&[]), []);
        assert_eq!(about(&[3.0]).len(), 8);
        assert!((correlation(&points(|x| -x, 0, 4)) + 1.0).abs() < 1e-12);
    }
}
