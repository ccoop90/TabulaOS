//! Finds the words that a finger has drawn across the letters.
//!
//! The way of the finger and the straight way from letter to letter of each word are cut into
//! the same number of points, and compared where they are and in how they turn.

use super::words::Words;

pub type Point = (f32, f32);

const POINTS: usize = 40;
/// A finger starts and ends this close to the letter it means, in widths of a key.
const REACH: f32 = 1.45;

fn apart(a: Point, b: Point) -> f32 {
    (a.0 - b.0).hypot(a.1 - b.1)
}

pub fn length(way: &[Point]) -> f32 {
    way.windows(2).map(|pair| apart(pair[0], pair[1])).sum()
}

/// Cuts a way into points with equal distances.
fn cut(way: &[Point], length: f32, points: &mut [Point; POINTS]) {
    let step = length / (POINTS - 1) as f32;
    let (mut at, mut place) = (way[0], 1);
    points[0] = way[0];
    for point in points.iter_mut().skip(1) {
        let mut rest = step;
        while let Some(&next) = way.get(place) {
            let part = apart(at, next);
            if part >= rest && part > 0.0 {
                at = (at.0 + (next.0 - at.0) * rest / part, at.1 + (next.1 - at.1) * rest / part);
                break;
            }
            rest -= part;
            at = next;
            place += 1;
        }
        *point = at;
    }
}

/// The directions of a way, which stay the same if it lies somewhat beside the letters.
fn turns(points: &[Point; POINTS]) -> [Point; POINTS] {
    let mut turns = [(0.0, 0.0); POINTS];
    for (place, turn) in turns.iter_mut().enumerate() {
        let (from, to) = (points[place.saturating_sub(2)], points[(place + 2).min(POINTS - 1)]);
        let long = apart(from, to).max(0.05);
        *turn = ((to.0 - from.0) / long, (to.1 - from.1) / long);
    }
    turns
}

/// The best words for a way, the best first. `letters` are the middles of the keys a to z, and
/// all distances are in widths of a key.
pub fn find(words: &Words, letters: &[Point; 26], way: &[Point], before: Option<&str>, most: usize) -> Vec<String> {
    let (Some(&start), Some(&end)) = (way.first(), way.last()) else { return Vec::new() };
    let long = length(way);
    let mut drawn = [(0.0, 0.0); POINTS];
    cut(way, long, &mut drawn);
    let drawn_turns = turns(&drawn);
    let near = |point: Point| (0..26).filter(move |letter| apart(letters[*letter], point) < REACH);
    let lasts = near(end).fold(0, |lasts, letter| lasts | 1 << letter);
    let cost = words.costs(before);
    let mut best: Vec<(f32, u32)> = Vec::new();
    let mut corners: Vec<Point> = Vec::new();
    let mut points = [(0.0, 0.0); POINTS];
    let (mut last_key, mut last_cost) = (String::new(), None);
    for first in near(start) {
        words.between(b'a' + first as u8, lasts, |key, number| {
            if key != last_key {
                last_key.clear();
                last_key.push_str(key);
                corners.clear();
                corners.extend(key.bytes().map(|letter| letters[usize::from(letter - b'a')]));
                let wanted = length(&corners);
                last_cost = (wanted < long * 1.35 + 0.8 && long < wanted * 1.7 + 1.2).then(|| {
                    cut(&corners, wanted, &mut points);
                    let way_turns = turns(&points);
                    let (mut place, mut turn) = (0.0, 0.0);
                    for at in 0..POINTS {
                        // The ends are aimed at, the middle is passed.
                        let edge = at.min(POINTS - 1 - at);
                        let weight = if edge < 3 { 4.0 } else { 1.0 };
                        place += weight * apart(drawn[at], points[at]).powi(2);
                        turn += 1.0 - (drawn_turns[at].0 * way_turns[at].0 + drawn_turns[at].1 * way_turns[at].1);
                    }
                    let shape = (place * 30.0 + turn * 9.0) / POINTS as f32;
                    shape + (wanted - long).abs() * 0.3
                });
            }
            if let Some(shape) = last_cost {
                let whole = shape + cost(number);
                if best.len() < most || whole < best[best.len() - 1].0 {
                    let place = best.partition_point(|(cost, _)| *cost <= whole);
                    best.insert(place, (whole, number));
                    best.truncate(most);
                }
            }
        });
    }
    best.into_iter().map(|(_, number)| words.text(number).to_string()).collect()
}

