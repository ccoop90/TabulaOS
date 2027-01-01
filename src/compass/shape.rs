//! Cuts shapes into tiles, and makes them simpler where nobody can see the difference.

use super::region::{Spot, STEPS};

/// Shapes go this many steps beyond a tile, so that no seam is seen between two of them.
const BESIDE: f64 = 24.0;
pub const LOW: f64 = -BESIDE;
pub const HIGH: f64 = STEPS + BESIDE;

pub type Point = (f64, f64);

/// A spot in the steps of a tile.
pub fn in_tile(spot: Spot, level: u8, tile: (u32, u32)) -> Point {
    let steps = STEPS / f64::from(1u32 << (32 - level));
    let part = |place: u32, tile: u32| (f64::from(place) - f64::from(tile) * f64::from(1u32 << (32 - level))) * steps;
    (part(spot.x, tile.0), part(spot.y, tile.1))
}

/// Douglas and Peucker's way to leave out points that are less than `least` from the line.
pub fn simpler(points: &[Point], least: f64) -> Vec<Point> {
    if points.len() < 3 {
        return points.to_vec();
    }
    let mut keep = vec![false; points.len()];
    keep[0] = true;
    keep[points.len() - 1] = true;
    let mut open = vec![(0, points.len() - 1)];
    while let Some((from, to)) = open.pop() {
        let (a, b) = (points[from], points[to]);
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let length = dx * dx + dy * dy;
        let off = |point: Point| {
            let share = if length > 0.0 {
                (((point.0 - a.0) * dx + (point.1 - a.1) * dy) / length).clamp(0.0, 1.0)
            } else {
                0.0
            };
            (point.0 - a.0 - dx * share).hypot(point.1 - a.1 - dy * share)
        };
        let farthest = (from + 1..to).map(|place| (place, off(points[place]))).max_by(|a, b| a.1.total_cmp(&b.1));
        if let Some((place, distance)) = farthest.filter(|(_, distance)| *distance > least) {
            debug_assert!(distance > 0.0);
            keep[place] = true;
            open.push((from, place));
            open.push((place, to));
        }
    }
    points.iter().zip(keep).filter(|(_, keep)| *keep).map(|(point, _)| *point).collect()
}

/// Twice the area. It is positive if the ring goes clockwise on the screen.
pub fn turning(ring: &[Point]) -> f64 {
    let next = ring.iter().cycle().skip(1);
    ring.iter().zip(next).map(|(a, b)| a.0 * b.1 - b.0 * a.1).sum()
}

/// Cuts away what of a ring lies beyond a line: `side` says how far inside a point is.
fn cut(ring: &[Point], side: impl Fn(Point) -> f64) -> Vec<Point> {
    let mut result = Vec::with_capacity(ring.len() + 4);
    let Some(mut last) = ring.last().copied() else {
        return result;
    };
    for point in ring.iter().copied() {
        let (before, now) = (side(last), side(point));
        if (before < 0.0) != (now < 0.0) {
            let share = before / (before - now);
            result.push((last.0 + (point.0 - last.0) * share, last.1 + (point.1 - last.1) * share));
        }
        if now >= 0.0 {
            result.push(point);
        }
        last = point;
    }
    result
}

/// The parts of a ring in every tile that it touches. `found` gets the tile and the part.
pub fn cut_ring(ring: &[Point], tiles: (u32, u32, u32, u32), mut found: impl FnMut((u32, u32), Vec<Point>)) {
    // `ring` is in steps from the first tile.
    let (west, north, east, south) = tiles;
    for x in west..=east {
        let left = f64::from(x - west) * STEPS;
        let column = if west == east {
            ring.to_vec()
        } else {
            cut(&cut(ring, |point| point.0 - left - LOW), |point| left + HIGH - point.0)
        };
        if column.len() < 3 {
            continue;
        }
        for y in north..=south {
            let top = f64::from(y - north) * STEPS;
            let part = if north == south {
                column.clone()
            } else {
                cut(&cut(&column, |point| point.1 - top - LOW), |point| top + HIGH - point.1)
            };
            if part.len() >= 3 {
                found((x, y), part.into_iter().map(|point| (point.0 - left, point.1 - top)).collect());
            }
        }
    }
}

/// The part of a ring that lies in one tile.
pub fn ring_in_tile(ring: &[Point]) -> Vec<Point> {
    let column = cut(&cut(ring, |point| point.0 - LOW), |point| HIGH - point.0);
    cut(&cut(&column, |point| point.1 - LOW), |point| HIGH - point.1)
}

/// How far a point is from a line.
pub fn distance(at: Point, line: &[(i32, i32)]) -> f64 {
    let wide = |point: (i32, i32)| (f64::from(point.0), f64::from(point.1));
    let far = |pair: &[(i32, i32)]| {
        let (a, b) = (wide(pair[0]), wide(pair[1]));
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let length = dx * dx + dy * dy;
        let share = if length > 0.0 { (((at.0 - a.0) * dx + (at.1 - a.1) * dy) / length).clamp(0.0, 1.0) } else { 0.0 };
        (at.0 - a.0 - dx * share).hypot(at.1 - a.1 - dy * share)
    };
    line.windows(2).map(far).fold(f64::MAX, f64::min)
}

