//! Finds the way along the roads of all maps, and the turns on it.

use super::kinds;
use super::region::{
    Bounds, Link, Region, Road, Spot, BANS, BIKE, CAR, FOOT, ISLAND, LIGHTS, LINK, NO_CARS, PRIVATE, ROUGH,
    ROUNDABOUT, STEPS_UP, TOLL,
};
use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashMap};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Car,
    Bike,
    Foot,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Turn {
    Depart,
    SlightLeft,
    Left,
    SharpLeft,
    SlightRight,
    Right,
    SharpRight,
    Around,
    KeepLeft,
    KeepRight,
    /// Leave at this exit.
    Roundabout(u8),
    ExitLeft,
    ExitRight,
    Merge,
    Ferry,
    /// A stop on the way, by its number.
    Stop(u8),
    Arrive,
    ArriveLeft,
    ArriveRight,
}

impl Turn {
    pub fn arrives(self) -> bool {
        matches!(self, Turn::Arrive | Turn::ArriveLeft | Turn::ArriveRight)
    }
}

/// Something to do on the way.
#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    pub turn: Turn,
    /// How far from the beginning, in metres.
    pub at: f64,
    /// The road that follows.
    pub name: String,
    pub number: String,
    pub toward: String,
    /// The number of a motorway's exit.
    pub exit: String,
    /// The lanes before it, from the left, if they are known.
    pub lanes: Vec<Lane>,
}

/// One lane: where its arrows lead, and whether it is one to be in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lane {
    /// Bits, from a turn around to the left over straight on to a sharp right.
    pub arrows: u8,
    pub good: bool,
}

pub const AROUND: u8 = 1;
pub const SHARP_LEFT: u8 = 2;
pub const LEFT: u8 = 4;
pub const SLIGHT_LEFT: u8 = 8;
pub const THROUGH: u8 = 16;
pub const SLIGHT_RIGHT: u8 = 32;
pub const RIGHT: u8 = 64;
pub const SHARP_RIGHT: u8 = 128;

/// A road by its map and its number in it.
pub type RoadId = (u16, u32);

/// How much longer roads take at the moment than they should: 1 is as usual, 1000 is closed.
pub type Delays = HashMap<RoadId, f32>;

/// What is asked of a way.
#[derive(Clone, Debug, Default)]
pub struct Wish {
    pub mode: Mode,
    /// From where to where, with the stops between them.
    pub places: Vec<Spot>,
    /// Where the user is going already.
    pub heading: Option<f64>,
    pub no_tolls: bool,
    pub no_motorways: bool,
    pub no_ferries: bool,
    pub delays: Arc<Delays>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Route {
    pub mode: Mode,
    pub spots: Vec<Spot>,
    /// How far each spot is from the beginning, in metres and in seconds.
    pub metres: Vec<f64>,
    pub seconds: Vec<f64>,
    pub steps: Vec<Step>,
    pub bounds: Bounds,
    pub tolls: bool,
    pub ferries: bool,
    /// Each road, and where on the way it begins, in metres.
    pub roads: Vec<(f64, RoadId)>,
    /// The speed signs from where on, in metres.
    pub limits: Vec<(f64, (u8, bool))>,
}

impl Route {
    pub fn length(&self) -> f64 {
        self.metres.last().copied().unwrap_or(0.0)
    }

    pub fn time(&self) -> f64 {
        self.seconds.last().copied().unwrap_or(0.0)
    }

    /// The segment that a distance along the way lies in, and how far along that it is, from 0 to 1.
    fn segment(&self, metres: f64) -> (usize, f64) {
        let last = self.metres.len().max(2) - 1;
        let after = self.metres.partition_point(|at| *at <= metres).clamp(1, last);
        let (from, to) = (self.metres[after - 1], self.metres[after]);
        (after - 1, if to > from { ((metres - from) / (to - from)).clamp(0.0, 1.0) } else { 0.0 })
    }

    pub fn seconds_at(&self, metres: f64) -> f64 {
        if self.metres.len() < 2 {
            return 0.0;
        }
        let (place, share) = self.segment(metres);
        self.seconds[place] + (self.seconds[place + 1] - self.seconds[place]) * share
    }

    /// The line between two distances along the way.
    pub fn part(&self, from: f64, to: f64) -> Vec<Spot> {
        if self.metres.len() < 2 || to <= from {
            return Vec::new();
        }
        let on = |metres: f64| {
            let (place, share) = self.segment(metres);
            self.spots[place].between(self.spots[place + 1], share)
        };
        let inside = self.spots.iter().zip(&self.metres).filter(|(_, at)| **at > from && **at < to).map(|(spot, _)| *spot);
        [on(from)].into_iter().chain(inside).chain([on(to)]).collect()
    }
}

/// The nearest point on a road that can be used.
#[derive(Clone, Copy, Debug)]
struct Snap {
    region: u16,
    road: u32,
    /// Which part of its length lies before the point.
    share: f64,
    distance: f64,
}

/// Roads this much farther away than the nearest one are tried too.
const DETOUR: f64 = 120.0;
/// Far from both ends, a long route by car uses larger roads only.
const NEAR: f64 = 12_000.0;
const LONG: f64 = 40_000.0;
/// What is to be avoided is used only if it saves this many times its length.
const AVOIDED: f64 = 12.0;
/// A second way is offered if it takes no longer than this much more than the best one,
const OTHER_TIME: f64 = 1.4;
/// and if no more than this part of it is the same.
const OTHER_SAME: f64 = 0.72;
/// What a U-turn costs when it is needed right at the beginning.
const WRONG_WAY: f64 = 20.0;

fn who(mode: Mode) -> u32 {
    match mode {
        Mode::Car => CAR,
        // A bicycle can be pushed.
        Mode::Bike => BIKE | FOOT,
        Mode::Foot => FOOT,
    }
}

/// Seconds for a road, and how much worse than that it is.
fn effort(road: &Road, access: u32, mode: Mode) -> (f64, f64) {
    let metres = f64::from(road.metres);
    let (speed, worse) = match mode {
        Mode::Car => {
            let limit = f64::from(road.speed.max(5));
            let speed = if limit >= 80.0 { limit * 0.92 } else { limit * 0.72 };
            let speed = if road.kind == kinds::SERVICE { speed.min(15.0) } else { speed };
            let worse = if road.flags & PRIVATE != 0 { 5.0 } else { 1.0 };
            (speed, if road.flags & ROUGH != 0 { worse * 1.5 } else { worse })
        }
        Mode::Bike if access & BIKE == 0 => (if road.flags & STEPS_UP != 0 { 2.0 } else { 4.5 }, 1.3),
        Mode::Bike => {
            let worse = match road.kind {
                kinds::CYCLEWAY => 0.85,
                kinds::TRUNK | kinds::PRIMARY => 1.7,
                kinds::SECONDARY => 1.25,
                _ => 1.0,
            };
            (if road.flags & ROUGH != 0 { 12.0 } else { 17.0 }, worse)
        }
        Mode::Foot => (
            if road.flags & STEPS_UP != 0 { 2.5 } else { 4.8 },
            if road.kind >= kinds::SECONDARY { 1.15 } else { 1.0 },
        ),
    };
    let speed = if road.kind == kinds::FERRY { 15.0 } else { speed };
    let wait = if road.kind == kinds::FERRY { 600.0 } else { 0.0 };
    (metres / (speed / 3.6) + wait, worse)
}

fn usable(region: &Region, road: &Road, place: u32, mode: Mode) -> bool {
    (mode != Mode::Car || road.flags & ISLAND == 0)
        && [false, true].into_iter().any(|back| link_of(region, road, place, back, mode).is_some())
}

/// The link that leads along a road in one direction.
fn link_of(region: &Region, road: &Road, place: u32, back: bool, mode: Mode) -> Option<(u32, Link)> {
    let from = region.node(if back { road.ends.1 } else { road.ends.0 });
    let mut links = region.links(&from);
    links.find(|(_, link)| link.road == place && link.back == back && link.access & who(mode) != 0)
}

/// The roads near a spot, the nearest first.
fn snaps_in(region: &Region, number: u16, spot: Spot, mode: Mode) -> Vec<Snap> {
    let (x, y) = spot.tile(14);
    let mut found: Vec<Snap> = Vec::new();
    for reach in 1..=6u32 {
        let mut roads: Vec<u32> = (x.saturating_sub(reach)..=x + reach)
            .flat_map(|x| (y.saturating_sub(reach)..=y + reach).map(move |y| (x, y)))
            .flat_map(|(x, y)| region.roads_in(x, y))
            .collect();
        roads.sort_unstable();
        roads.dedup();
        for place in roads {
            let road = region.road(place);
            if road.kind == kinds::FERRY {
                continue;
            }
            let shape = region.shape(&road, false);
            let (mut before, mut best) = (0.0, (f64::MAX, 0.0));
            for pair in shape.windows(2) {
                let (on, share) = spot.on_line(pair[0], pair[1]);
                let (distance, length) = (spot.distance(on), pair[0].distance(pair[1]));
                if distance < best.0 {
                    best = (distance, before + length * share);
                }
                before += length;
            }
            // Most are not worth the look at their links.
            let limit = found.first().map_or(f64::MAX, |nearest| nearest.distance + DETOUR);
            if best.0 < limit && usable(region, &road, place, mode) {
                found.push(Snap { region: number, road: place, share: if before > 0.0 { best.1 / before } else { 0.0 }, distance: best.0 });
                found.sort_by(|a, b| a.distance.total_cmp(&b.distance));
            }
        }
        if !found.is_empty() {
            break;
        }
    }
    let limit = found.first().map_or(0.0, |nearest| nearest.distance + DETOUR);
    found.retain(|snap| snap.distance <= limit);
    found.truncate(4);
    found
}

/// All maps as one net of roads.
///
/// Every map has the whole of the roads that cross its border, so neighbours have some junctions in
/// common. There a way goes on in the other map.
#[derive(Default)]
pub struct World {
    pub regions: Arc<Vec<Region>>,
    /// The number of each region's first link among all links.
    first: Vec<u32>,
    links: usize,
    /// The regions that are used. One that lies within another adds nothing.
    used: Vec<bool>,
    /// The same junction in other maps.
    shared: HashMap<(u16, u32), Vec<(u16, u32)>>,
}

impl World {
    pub fn new(regions: Arc<Vec<Region>>) -> Self {
        let mut first = Vec::new();
        let mut links = 0;
        for region in regions.iter() {
            first.push(links as u32);
            links += region.link_count();
        }
        let mut world = Self { used: vec![true; regions.len()], regions, first, links, shared: HashMap::new() };
        for a in 0..world.regions.len() {
            for b in a + 1..world.regions.len() {
                if world.used[a] && world.used[b] {
                    world.join(a, b);
                }
            }
        }
        world
    }