#[cfg(test)]
mod tests {
    use super::super::words::tests::english;
    use super::*;

    fn letters() -> [Point; 26] {
        let mut letters = [(0.0, 0.0); 26];
        for (row, (keys, indent)) in [("qwertyuiop", 0.0), ("asdfghjkl", 0.5), ("zxcvbnm", 1.5)].into_iter().enumerate() {
            for (place, key) in keys.bytes().enumerate() {
                letters[usize::from(key - b'a')] = (place as f32 + indent + 0.5, (row as f32 + 0.5) * 1.35);
            }
        }
        letters
    }

    /// A finger that is off by up to `slip` and cuts its corners.
    fn draw(word: &str, slip: f32, seed: &mut u32) -> Vec<Point> {
        let mut chance = || {
            *seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (*seed >> 16) as f32 / 32768.0 - 1.0
        };
        let letters = letters();
        let corners: Vec<Point> = super::super::words::key(word)
            .unwrap()
            .bytes()
            .map(|letter| letters[usize::from(letter - b'a')])
            .map(|(x, y)| (x + chance() * slip, y + chance() * slip))
            .collect();
        let mut way = vec![corners[0]];
        for pair in corners.windows(2) {
            for step in 1..=8 {
                let share = step as f32 / 8.0;
                way.push((pair[0].0 + (pair[1].0 - pair[0].0) * share, pair[0].1 + (pair[1].1 - pair[0].1) * share));
            }
        }
        for _ in 0..3 {
            for place in 1..way.len() - 1 {
                way[place] = (
                    (way[place - 1].0 + way[place].0 + way[place + 1].0) / 3.0,
                    (way[place - 1].1 + way[place].1 + way[place + 1].1) / 3.0,
                );
            }
        }
        way
    }

    #[test]
    fn drawn_words_are_recognized() {
        let words = english();
        let text = "hello how are you doing today the weather is really beautiful and I think we should meet for \
                    dinner tomorrow evening please bring some bread from the store because there is nothing left \
                    in the kitchen my brother will arrive around seven with his children thanks for everything \
                    see you soon I can't wait to hear about your new house don't forget the keys";
        let (mut first, mut three, mut all, mut seed) = (0, 0, 0, 7);
        let mut missed = Vec::new();
        for round in 0..3 {
            let mut before = "";
            for word in text.split_whitespace() {
                if word.len() > 1 {
                    let way = draw(word, 0.38, &mut seed);
                    let found = find(&words, &letters(), &way, Some(before), 4);
                    all += 1;
                    first += usize::from(found.first().is_some_and(|found| found == word));
                    let close = found.iter().any(|found| found == word);
                    three += usize::from(close);
                    if !close || found[0] != word {
                        missed.push(format!("{round} {word}: {found:?}"));
                    }
                }
                before = word;
            }
        }
        println!("{first} and {three} of {all}\n{}", missed.join("\n"));
        assert!(first * 100 >= all * 90 && three * 100 >= all * 97, "{first} and {three} of {all}: {missed:#?}");
    }

    #[test]
    fn a_way_without_a_word_finds_nothing() {
        let words = english();
        assert!(find(&words, &letters(), &[], None, 4).is_empty());
        find(&words, &letters(), &[(1.0, 1.0), (1.0, 1.0)], None, 4);
    }
}