/// The part of a line from one point to the next that lies in a tile.
fn cut_step(a: Point, b: Point) -> Option<(Point, Point)> {
    let (mut from, mut to) = (0.0f64, 1.0f64);
    let way = (b.0 - a.0, b.1 - a.1);
    for (step, room) in [(-way.0, a.0 - LOW), (way.0, HIGH - a.0), (-way.1, a.1 - LOW), (way.1, HIGH - a.1)] {
        if step == 0.0 {
            if room < 0.0 {
                return None;
            }
        } else if step < 0.0 {
            from = from.max(room / step);
        } else {
            to = to.min(room / step);
        }
    }
    let at = |share: f64| (a.0 + way.0 * share, a.1 + way.1 * share);
    (from <= to).then(|| (if from == 0.0 { a } else { at(from) }, if to == 1.0 { b } else { at(to) }))
}

/// The parts of a line that lie in a tile.
pub fn cut_line(line: &[Point]) -> Vec<Vec<Point>> {
    let mut parts: Vec<Vec<Point>> = Vec::new();
    let mut joined = false;
    for pair in line.windows(2) {
        match cut_step(pair[0], pair[1]) {
            Some((from, to)) => {
                if !joined {
                    parts.push(vec![from]);
                }
                if let Some(part) = parts.last_mut() {
                    part.push(to);
                }
                joined = to == pair[1];
            }
            None => joined = false,
        }
    }
    parts.retain(|part| part.len() > 1);
    parts
}

/// How far along a tile's border a point is, clockwise from the corner in the north-west.
fn along(point: Point) -> f64 {
    let side = HIGH - LOW;
    let (x, y) = (point.0.clamp(LOW, HIGH) - LOW, point.1.clamp(LOW, HIGH) - LOW);
    let near = [(y, x), (side - x, side + y), (side - y, 3.0 * side - x), (x, 4.0 * side - y)];
    near.into_iter().min_by(|a, b| a.0.total_cmp(&b.0)).map_or(0.0, |(_, along)| along.rem_euclid(4.0 * side))
}

/// Coasts are drawn in many pieces. Each begins where the one before it ends.
fn joined(coasts: &[Vec<Point>]) -> Vec<Vec<Point>> {
    let same = |a: Point, b: Point| (a.0 - b.0).abs() < 0.01 && (a.1 - b.1).abs() < 0.01;
    let mut left: Vec<Vec<Point>> = coasts.to_vec();
    let mut joined: Vec<Vec<Point>> = Vec::new();
    while let Some(mut coast) = left.pop() {
        loop {
            let (first, last) = (coast[0], coast[coast.len() - 1]);
            if same(first, last) {
                // Exactly the same, so that it is seen as a ring.
                let end = coast.len() - 1;
                coast[end] = first;
                break;
            }
            if let Some(place) = left.iter().position(|next| same(next[0], last)) {
                coast.extend(&left.swap_remove(place)[1..]);
            } else if let Some(place) = left.iter().position(|before| same(before[before.len() - 1], first)) {
                let mut before = left.swap_remove(place);
                before.extend(&coast[1..]);
                coast = before;
            } else {
                break;
            }
        }
        joined.push(coast);
    }
    joined
}

/// The sea in a tile with a coast, and whether the coast goes through to the tile's sides. Where the map's
/// data ends it does not. Land is on the left of a coastline, as it is drawn.
pub fn sea(coasts: &[Vec<Point>]) -> (Vec<Vec<Point>>, bool) {
    let side = HIGH - LOW;
    let on_border = |point: Point| {
        let near = |place: f64| (place - LOW).abs() < 0.01 || (place - HIGH).abs() < 0.01;
        near(point.0) || near(point.1)
    };
    let corner = |number: usize| [(LOW, LOW), (HIGH, LOW), (HIGH, HIGH), (LOW, HIGH)][number % 4];
    let (mut rings, mut open): (Vec<Vec<Point>>, Vec<Vec<Point>>) = (Vec::new(), Vec::new());
    let mut complete = true;
    for coast in &joined(coasts) {
        let (first, last) = (coast[0], coast[coast.len() - 1]);
        if first == last && coast.len() > 3 {
            rings.push(coast[1..].to_vec());
            continue;
        }
        complete &= on_border(first) && on_border(last);
        if on_border(first) || on_border(last) {
            // A coast that ends in the middle, where the map ends, goes on to the nearest side.
            open.push(coast.clone());
        }
    }
    let mut result = Vec::new();
    while let Some(start) = open.pop() {
        let mut ring = start;
        loop {
            // From the end of a coast, the sea's border goes on clockwise to the next coast.
            let here = along(ring[ring.len() - 1]);
            let ahead = |place: f64| (place - here).rem_euclid(4.0 * side);
            let home = ahead(along(ring[0]));
            let next = open
                .iter()
                .enumerate()
                .map(|(place, coast)| (place, ahead(along(coast[0]))))
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .filter(|(_, distance)| *distance < home);
            let until = next.map_or(home, |(_, distance)| distance);
            let first = (here / side).floor() as usize + 1;
            for number in first..first + 4 {
                let distance = number as f64 * side - here;
                if distance > 0.0 && distance < until {
                    ring.push(corner(number));
                }
            }
            match next {
                Some((place, _)) => ring.extend(open.swap_remove(place)),
                None => break,
            }
        }
        result.push(ring);
    }
    // An island goes the other way round, and leaves a hole in the sea.
    if complete && result.is_empty() && rings.iter().any(|ring| turning(ring) < 0.0) {
        result.push((0..4).map(corner).collect());
    }
    result.extend(rings);
    (result, complete)
}