    fn join(&mut self, a: usize, b: usize) {
        let regions = self.regions.clone();
        let (one, two) = (&regions[a], &regions[b]);
        let (from, to) = (
            Spot { x: one.bounds.from.x.max(two.bounds.from.x), y: one.bounds.from.y.max(two.bounds.from.y) },
            Spot { x: one.bounds.to.x.min(two.bounds.to.x), y: one.bounds.to.y.min(two.bounds.to.y) },
        );
        if from.x > to.x || from.y > to.y {
            return;
        }
        let both = Bounds { from, to };
        let (small, large, swapped) = if one.nodes() <= two.nodes() { (one, two, false) } else { (two, one, true) };
        let here = |region: &Region| -> Vec<(Spot, u32)> {
            let nodes = (0..region.nodes() as u32).map(|place| (region.node(place).spot, place));
            nodes.filter(|(spot, _)| both.has(*spot)).collect()
        };
        let known: HashMap<Spot, u32> = here(small).into_iter().collect();
        let pairs: Vec<_> = here(large).into_iter().filter_map(|(spot, place)| Some((*known.get(&spot)?, place))).collect();
        if pairs.len() * 3 > small.nodes() {
            // Most of the small one is in the large one too.
            self.used[if swapped { b } else { a }] = false;
            return;
        }
        for (small, large) in pairs {
            let (one, two) = if swapped { (large, small) } else { (small, large) };
            self.shared.entry((a as u16, one)).or_default().push((b as u16, two));
            self.shared.entry((b as u16, two)).or_default().push((a as u16, one));
        }
    }

    fn region(&self, number: u16) -> &Region {
        &self.regions[usize::from(number)]
    }

    fn has(&self, spot: Spot) -> bool {
        self.regions.iter().any(|region| region.bounds.has(spot))
    }

    fn whole(&self, region: u16, link: u32) -> u32 {
        self.first[usize::from(region)] + link
    }

    fn part(&self, link: u32) -> (u16, u32) {
        let region = self.first.partition_point(|first| *first <= link) - 1;
        (region as u16, link - self.first[region])
    }

    /// The roads near a spot in all maps, the nearest first.
    fn snaps(&self, spot: Spot, mode: Mode) -> Vec<Snap> {
        let mut found: Vec<Snap> = self
            .regions
            .iter()
            .enumerate()
            .filter(|(number, region)| self.used[*number] && region.bounds.has(spot))
            .flat_map(|(number, region)| snaps_in(region, number as u16, spot, mode))
            .collect();
        found.sort_by(|a, b| a.distance.total_cmp(&b.distance));
        found.truncate(4);
        found
    }
}

#[derive(PartialEq)]
struct Open {
    /// What the whole way costs at least.
    cost: f64,
    link: u32,
    spent: f64,
}

impl Eq for Open {}

impl Ord for Open {
    fn cmp(&self, other: &Self) -> Ordering {
        other.cost.total_cmp(&self.cost)
    }
}

impl PartialOrd for Open {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Whether it is allowed to go from one road to another at a node.
fn allowed(region: &Region, node: u32, flags: u32, from: u32, to: u32, mode: Mode) -> bool {
    if mode != Mode::Car || flags & BANS == 0 {
        return true;
    }
    let bans = region.bans(node);
    let mut here = bans.iter().filter(|ban| ban.from == from);
    let only: Vec<_> = here.clone().filter(|ban| ban.only).collect();
    !here.any(|ban| !ban.only && ban.to == to) && (only.is_empty() || only.iter().any(|ban| ban.to == to))
}

/// A road of the way, in the map that it was found in.
#[derive(Clone, Copy)]
struct Part {
    region: u16,
    link: Link,
}

/// A way as links, with the part of the first that lies before it, and of the last that is used.
struct Way {
    parts: Vec<Part>,
    from: f64,
    to: f64,
}

const NONE: u32 = u32::MAX;
/// The goal stands for a link of its own.
const GOAL: u32 = u32::MAX - 1;

impl World {
    /// The number that a road which ends at a junction has in another map.
    fn copy_of(&self, region: &Region, road: &Road, link: &Link, map: u16, junction: u32) -> u32 {
        let shape = region.shape(road, link.back);
        let before = shape.len().checked_sub(2).map(|place| shape[place]);
        let other = self.region(map);
        let ends = [false, true].into_iter().flat_map(|back| {
            // One-way roads leave no junction that they end at, so all roads around it are looked at.
            let (x, y) = other.node(junction).spot.tile(14);
            other.roads_in(x, y).into_iter().map(move |place| (place, back))
        });
        ends.filter_map(|(place, back)| {
            let road = other.road(place);
            let end = if back { road.ends.0 } else { road.ends.1 };
            let shape = if end == junction { other.shape(&road, back) } else { return None };
            (shape.len().checked_sub(2).map(|place| shape[place]) == before).then_some(place)
        })
        .next()
        .unwrap_or(NONE)
    }

    fn find(&self, wish: &Wish, start: &Snap, goal: &Snap, extra: &Delays, prune: bool) -> Option<Way> {
        let mode = wish.mode;
        let (near, far) = (self.region(start.region), self.region(goal.region));
        let (first, last) = (near.road(start.road), far.road(goal.road));
        let share = |snap: &Snap, back: bool| if back { 1.0 - snap.share } else { snap.share };
        if (start.region, start.road) == (goal.region, goal.road) {
            let back = goal.share < start.share;
            if let Some((_, link)) = link_of(near, &first, start.road, back, mode) {
                let parts = vec![Part { region: start.region, link }];
                return Some(Way { parts, from: share(start, back), to: share(goal, back) });
            }
        }
        // Seconds, and what makes them feel longer.
        let price = |region: u16, road: &Road, place: u32, access: u32| {
            let (seconds, mut worse) = effort(road, access, mode);
            let avoided = mode == Mode::Car
                && (wish.no_tolls && road.flags & TOLL != 0 || wish.no_motorways && road.kind == kinds::MOTORWAY)
                || wish.no_ferries && road.kind == kinds::FERRY;
            if avoided {
                worse *= AVOIDED;
            }
            let id = (region, place);
            for slower in [wish.delays.get(&id).filter(|_| mode == Mode::Car), extra.get(&id)].into_iter().flatten() {
                worse *= f64::from(*slower);
            }
            seconds * worse
        };
        let ends: Vec<(u32, Link)> = [false, true]
            .into_iter()
            .filter_map(|back| link_of(far, &last, goal.road, back, mode))
            .map(|(place, link)| (self.whole(goal.region, place), link))
            .collect();
        let target = far.shape(&last, false).first().copied()?;
        let origin = near.shape(&first, false).first().copied()?;
        let fastest = match mode {
            Mode::Car => 130.0 / 3.6,
            // The factor for cycleways makes them look faster.
            Mode::Bike => 20.0 / 3.6,
            Mode::Foot => 4.8 / 3.6,
        };
        // The target is only one end of the last road.
        let slack = f64::from(last.metres);
        let least = |spot: Spot| (spot.distance(target) - slack).max(0.0) / fastest;

        let mut spent = vec![f32::INFINITY; self.links];
        let mut before = vec![NONE; self.links];
        let mut open = BinaryHeap::new();
        for back in [false, true] {
            let Some((place, link)) = link_of(near, &first, start.road, back, mode) else {
                continue;
            };
            let mut cost = price(start.region, &first, start.road, link.access) * (1.0 - share(start, back));
            let shape = near.shape(&first, back);
            // Who drives does not want to turn round.
            let wrong = wish.heading.zip(shape.first().zip(shape.last())).is_some_and(|(heading, (from, to))| {
                bend(heading, from.bearing(*to)).abs() > 100.0
            });
            if wrong {
                cost += WRONG_WAY * 3.0;
            }
            let place = self.whole(start.region, place);
            spent[place as usize] = cost as f32;
            open.push(Open { cost: cost + least(near.node(link.to).spot), link: place, spent: cost });
        }
        let mut finish = (f64::INFINITY, NONE, 0);
        while let Some(next) = open.pop() {
            if next.link == GOAL {
                break;
            }
            if next.spent > f64::from(spent[next.link as usize]) + 1e-3 {
                continue;
            }
            let (number, place) = self.part(next.link);
            let region = self.region(number);
            let here = region.link(place);
            let node = region.node(here.to);
            if mode == Mode::Car && node.flags & NO_CARS != 0 {
                continue;
            }
            let road = region.road(here.road);
            let only_large = prune && node.spot.distance(target) > NEAR && node.spot.distance(origin) > NEAR;
            // At a border, the map that has the most roads at the junction has all of them, and their bans.
            let roads = |map: u16, junction: u32| self.region(map).links(&self.region(map).node(junction)).count();
            let own = roads(number, here.to);
            let mut maps = vec![(number, here.to, here.road)];
            for (map, junction) in self.shared.get(&(number, here.to)).into_iter().flatten().copied() {
                let count = roads(map, junction);
                if count < own {
                    continue;
                }
                if count > own {
                    maps.clear();
                }
                // As many, but maybe others.
                maps.push((map, junction, self.copy_of(region, &road, &here, map, junction)));
            }
            for (there, junction, came) in maps {
                let map = self.region(there);
                let at = map.node(junction);
                for (place, link) in map.links(&at) {
                    if link.access & who(mode) == 0 || link.road == came && link.to != junction {
                        continue;
                    }
                    let way = map.road(link.road);
                    if only_large && way.kind < kinds::TERTIARY && way.flags & LINK == 0 {
                        continue;
                    }
                    if !allowed(map, junction, at.flags, came, link.road, mode) {
                        continue;
                    }
                    let place = self.whole(there, place);
                    let whole = price(there, &way, link.road, link.access);
                    let mut extra = if mode == Mode::Car && node.flags & LIGHTS != 0 { 8.0 } else { 0.0 };
                    if mode != Mode::Foot && map.text(way.name) != region.text(road.name) {
                        extra += 4.0;
                    }
                    for (number, (end, _)) in ends.iter().enumerate() {
                        if *end == place {
                            let cost = next.spent + extra + whole * share(goal, link.back);
                            if cost < finish.0 {
                                finish = (cost, next.link, number);
                                open.push(Open { cost, link: GOAL, spent: cost });
                            }
                        }
                    }
                    let cost = next.spent + extra + whole;
                    if (cost as f32) < spent[place as usize] {
                        spent[place as usize] = cost as f32;
                        before[place as usize] = next.link;
                        open.push(Open { cost: cost + least(map.node(link.to).spot), link: place, spent: f64::from(cost as f32) });
                    }
                }
            }
        }
        if finish.1 == NONE {
            return None;
        }
        let mut parts = vec![Part { region: goal.region, link: ends[finish.2].1 }];
        let mut place = finish.1;
        while place != NONE && parts.len() <= self.links {
            let (region, link) = self.part(place);
            parts.push(Part { region, link: self.region(region).link(link) });
            place = before[place as usize];
        }
        parts.reverse();
        let (first_back, last_back) = (parts[0].link.back, parts[parts.len() - 1].link.back);
        Some(Way { parts, from: share(start, first_back), to: share(goal, last_back) })
    }
}

/// From one direction to another in degrees. To the right is more than 0.
fn bend(from: f64, to: f64) -> f64 {
    (to - from + 180.0).rem_euclid(360.0) - 180.0
}

/// The direction in which a road arrives at its end, or leaves its beginning.
fn direction(shape: &[Spot], leaves: bool) -> f64 {
    /// The very first metres are often drawn crooked.
    const LOOK: f64 = 18.0;
    let at = |place: usize| shape[if leaves { place } else { shape.len() - 1 - place }];
    let mut far = 0.0;
    for place in 1..shape.len() {
        far += at(place - 1).distance(at(place));
        if far >= LOOK || place == shape.len() - 1 {
            return if leaves { at(0).bearing(at(place)) } else { at(place).bearing(at(0)) };
        }
    }
    0.0
}

/// What to do where a road ends, if anything.
fn turn_at(world: &World, from: &Part, to: &Part, mode: Mode) -> Option<Turn> {
    let (old, region) = (world.region(from.region), world.region(to.region));
    let (before, after) = (old.road(from.link.road), region.road(to.link.road));
    if after.kind == kinds::FERRY && before.kind != kinds::FERRY {
        return Some(Turn::Ferry);
    }
    // At a border, the next map knows the junction too.
    let entry = if from.region == to.region {
        from.link.to
    } else {
        world.shared.get(&(from.region, from.link.to))?.iter().find(|(number, _)| *number == to.region)?.1
    };
    let node = region.node(entry);
    let arrives = direction(&old.shape(&before, from.link.back), false);
    let angle = bend(arrives, direction(&region.shape(&after, to.link.back), true));
    let small = |road: &Road| matches!(road.kind, kinds::SERVICE | kinds::TRACK) || road.flags & PRIVATE != 0;
    let others: Vec<(f64, Road)> = region
        .links(&node)
        .filter(|(_, link)| link.access & who(mode) != 0 && link.road != to.link.road)
        .filter(|(_, link)| from.region != to.region || link.road != from.link.road)
        .map(|(_, link)| (link, region.road(link.road)))
        .filter(|(_, road)| !(mode == Mode::Car && small(road) && !small(&after)))
        .map(|(link, road)| (bend(arrives, direction(&region.shape(&road, link.back), true)), road))
        // The road that the way comes from, in the next map.
        .filter(|(back, _)| from.region == to.region || back.abs() < 170.0)
        .collect();
    if others.is_empty() {
        return None;
    }
    let large = |road: &Road| road.kind >= kinds::TRUNK;
    let is_link = |road: &Road| road.flags & LINK != 0;
    if large(&before) && !is_link(&before) && is_link(&after) {
        let right = others.iter().all(|(other, _)| *other < angle);
        return Some(if right { Turn::ExitRight } else { Turn::ExitLeft });
    }
    if is_link(&before) && large(&after) && !is_link(&after) && angle.abs() < 50.0 {
        return Some(Turn::Merge);
    }
    let (name, old_name) = (region.text(after.name), old.text(before.name));
    let same = name == old_name && (!name.is_empty() || region.text(after.number) == old.text(before.number));
    let lesser = others.iter().all(|(_, road)| road.kind < after.kind || is_link(road) && !is_link(&after));
    if angle.abs() <= 35.0 || same && lesser && angle.abs() < 60.0 {
        let beside = others.iter().filter(|(other, _)| (other - angle).abs() < 50.0 && other.abs() <= 45.0);
        let beside: Vec<_> = beside.collect();
        if beside.is_empty() || same && lesser || mode == Mode::Foot && angle.abs() < 20.0 {
            return None;
        }
        // Straight on, while another road only leaves at an angle.
        if angle.abs() < 12.0 && beside.iter().all(|(other, road)| other.abs() > 25.0 && road.kind <= after.kind) {
            return None;
        }
        let left = beside.iter().all(|(other, _)| *other > angle);
        return Some(if left { Turn::KeepLeft } else { Turn::KeepRight });
    }
    Some(match (angle.abs(), angle > 0.0) {
        (size, _) if size > 168.0 => Turn::Around,
        (size, true) if size > 120.0 => Turn::SharpRight,
        (size, false) if size > 120.0 => Turn::SharpLeft,
        (size, true) if size > 50.0 => Turn::Right,
        (size, false) if size > 50.0 => Turn::Left,
        (_, true) => Turn::SlightRight,
        (_, false) => Turn::SlightLeft,
    })
}

/// Where the arrows of a lane lead: "through;right".
fn arrows(lane: &str) -> u8 {
    lane.split(';').fold(0, |arrows, arrow| {
        arrows
            | match arrow.trim() {
                "reverse" => AROUND,
                "sharp_left" => SHARP_LEFT,
                "left" => LEFT,
                "slight_left" | "merge_to_left" => SLIGHT_LEFT,
                "through" | "none" | "" => THROUGH,
                "slight_right" | "merge_to_right" => SLIGHT_RIGHT,
                "right" => RIGHT,
                "sharp_right" => SHARP_RIGHT,
                _ => 0,
            }
    })
}

/// The lanes of a road before a turn. None, if the arrows do not lead there.
fn lanes_for(text: &str, turn: Turn) -> Vec<Lane> {
    let lanes: Vec<u8> = text.split('|').map(arrows).collect();
    if lanes.len() < 2 {
        return Vec::new();
    }
    // The fitting arrow, and what is meant by it where nobody painted that one.
    let wanted: &[u8] = match turn {
        Turn::Left => &[LEFT, SHARP_LEFT, SLIGHT_LEFT],
        Turn::SharpLeft => &[SHARP_LEFT, LEFT],
        Turn::SlightLeft | Turn::KeepLeft | Turn::ExitLeft => &[SLIGHT_LEFT, LEFT, THROUGH],
        Turn::Right => &[RIGHT, SHARP_RIGHT, SLIGHT_RIGHT],
        Turn::SharpRight => &[SHARP_RIGHT, RIGHT],
        Turn::SlightRight | Turn::KeepRight | Turn::ExitRight => &[SLIGHT_RIGHT, RIGHT, THROUGH],
        Turn::Around => &[AROUND, LEFT],
        _ => return Vec::new(),
    };
    let Some(arrow) = wanted.iter().find(|arrow| lanes.iter().any(|lane| lane & **arrow != 0)) else {
        return Vec::new();
    };
    lanes.into_iter().map(|arrows| Lane { arrows, good: arrows & arrow != 0 }).collect()
}

fn describe(world: &World, way: &Way, goal: Spot, mode: Mode) -> Route {
    let mut route = Route {
        mode,
        spots: Vec::new(),
        metres: Vec::new(),
        seconds: Vec::new(),
        steps: Vec::new(),
        bounds: Bounds::NOTHING,
        tolls: false,
        ferries: false,
        roads: Vec::new(),
        limits: Vec::new(),
    };
    let step = |turn: Turn, at: f64, region: &Region, road: &Road, exit: &str| Step {
        turn,
        at,
        name: region.text(road.name).to_string(),
        number: region.text(road.number).to_string(),
        toward: region.text(road.toward).to_string(),
        exit: exit.to_string(),
        lanes: Vec::new(),
    };
    let (mut metres, mut seconds) = (0.0, 0.0);
    // Where the roundabout that we are in began, and the exits that were passed.
    let mut round: Option<(usize, u8)> = None;
    let last = way.parts.len() - 1;
    for (place, part) in way.parts.iter().enumerate() {
        let (region, link) = (world.region(part.region), &part.link);
        let road = region.road(link.road);
        route.tolls |= road.flags & TOLL != 0;
        route.ferries |= road.kind == kinds::FERRY;
        route.roads.push((metres, (part.region, link.road)));
        if route.limits.last().is_none_or(|(_, limit)| *limit != road.limit) {
            route.limits.push((metres, road.limit));
        }
        if place == 0 {
            route.steps.push(step(Turn::Depart, 0.0, region, &road, ""));
        } else {
            let from = way.parts[place - 1];
            let old = world.region(from.region);
            let node = old.node(from.link.to);
            let before = old.road(from.link.road);
            let circles = |road: &Road| road.flags & ROUNDABOUT != 0;
            if mode == Mode::Car && node.flags & LIGHTS != 0 {
                seconds += 8.0;
            }
            match (circles(&before), circles(&road)) {
                (_, true) => {
                    let (_, passed) = round.get_or_insert_with(|| {
                        route.steps.push(step(Turn::Roundabout(0), metres, region, &road, ""));
                        (route.steps.len() - 1, 0)
                    });
                    let leaves = |link: &Link| link.access & who(mode) != 0 && !circles(&region.road(link.road));
                    if circles(&before) && from.region == part.region && region.links(&node).any(|(_, link)| leaves(&link)) {
                        *passed = passed.saturating_add(1);
                    }
                }
                (true, false) if round.is_some() => {
                    if let Some((begun, passed)) = round.take() {
                        let at = route.steps[begun].at;
                        route.steps[begun] = step(Turn::Roundabout(passed.saturating_add(1)), at, region, &road, "");
                    }
                }
                _ => {
                    if let Some(turn) = turn_at(world, &from, part, mode) {
                        let exit = if matches!(turn, Turn::ExitLeft | Turn::ExitRight) { old.text(node.exit) } else { "" };
                        let mut step = step(turn, metres, region, &road, exit);
                        if mode == Mode::Car {
                            let arrows = if from.link.back { before.lanes.1 } else { before.lanes.0 };
                            step.lanes = lanes_for(old.text(arrows), turn);
                        }
                        route.steps.push(step);
                    }
                }
            }
        }
        let shape = region.shape(&road, link.back);
        let length: f64 = shape.windows(2).map(|pair| pair[0].distance(pair[1])).sum();
        let from = if place == 0 { way.from * length } else { 0.0 };
        let to = if place == last { way.to * length } else { length };
        let (time, _) = effort(&road, link.access, mode);
        let pace = if length > 0.0 { time / length } else { 0.0 };
        let mut add = |spot: Spot, here: f64| {
            route.bounds.add(spot);
            if route.spots.last() != Some(&spot) || route.spots.len() < 2 {
                route.spots.push(spot);
                route.metres.push(metres + here);
                route.seconds.push(seconds + here * pace);
            }
        };
        let mut passed = 0.0;
        let at = |wanted: f64| {
            let mut passed = 0.0;
            for pair in shape.windows(2) {
                let part = pair[0].distance(pair[1]);
                if passed + part >= wanted && part > 0.0 {
                    return pair[0].between(pair[1], ((wanted - passed) / part).clamp(0.0, 1.0));
                }
                passed += part;
            }
            shape.last().copied().unwrap_or_default()
        };
        add(at(from), 0.0);
        for (number, spot) in shape.iter().enumerate() {
            if number > 0 {
                passed += shape[number - 1].distance(*spot);
            }
            if passed > from && passed < to {
                add(*spot, passed - from);
            }
        }
        let used = (to - from).max(0.0);
        add(at(to), used);
        metres += used;
        seconds += used * pace;
    }
    let end = route.spots.len();
    let side = if end > 1 {
        bend(route.spots[end - 2].bearing(route.spots[end - 1]), route.spots[end - 1].bearing(goal))
    } else {
        0.0
    };
    let turn = if side < 0.0 { Turn::ArriveLeft } else { Turn::ArriveRight };
    let empty = String::new;
    route.steps.push(Step { turn, at: metres, name: empty(), number: empty(), toward: empty(), exit: empty(), lanes: Vec::new() });
    without_kinks(&mut route.steps, mode);
    route
}

/// A path that crosses a street first turns left and then right at once. Nobody needs to hear that.
fn without_kinks(steps: &mut Vec<Step>, mode: Mode) {
    let side = |turn: Turn| match turn {
        Turn::Left | Turn::SlightLeft | Turn::SharpLeft | Turn::KeepLeft => -1,
        Turn::Right | Turn::SlightRight | Turn::SharpRight | Turn::KeepRight => 1,
        _ => 0,
    };
    let close = if mode == Mode::Car { 12.0 } else { 20.0 };
    let mut place = 1;
    while place + 1 < steps.len() {
        let (before, here, next) = (&steps[place - 1], &steps[place], &steps[place + 1]);
        let opposite = side(here.turn) * side(next.turn) == -1;
        if opposite && next.at - here.at < close && next.name == before.name && next.number == before.number {
            steps.drain(place..place + 2);
        } else {
            place += 1;
        }
    }
}

impl World {
    /// The ways from one place to the next, the best first. Others are only looked for if `others` says so.
    fn leg(&self, wish: &Wish, from: Spot, to: Spot, others: bool) -> Result<Vec<Route>, String> {
        let mode = wish.mode;
        let long = mode == Mode::Car && from.distance(to) > LONG;
        let (starts, goals) = (self.snaps(from, mode), self.snaps(to, mode));
        let mut pairs: Vec<_> = starts.iter().flat_map(|start| goals.iter().map(move |goal| (start, goal))).collect();
        pairs.sort_by(|a, b| (a.0.distance + a.1.distance).total_cmp(&(b.0.distance + b.1.distance)));
        for (start, goal) in pairs.into_iter().take(6) {
            let mut extra = Delays::new();
            let pruned = if long { self.find(wish, start, goal, &extra, true) } else { None };
            let prune = pruned.is_some();
            let Some(way) = pruned.or_else(|| self.find(wish, start, goal, &extra, false)) else {
                continue;
            };
            let mut routes = vec![describe(self, &way, to, mode)];
            let length = routes[0].length();
            // What was used already looks longer, until another way is better.
            for _ in 0..if others && length > 1_500.0 { 4 } else { 0 } {
                let ends = if mode == Mode::Car { 400.0 } else { 120.0 };
                let latest = &routes[routes.len() - 1];
                for (at, road) in &latest.roads {
                    if *at > ends && *at < latest.length() - ends {
                        *extra.entry(*road).or_insert(1.0) *= 1.45;
                    }
                }
                let Some(way) = self.find(wish, start, goal, &extra, prune) else {
                    break;
                };
                let other = describe(self, &way, to, mode);
                let same = routes.iter().map(|known| shared_part(known, &other)).fold(0.0, f64::max);
                if other.time() <= routes[0].time() * OTHER_TIME + 60.0 && same <= OTHER_SAME {
                    routes.push(other);
                    if routes.len() == 3 {
                        break;
                    }
                } else if same < OTHER_SAME {
                    // Everything else takes even longer.
                    break;
                } else {
                    for (_, road) in &other.roads {
                        *extra.entry(*road).or_insert(1.0) *= 1.2;
                    }
                }
            }
            return Ok(routes);
        }
        Err(match mode {
            Mode::Car => "No road leads there by car.",
            Mode::Bike => "No way leads there by bicycle.",
            Mode::Foot => "No way leads there on foot.",
        }
        .to_string())
    }