/// Whether a point lies in a shape that is made of rings.
pub fn inside(rings: &[Vec<Point>], point: Point) -> bool {
    let mut turns = 0;
    for ring in rings {
        for (a, b) in ring.iter().zip(ring.iter().cycle().skip(1)) {
            let left = (b.0 - a.0) * (point.1 - a.1) - (point.0 - a.0) * (b.1 - a.1);
            if a.1 <= point.1 && b.1 > point.1 && left > 0.0 {
                turns += 1;
            } else if a.1 > point.1 && b.1 <= point.1 && left < 0.0 {
                turns -= 1;
            }
        }
    }
    turns != 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_lose_only_what_cannot_be_seen() {
        let line = [(0.0, 0.0), (5.0, 0.4), (10.0, 0.0), (10.0, 20.0)];
        assert_eq!(simpler(&line, 1.0), [(0.0, 0.0), (10.0, 0.0), (10.0, 20.0)]);
        assert_eq!(simpler(&line, 0.1), line);
        // A ring begins and ends at the same place.
        let ring = [(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 0.0)];
        assert_eq!(simpler(&ring, 1.0), ring);
    }

    #[test]
    fn a_large_area_covers_every_tile() {
        let side = 3.0 * STEPS;
        let ring = [(-50.0, -50.0), (side, -50.0), (side, side), (-50.0, side)];
        let mut tiles = Vec::new();
        cut_ring(&ring, (10, 20, 12, 22), |tile, part| {
            if tile == (11, 21) {
                assert_eq!(turning(&part), 2.0 * (HIGH - LOW) * (HIGH - LOW));
            }
            tiles.push(tile);
        });
        assert_eq!(tiles.len(), 9);
    }

    #[test]
    fn a_line_is_cut_where_it_leaves() {
        let parts = cut_line(&[(-1000.0, 100.0), (100.0, 100.0), (100.0, 9000.0), (200.0, 9000.0), (200.0, 50.0)]);
        assert_eq!(parts, [vec![(LOW, 100.0), (100.0, 100.0), (100.0, HIGH)], vec![(200.0, HIGH), (200.0, 50.0)]]);
        // Two sides of the same corner, without a part between them.
        assert!(cut_line(&[(-500.0, 100.0), (100.0, -700.0)]).is_empty());
    }

    #[test]
    fn the_sea_is_on_the_right_of_the_coast() {
        // To the south, with the land in the north.
        let coast = vec![(HIGH, 2000.0), (LOW, 2000.0)];
        let east = vec![(LOW, 2000.0), (HIGH, 2000.0)];
        let (north, south) = ((2000.0, 100.0), (2000.0, 4000.0));
        let sea_north = sea(&[coast]).0;
        assert!(inside(&sea_north, north) && !inside(&sea_north, south));
        let sea_south = sea(&[east.clone()]).0;
        assert!(inside(&sea_south, south) && !inside(&sea_south, north));
        // An island in it, and one alone in its tile.
        let island = vec![(1900.0, 3900.0), (1900.0, 4050.0), (2100.0, 4050.0), (2100.0, 3900.0), (1900.0, 3900.0)];
        let both = sea(&[east, island.clone()]).0;
        assert!(!inside(&both, south) && inside(&both, (1000.0, 3000.0)) && !inside(&both, north));
        let alone = sea(&[island]).0;
        assert!(!inside(&alone, south) && inside(&alone, north));
        // A strait between two coasts.
        let strait = sea(&[vec![(1000.0, HIGH), (1000.0, LOW)].into_iter().rev().collect(), vec![(3000.0, HIGH), (3000.0, LOW)]]).0;
        assert!(!inside(&strait, (2000.0, 50.0)) == inside(&strait, (50.0, 50.0)));
        // In three pieces, in any order.
        let pieces = [vec![(900.0, 2000.0), (LOW, 2000.0)], vec![(HIGH, 2000.0), (3000.0, 2000.0)], vec![(3000.0, 2000.0), (900.0, 2000.0)]];
        let (pieced, complete) = sea(&pieces);
        assert!(complete && inside(&pieced, north) && !inside(&pieced, south) && pieced.len() == 1);
        assert!(!sea(&pieces[..1]).1);
    }
}