    /// The ways that fit a wish, the best first. There is only one if it has stops.
    pub fn routes(&self, wish: &Wish, others: bool) -> Result<Vec<Route>, String> {
        for (place, spot) in wish.places.iter().enumerate() {
            if !self.has(*spot) {
                let what = match place {
                    0 => "where the route begins",
                    place if place + 1 == wish.places.len() => "where the route ends",
                    _ => "one of the stops",
                };
                return Err(format!("There is no map of {what}. Get the map of that region first."));
            }
        }
        let legs = wish.places.len().saturating_sub(1);
        if legs <= 1 {
            let (Some(from), Some(to)) = (wish.places.first(), wish.places.get(1)) else {
                return Err("The route has no end.".to_string());
            };
            return self.leg(wish, *from, *to, others);
        }
        let mut whole: Option<Route> = None;
        let mut wish = wish.clone();
        for place in 0..legs {
            let leg = self.leg(&wish, wish.places[place], wish.places[place + 1], false)?.swap_remove(0);
            let end = leg.spots.len();
            wish.heading = (end > 1).then(|| leg.spots[end - 2].bearing(leg.spots[end - 1]));
            whole = Some(match whole {
                None => leg,
                Some(before) => joined(before, leg, place as u8 - 1),
            });
        }
        whole.map(|route| vec![route]).ok_or_else(|| "The route has no end.".to_string())
    }
}

/// Which part of a route uses the roads of another one.
pub fn shared_part(known: &Route, other: &Route) -> f64 {
    let roads: std::collections::HashSet<RoadId> = known.roads.iter().map(|(_, road)| *road).collect();
    let ends = other.roads.iter().skip(1).map(|(at, _)| *at).chain([other.length()]);
    let same: f64 = other.roads.iter().zip(ends).filter(|((_, road), _)| roads.contains(road)).map(|((at, _), end)| end - at).sum();
    same / other.length().max(1.0)
}

/// Puts a leg behind the legs before it. Where they meet is stop number `stop`.
pub fn joined(mut route: Route, leg: Route, stop: u8) -> Route {
    let (metres, seconds) = (route.length(), route.time());
    if let Some(end) = route.steps.last_mut() {
        end.turn = Turn::Stop(stop);
    }
    route.spots.extend(leg.spots);
    route.metres.extend(leg.metres.iter().map(|at| at + metres));
    route.seconds.extend(leg.seconds.iter().map(|at| at + seconds));
    route.steps.extend(leg.steps.into_iter().map(|step| Step { at: step.at + metres, ..step }));
    route.roads.extend(leg.roads.iter().map(|(at, road)| (at + metres, *road)));
    route.limits.extend(leg.limits.iter().map(|(at, limit)| (at + metres, *limit)));
    route.bounds.add(leg.bounds.from);
    route.bounds.add(leg.bounds.to);
    route.tolls |= leg.tolls;
    route.ferries |= leg.ferries;
    route
}

/// The order of stops with the shortest way as the crow flies. The ends stay where they are.
pub fn best_order(places: &[Spot]) -> Vec<usize> {
    let count = places.len();
    if !(4..=10).contains(&count) {
        return (0..count).collect();
    }
    let middle = count - 2;
    let far = |a: usize, b: usize| places[a].distance(places[b]);
    // The shortest way through a set of stops that ends at one of them.
    let mut best = vec![vec![(f64::INFINITY, 0usize); middle]; 1 << middle];
    for stop in 0..middle {
        best[1 << stop][stop] = (far(0, stop + 1), stop);
    }
    for set in 1..1usize << middle {
        for end in (0..middle).filter(|end| set & 1 << end != 0) {
            let (length, _) = best[set][end];
            for next in (0..middle).filter(|next| set & 1 << next == 0) {
                let longer = length + far(end + 1, next + 1);
                if longer < best[set | 1 << next][next].0 {
                    best[set | 1 << next][next] = (longer, end);
                }
            }
        }
    }
    let mut set = (1 << middle) - 1;
    let last = |end: usize| best[set][end].0 + far(end + 1, count - 1);
    let mut end = (0..middle).min_by(|a, b| last(*a).total_cmp(&last(*b))).unwrap_or(0);
    let mut order = vec![count - 1];
    for _ in 0..middle {
        order.push(end + 1);
        let before = best[set][end].1;
        set &= !(1 << end);
        end = before;
    }
    order.push(0);
    order.reverse();
    order
}

/// The name of the road next to a spot, and how far away it is.
pub fn nearest_road(regions: &[Region], spot: Spot) -> Option<(String, f64)> {
    let near = regions.iter().enumerate().filter(|(_, region)| region.bounds.has(spot)).filter_map(|(number, region)| {
        let snap = *snaps_in(region, number as u16, spot, Mode::Foot).first()?;
        let road = region.road(snap.road);
        let name = [region.text(road.name), region.text(road.number)].into_iter().find(|name| !name.is_empty());
        Some((name.unwrap_or("").to_string(), snap.distance))
    });
    near.min_by(|a, b| a.1.total_cmp(&b.1)).filter(|(name, _)| !name.is_empty())
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::time::Instant;
    use crate::compass::build::build;
    use crate::compass::pbf::tests::Writer;
    use crate::compass::pbf::Kind;
    use std::path::PathBuf;

    /// A test's own map. It is deleted with this.
    pub struct Made(pub Arc<Vec<Region>>, PathBuf);

    impl Drop for Made {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(self.1.with_extension("map"));
        }
    }

    pub fn made(name: &str, writer: &mut Writer) -> Made {
        let data = std::env::temp_dir().join(format!("compass-{name}-{}.pbf", std::process::id()));
        let map = data.with_extension("map");
        std::fs::write(&data, writer.finish()).unwrap();
        build(&data, &map, name, |_| {}).unwrap();
        std::fs::remove_file(&data).unwrap();
        Made(Arc::new(vec![Region::open(&map).unwrap()]), data)
    }

    pub fn route(regions: &Arc<Vec<Region>>, from: Spot, to: Spot, mode: Mode, heading: Option<f64>) -> Result<Route, String> {
        let wish = Wish { mode, places: vec![from, to], heading, ..Wish::default() };
        Ok(World::new(regions.clone()).routes(&wish, false)?.swap_remove(0))
    }

    /// Streets like a chessboard, 100 metres apart: column c and row r meet at node 10 r + c.
    pub fn town() -> Writer {
        let mut writer = Writer::default();
        for row in 0..4 {
            for column in 0..4 {
                writer.node(row * 10 + column + 1, at(row as f64, column as f64), &[]);
            }
        }
        for line in 0..4i64 {
            let names = ["First", "Second", "Third", "Fourth"];
            let row: Vec<_> = (0..4).map(|column| line * 10 + column + 1).collect();
            let column: Vec<_> = (0..4).map(|row| row * 10 + line + 1).collect();
            writer.way(100 + line, &row, &[("highway", "residential"), ("name", &format!("{} Street", names[line as usize]))]);
            writer.way(200 + line, &column, &[("highway", "residential"), ("name", &format!("{} Avenue", names[line as usize]))]);
        }
        writer
    }

    /// Row 0 is the one in the south.
    pub fn at(row: f64, column: f64) -> (f64, f64) {
        (row * 0.0009, column * 0.0009)
    }

    pub fn spot(row: f64, column: f64) -> Spot {
        let (lat, lon) = at(row, column);
        Spot::from_degrees(lat, lon)
    }

    fn turns(route: &Route) -> Vec<(Turn, &str)> {
        route.steps.iter().map(|step| (step.turn, step.name.as_str())).collect()
    }

    #[test]
    fn a_way_through_a_town_has_its_turns() {
        let map = made("town", &mut town());
        // From the middle of a block in the south-west to one in the north-east.
        let way = route(&map.0, spot(0.0, 0.5), spot(3.0, 2.5), Mode::Car, None).unwrap();
        assert!((way.length() - 501.0).abs() < 3.0, "{}", way.length());
        let steps = turns(&way);
        assert_eq!(steps.first().unwrap(), &(Turn::Depart, "First Street"));
        assert!(matches!(steps.last().unwrap().0, Turn::ArriveLeft | Turn::ArriveRight));
        assert!(steps.iter().filter(|(turn, _)| *turn == Turn::Left).count() == 1, "{steps:?}");
        // On one street, in both directions.
        let back = route(&map.0, spot(1.0, 2.6), spot(1.02, 0.2), Mode::Foot, None).unwrap();
        assert!((back.length() - 240.0).abs() < 2.0);
        assert_eq!(turns(&back), [(Turn::Depart, "Second Street"), (Turn::ArriveRight, "")]);
        assert!((back.time() - back.length() / (4.8 / 3.6)).abs() < 1.0);
    }

    #[test]
    fn one_way_streets_and_banned_turns_are_kept() {
        let mut writer = town();
        // From the south into First Avenue, whose way to Second Street is banned.
        writer.relation(
            1,
            &[(Kind::Way, 200, "from"), (Kind::Node, 11, "via"), (Kind::Way, 101, "to")],
            &[("type", "restriction"), ("restriction", "no_right_turn")],
        );
        let map = made("bans", &mut writer);
        let way = route(&map.0, spot(0.5, 0.0), spot(1.0, 0.5), Mode::Car, None).unwrap();
        assert!(way.length() > 250.0, "{}", way.length());
        let walk = route(&map.0, spot(0.5, 0.0), spot(1.0, 0.5), Mode::Foot, None).unwrap();
        assert!(walk.length() < 102.0, "{}", walk.length());

        let mut writer = Writer::default();
        for (id, row, column) in [(1, 0.0, 0.0), (2, 0.0, 1.0), (3, 1.0, 1.0), (4, 1.0, 0.0)] {
            writer.node(id, at(row, column), &[]);
        }
        writer.way(1, &[1, 2, 3, 4, 1], &[("highway", "residential"), ("oneway", "yes")]);
        let map = made("oneway", &mut writer);
        let way = route(&map.0, spot(0.0, 0.6), spot(0.0, 0.4), Mode::Car, None).unwrap();
        assert!((way.length() - 380.0).abs() < 3.0, "{}", way.length());
        assert!(route(&map.0, spot(0.0, 0.6), spot(0.0, 0.4), Mode::Foot, None).unwrap().length() < 21.0);
    }

    #[test]
    fn exits_of_a_roundabout_are_counted() {
        let mut writer = Writer::default();
        // A circle with four arms: south (10), east (20), north (30), west (40). It turns left.
        for (id, row, column) in [
            (1, -0.2, 0.0), (2, 0.0, 0.2), (3, 0.2, 0.0), (4, 0.0, -0.2),
            (10, -2.0, 0.0), (20, 0.0, 2.0), (30, 2.0, 0.0), (40, 0.0, -2.0),
        ] {
            writer.node(id, at(row, column), &[]);
        }
        writer.way(1, &[1, 2, 3, 4, 1], &[("highway", "primary"), ("junction", "roundabout")]);
        for (id, name) in [(1, "South"), (2, "East"), (3, "North"), (4, "West")] {
            writer.way(10 + id, &[id, id * 10], &[("highway", "primary"), ("name", name)]);
        }
        let map = made("round", &mut writer);
        for (row, column, exit, name) in [(0.0, 1.8, 1, "East"), (1.8, 0.0, 2, "North"), (0.0, -1.8, 3, "West")] {
            let way = route(&map.0, spot(-1.8, 0.0), spot(row, column), Mode::Car, None).unwrap();
            assert_eq!(turns(&way)[1], (Turn::Roundabout(exit), name));
            assert_eq!(way.steps.len(), 3);
        }
    }

    #[test]
    fn a_bollard_stops_only_cars_and_a_missing_map_is_said() {
        let mut writer = Writer::default();
        writer.node(1, at(0.0, 0.0), &[]).node(2, at(0.0, 4.0), &[("barrier", "bollard")]).node(3, at(0.0, 9.0), &[]);
        writer.way(1, &[1, 2, 3], &[("highway", "residential")]);
        let map = made("bollard", &mut writer);
        assert!(route(&map.0, spot(0.0, 0.5), spot(0.0, 7.0), Mode::Car, None).is_err());
        assert!(route(&map.0, spot(0.0, 0.5), spot(0.0, 7.0), Mode::Bike, None).is_ok());
        // Close to it, a car at least gets as far as it can.
        assert!(route(&map.0, spot(0.0, 0.5), spot(0.0, 4.5), Mode::Car, None).unwrap().length() < 351.0);
        assert!(route(&map.0, spot(50.0, 0.5), spot(0.0, 1.5), Mode::Car, None).unwrap_err().contains("begins"));
    }

    #[test]
    fn a_motorway_is_left_by_its_exit() {
        let mut writer = Writer::default();
        for (id, row, column, tags) in [
            (1, 0.0, 0.0, &[][..]), (2, 0.0, 5.0, &[("highway", "motorway_junction"), ("ref", "12")][..]),
            (3, 0.0, 10.0, &[]), (4, -0.5, 7.0, &[]), (5, -3.0, 8.0, &[]),
        ] {
            writer.node(id, at(row, column), tags);
        }
        writer.way(1, &[1, 2, 3], &[("highway", "motorway"), ("ref", "A 1")]);
        writer.way(2, &[2, 4], &[("highway", "motorway_link"), ("oneway", "yes"), ("destination", "Harbour;Centre")]);
        writer.way(3, &[4, 5], &[("highway", "primary"), ("name", "Harbour Road")]);
        let map = made("motorway", &mut writer);
        let way = route(&map.0, spot(0.0, 1.0), spot(-2.5, 7.8), Mode::Car, None).unwrap();
        let exit = &way.steps[1];
        assert_eq!((exit.turn, exit.exit.as_str(), exit.toward.as_str()), (Turn::ExitRight, "12", "Harbour, Centre"));
    }

    /// `COMPASS_MAP=x.map cargo test --release -- --ignored --nocapture a_real_map`
    #[test]
    #[ignore = "needs a real map"]
    fn a_real_map_has_ways() {
        let path = std::env::var_os("COMPASS_MAP").expect("COMPASS_MAP names no map");
        let world = World::new(Arc::new(vec![Region::open(path.as_ref()).unwrap()]));
        let region = &world.regions[0];
        let others = std::env::var_os("COMPASS_OTHERS").is_some();
        let route = |from, to, mode| {
            world.routes(&Wish { mode, places: vec![from, to], ..Wish::default() }, others)
        };
        let mut seed = 11u64;
        let mut some = || {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            region.node((seed >> 33) as u32 % region.nodes() as u32).spot
        };
        for mode in [Mode::Car, Mode::Bike, Mode::Foot] {
            let (mut found, mut several, mut slowest, begun) = (0, 0, 0.0f64, Instant::now());
            for _ in 0..200 {
                let now = Instant::now();
                let (from, to) = (some(), some());
                if let Ok(mut ways) = route(from, to, mode) {
                    found += 1;
                    several += ways.len() - 1;
                    let way = ways.swap_remove(0);
                    assert!(way.length() + 400.0 > from.distance(to), "{:?} {:?}", from.degrees(), to.degrees());
                    assert!(way.metres.windows(2).all(|pair| pair[0] <= pair[1]));
                    assert!(way.seconds.windows(2).all(|pair| pair[0] <= pair[1] + 1e-6));
                }
                slowest = slowest.max(now.elapsed().as_secs_f64());
            }
            println!("{mode:?}: {found} of 200 with {several} others, slowest {slowest:.3} s, all {:.1} s", begun.elapsed().as_secs_f64());
        }
        let show = |way: &Route| {
            println!("{:.0} m, {:.0} s", way.length(), way.time());
            for step in &way.steps {
                println!("  {:>6.0} {:?} {} {} {} {}", step.at, step.turn, step.name, step.number, step.toward, step.exit);
            }
        };
        if let Some(words) = std::env::var_os("COMPASS_WORDS") {
            let words = words.to_string_lossy().into_owned();
            let found: Vec<_> = words.split('|').map(|words| {
                let now = Instant::now();
                let found = crate::compass::search::search(&world.regions, words, region.bounds.middle());
                println!("{words}: {} in {:.3} s", found.len(), now.elapsed().as_secs_f64());
                found.iter().take(4).for_each(|place| println!("  {} | {} | {:?}", place.name, place.detail, place.spot.degrees()));
                found[0].spot
            }).collect();
            for mode in [Mode::Car, Mode::Bike, Mode::Foot] {
                route(found[0], found[1], mode).unwrap().iter().for_each(show);
            }
        }
    }

    #[test]
    fn a_way_goes_on_in_the_next_map() {
        // Two maps of one road with side streets. Each has the middle part, which crosses the border.
        let part = |nodes: std::ops::RangeInclusive<i64>| {
            let mut writer = Writer::default();
            for node in nodes.clone() {
                writer.node(node, at(0.0, node as f64), &[]).node(node + 100, at(1.0, node as f64), &[]);
            }
            let (from, to) = (*nodes.start(), *nodes.end());
            for node in from..to {
                writer.way(node, &[node, node + 1], &[("highway", "primary"), ("name", "Border Road")]);
                writer.way(node + 100, &[node, node + 100], &[("highway", "residential"), ("name", "Side Street")]);
            }
            writer
        };
        let (west, east) = (made("west", &mut part(1..=6)), made("east", &mut part(5..=10)));
        let both = [&west.1, &east.1].map(|path| Region::open(&path.with_extension("map")).unwrap());
        let world = World::new(Arc::new(both.into()));
        assert!(world.used.iter().all(|used| *used) && !world.shared.is_empty());
        let wish = Wish { places: vec![spot(0.0, 1.5), spot(0.0, 9.5)], ..Wish::default() };
        let way = world.routes(&wish, false).unwrap().swap_remove(0);
        assert!((way.length() - 801.0).abs() < 4.0, "{}", way.length());
        // Nobody notices the border.
        assert_eq!(turns(&way).len(), 2, "{:?}", turns(&way));
        assert!(way.roads.iter().any(|(_, road)| road.0 == 0) && way.roads.iter().any(|(_, road)| road.0 == 1));
        let wish = Wish { places: vec![spot(0.0, 1.5), spot(0.9, 9.0)], ..Wish::default() };
        let way = world.routes(&wish, false).unwrap().swap_remove(0);
        assert_eq!(turns(&way)[1], (Turn::Left, "Side Street"));
        // A map that lies within another one is left out.
        let twice = [&west.1, &west.1].map(|path| Region::open(&path.with_extension("map")).unwrap());
        assert_eq!(World::new(Arc::new(twice.into())).used, [false, true]);
    }

    #[test]
    fn there_are_other_ways_and_stops() {
        let map = made("others", &mut town());
        let world = World::new(map.0.clone());
        let mut wish = Wish { places: vec![spot(0.0, 0.5), spot(3.0, 2.5)], ..Wish::default() };
        // The town is small, so the other ways are found through what is slow there now.
        let first = world.routes(&wish, true).unwrap().swap_remove(0);
        let middle = first.roads[first.roads.len() / 2].1;
        wish.delays = Arc::new(Delays::from([(middle, 1000.0)]));
        let other = world.routes(&wish, false).unwrap().swap_remove(0);
        assert!(!other.roads.iter().any(|(_, road)| *road == middle));
        wish.places.insert(1, spot(1.5, 0.0));
        let way = world.routes(&wish, true).unwrap().swap_remove(0);
        let stop = way.steps.iter().find(|step| step.turn == Turn::Stop(0)).unwrap();
        let place = way.metres.partition_point(|at| *at < stop.at - 0.1);
        assert!(way.spots[place].distance(spot(1.5, 0.0)) < 2.0);
        assert!(way.metres.windows(2).all(|pair| pair[0] <= pair[1]));
        assert!(way.steps.last().unwrap().turn.arrives());
        // In the order that makes sense.
        let places = [spot(0.0, 0.0), spot(0.0, 3.0), spot(0.0, 1.0), spot(0.0, 2.0), spot(0.0, 4.0)];
        assert_eq!(best_order(&places), [0, 2, 3, 1, 4]);
        assert_eq!(best_order(&places[..3]), [0, 1, 2]);
    }

    #[test]
    fn a_ferry_and_a_toll_are_avoided() {
        let mut writer = Writer::default();
        writer.node(1, at(0.0, 0.0), &[]).node(2, at(0.0, 5.0), &[]).node(3, at(4.0, 2.0), &[]);
        writer.way(1, &[1, 2], &[("highway", "primary"), ("name", "Bridge"), ("toll", "yes"), ("maxspeed", "30 mph")]);
        writer.way(2, &[1, 3, 2], &[("highway", "primary"), ("name", "Around")]);
        let map = made("toll", &mut writer);
        let world = World::new(map.0.clone());
        let mut wish = Wish { places: vec![spot(0.05, 0.5), spot(0.05, 4.5)], ..Wish::default() };
        let way = world.routes(&wish, false).unwrap().swap_remove(0);
        assert!(way.tolls && way.limits.iter().any(|(_, limit)| *limit == (30, true)), "{:?}", way.limits);
        wish.no_tolls = true;
        wish.places = vec![spot(1.0, 0.4), spot(1.0, 4.4)];
        assert!(!world.routes(&wish, false).unwrap()[0].tolls);
    }

    #[test]
    fn lanes_are_shown_where_their_arrows_are_known() {
        let good = |text: &str, turn: Turn| lanes_for(text, turn).iter().map(|lane| lane.good).collect::<Vec<_>>();
        assert_eq!(good("left|through|through;right", Turn::Right), [false, false, true]);
        assert_eq!(good("left|left;through|right", Turn::Left), [true, true, false]);
        assert_eq!(good("through|through|slight_right", Turn::ExitRight), [false, false, true]);
        assert_eq!(good("|||right", Turn::KeepLeft), [true, true, true, false]);
        assert!(good("through|through", Turn::Left).is_empty() && good("left", Turn::Left).is_empty());
        let mut writer = Writer::default();
        for (id, row, column) in [(1, 0.0, 0.0), (2, 1.0, 0.0), (3, 1.0, 1.0), (4, 2.0, 0.0), (5, 1.0, -1.0)] {
            writer.node(id, at(row, column), &[]);
        }
        let arrows = [("highway", "primary"), ("name", "Main Road"), ("turn:lanes:forward", "left|through|right")];
        writer.way(1, &[1, 2], &arrows).way(2, &[2, 4], &[("highway", "primary"), ("name", "Main Road")]);
        writer.way(3, &[5, 2, 3], &[("highway", "primary"), ("name", "Cross Road")]);
        let map = made("lanes", &mut writer);
        let way = route(&map.0, spot(0.2, 0.0), spot(1.0, 0.8), Mode::Car, None).unwrap();
        assert_eq!(way.steps[1].turn, Turn::Right);
        assert_eq!(way.steps[1].lanes.iter().map(|lane| lane.good).collect::<Vec<_>>(), [false, false, true]);
        // The other way, nothing is painted.
        let way = route(&map.0, spot(1.8, 0.0), spot(1.0, 0.8), Mode::Car, None).unwrap();
        assert!(way.steps[1].lanes.is_empty());
    }

    /// `COMPASS_MAP=whole.map COMPASS_PARTS=west.map:east.map …` with two maps that make the whole one.
    #[test]
    #[ignore = "needs real maps"]
    fn a_real_map_in_two_parts_has_the_same_ways() {
        let open = |name: &str| {
            let paths = std::env::var_os(name).unwrap_or_else(|| panic!("{name} names no map"));
            let maps = std::env::split_paths(&paths).map(|path| Region::open(&path).unwrap()).collect();
            World::new(Arc::new(maps))
        };
        let (whole, parts) = (open("COMPASS_MAP"), open("COMPASS_PARTS"));
        let (mut same, mut tried, mut seed) = (0, 0, 7u64);
        let mut some = || {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            whole.regions[0].node((seed >> 33) as u32 % whole.regions[0].nodes() as u32).spot
        };
        for _ in 0..200 {
            let wish = Wish { places: vec![some(), some()], ..Wish::default() };
            let Ok(one) = whole.routes(&wish, false) else {
                continue;
            };
            tried += 1;
            match parts.routes(&wish, false) {
                Ok(two) if (one[0].length() - two[0].length()).abs() < 30.0 => same += 1,
                Ok(two) => println!("{:?}: {:.0} m and {:.0} m", wish.places[0].degrees(), one[0].length(), two[0].length()),
                Err(error) => println!("{error}"),
            }
        }
        println!("{same} of {tried} are the same");
        assert!(same * 100 >= tried * 95);
    }
}
