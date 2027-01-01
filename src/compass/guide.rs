//! Follows the user along a route and says what comes next.

use super::region::Spot;
use super::route::{Mode, Route, Step, Turn};

/// Where the satellites say the user is.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Fix {
    pub spot: Spot,
    /// How far off that can be, in metres.
    pub accuracy: f64,
    /// Metres each second.
    pub speed: f64,
    /// Where the user goes. Nobody knows that of one who stands still.
    pub heading: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum News {
    Say(String),
    /// The user has left the route.
    Lost,
    /// A stop was reached, by its number.
    Stop(u8),
    Arrived,
}

pub struct Guide {
    pub route: Route,
    /// The next thing to do.
    pub step: usize,
    /// How far along the route the user is, in metres.
    pub done: f64,
    /// Where on the route that is, and the route's direction there.
    pub spot: Spot,
    pub heading: f64,
    pub on_route: bool,
    metric: bool,
    /// How many of the announcements for `step` were made.
    said: usize,
    lost: u32,
    /// The user reached the route at all. Until then a distance to it is no mistake.
    begun: bool,
}

/// How far back a fix can jump, and how far ahead the next one can be.
const BACK: f64 = 60.0;
const AHEAD: f64 = 700.0;
const ARRIVED: f64 = 25.0;
/// Closer than this to a stop, the way behind it counts too.
const AT_STOP: f64 = 35.0;
/// So many fixes in a row, a second each, mean that the user went another way.
const LOST: u32 = 4;
/// Two turns this close are said together.
const TOGETHER: f64 = 90.0;

impl Guide {
    pub fn new(route: Route, metric: bool) -> Self {
        let spot = route.spots.first().copied().unwrap_or_default();
        let heading = route.spots.get(1).map_or(0.0, |next| spot.bearing(*next));
        Self { route, step: 1, done: 0.0, spot, heading, on_route: true, metric, said: 0, lost: 0, begun: false }
    }

    /// The first words, as the user sets out.
    pub fn greeting(&self) -> String {
        let first = &self.route.steps[0];
        match road(first) {
            road if road.is_empty() => "Follow the route.".to_string(),
            road => format!("Follow {road}."),
        }
    }

    pub fn next(&self) -> &Step {
        &self.route.steps[self.step.min(self.route.steps.len() - 1)]
    }

    pub fn to_next(&self) -> f64 {
        (self.next().at - self.done).max(0.0)
    }

    /// The speed sign that holds here: its number and whether it counts miles.
    pub fn limit(&self) -> Option<(u8, bool)> {
        let limits = &self.route.limits;
        let place = limits.partition_point(|(at, _)| *at <= self.done + 1.0).checked_sub(1)?;
        Some(limits[place].1).filter(|(number, _)| *number > 0)
    }

    /// Goes on along another route from here.
    pub fn change_to(&mut self, route: Route) {
        let metric = self.metric;
        *self = Self::new(route, metric);
        self.begun = true;
    }

    pub fn left(&self) -> f64 {
        (self.route.length() - self.done).max(0.0)
    }

    pub fn seconds_left(&self) -> f64 {
        (self.route.time() - self.route.seconds_at(self.done)).max(0.0)
    }

    /// The nearest point of the route that lies between two distances along it.
    fn nearest(&self, spot: Spot, from: f64, to: f64) -> Option<(f64, f64, Spot, f64)> {
        let (spots, metres) = (&self.route.spots, &self.route.metres);
        let first = metres.partition_point(|at| *at < from).saturating_sub(1);
        let mut best: Option<(f64, f64, Spot, f64)> = None;
        for place in first..spots.len().saturating_sub(1) {
            if metres[place] > to {
                break;
            }
            let (on, share) = spot.on_line(spots[place], spots[place + 1]);
            let distance = spot.distance(on);
            if best.is_none_or(|best| distance < best.0) {
                let at = metres[place] + (metres[place + 1] - metres[place]) * share;
                best = Some((distance, at, on, spots[place].bearing(spots[place + 1])));
            }
        }
        best
    }

    /// Takes the next fix, once a second.
    pub fn follow(&mut self, fix: &Fix) -> Vec<News> {
        let allowed = (fix.accuracy * 1.5).clamp(25.0, 60.0);
        let end = self.route.length();
        // The way back from a stop often is the way there, so what comes after it has to wait.
        let stop = self.route.steps[self.step..].iter().find(|step| matches!(step.turn, Turn::Stop(_))).map(|step| step.at);
        let ahead = match stop {
            Some(stop) if stop - self.done > AT_STOP => stop.min(self.done + AHEAD),
            _ => self.done + AHEAD,
        };
        // And once it is reached, the way there does not count any more.
        let passed = self.route.steps[..self.step].iter().rev().find(|step| matches!(step.turn, Turn::Stop(_)));
        let behind = passed.map_or(f64::MIN, |step| step.at).max(self.done - BACK);
        let near = self.nearest(fix.spot, behind, ahead).filter(|near| near.0 <= allowed);
        // A tunnel, or a start in the middle of the route.
        let near = near.or_else(|| self.nearest(fix.spot, self.done, stop.unwrap_or(end).max(ahead)).filter(|near| near.0 <= allowed));
        let Some((_, at, spot, heading)) = near else {
            self.on_route = false;
            self.lost += 1;
            let wait = if self.begun { LOST } else { LOST * 15 };
            if self.lost >= wait && fix.speed > 0.8 {
                self.lost = 0;
                return vec![News::Lost];
            }
            return Vec::new();
        };
        // Driving against the route for a while is another way too.
        let against = fix.heading.is_some_and(|going| {
            fix.speed > 3.0 && ((going - heading + 180.0).rem_euclid(360.0) - 180.0).abs() > 130.0
        });
        if against {
            self.lost += 1;
            if self.lost >= LOST * 2 {
                self.lost = 0;
                return vec![News::Lost];
            }
        } else {
            self.lost = 0;
        }
        (self.on_route, self.begun) = (true, true);
        (self.done, self.spot, self.heading) = (at, spot, heading);
        if end - at < ARRIVED {
            return vec![News::Arrived];
        }
        let mut news = Vec::new();
        while self.step + 1 < self.route.steps.len() {
            let step = &self.route.steps[self.step];
            // Nobody stops exactly at the end of the road.
            let early = if matches!(step.turn, Turn::Stop(_)) { ARRIVED } else { 1.0 };
            if step.at >= at + early {
                break;
            }
            if let Turn::Stop(number) = step.turn {
                news.push(News::Stop(number));
            }
            self.step += 1;
            self.said = 0;
        }
        news.extend(self.announcement(fix.speed).map(News::Say));
        news
    }

    fn announcement(&mut self, speed: f64) -> Option<String> {
        let speed = if speed > 1.0 { speed } else { self.route.mode.pace() };
        // How far ahead each announcement is made. The last one leaves a few seconds.
        let stages: &[f64] = match self.route.mode {
            Mode::Car if speed > 22.0 => &[2000.0, 600.0],
            Mode::Car if speed > 12.0 => &[600.0],
            Mode::Car | Mode::Bike => &[250.0],
            Mode::Foot => &[],
        };
        let last = (speed * 7.0).max(18.0);
        let (left, step) = (self.to_next(), self.next());
        let stage = if left <= last { stages.len() + 1 } else { stages.iter().filter(|stage| left <= **stage).count() };
        if stage <= self.said {
            return None;
        }
        let first = self.said == 0;
        let now = stage > stages.len();
        let words = if now {
            let after = self.route.steps.get(self.step + 1).filter(|after| after.at - step.at < TOGETHER);
            let then = after.map(|after| format!(", then {}", short(after))).unwrap_or_default();
            capital(&format!("{}{then}.", sentence(step)))
        } else {
            format!("In {}, {}.", spoken(left, self.metric), sentence(step).replace("you arrive", "you will arrive").replace("you reach", "you will reach"))
        };
        self.said = stage;
        // Too soon after the one before, or right before the last one.
        (now || first || left > last * 1.6).then_some(words)
    }
}

impl Mode {
    /// Metres each second, as long as nobody knows better.
    fn pace(self) -> f64 {
        match self {
            Mode::Car => 10.0,
            Mode::Bike => 4.5,
            Mode::Foot => 1.3,
        }
    }
}

fn capital(words: &str) -> String {
    let mut letters = words.chars();
    letters.next().map_or(String::new(), |first| first.to_uppercase().chain(letters).collect())
}

/// What the road is called on its signs.
pub fn road(step: &Step) -> String {
    match (step.name.is_empty(), step.number.is_empty()) {
        (false, _) => step.name.clone(),
        (true, _) => step.number.clone(),
    }
}

fn ordinal(number: u8) -> String {
    let end = match (number % 10, number % 100) {
        (_, 11..=13) => "th",
        (1, _) => "st",
        (2, _) => "nd",
        (3, _) => "rd",
        _ => "th",
    };
    format!("{number}{end}")
}

/// What to do, in a few words.
pub fn short(step: &Step) -> String {
    match step.turn {
        Turn::Depart => "set out".to_string(),
        Turn::SlightLeft => "bear left".to_string(),
        Turn::Left => "turn left".to_string(),
        Turn::SharpLeft => "turn sharp left".to_string(),
        Turn::SlightRight => "bear right".to_string(),
        Turn::Right => "turn right".to_string(),
        Turn::SharpRight => "turn sharp right".to_string(),
        Turn::Around => "turn around".to_string(),
        Turn::KeepLeft => "keep left".to_string(),
        Turn::KeepRight => "keep right".to_string(),
        Turn::Roundabout(0) => "enter the roundabout".to_string(),
        Turn::Roundabout(exit) => format!("at the roundabout, take the {} exit", ordinal(exit)),
        Turn::ExitLeft | Turn::ExitRight if !step.exit.is_empty() => format!("take exit {}", step.exit),
        Turn::ExitLeft => "take the exit on the left".to_string(),
        Turn::ExitRight => "take the exit".to_string(),
        Turn::Merge => "merge".to_string(),
        Turn::Ferry => "take the ferry".to_string(),
        Turn::Stop(_) => "you reach your stop".to_string(),
        Turn::Arrive => "you arrive".to_string(),
        Turn::ArriveLeft => "you arrive, on the left".to_string(),
        Turn::ArriveRight => "you arrive, on the right".to_string(),
    }
}

/// What to do, and the road that it leads to.
pub fn sentence(step: &Step) -> String {
    let (what, road) = (short(step), road(step));
    let signed = matches!(step.turn, Turn::ExitLeft | Turn::ExitRight | Turn::KeepLeft | Turn::KeepRight | Turn::Merge);
    if signed && !step.toward.is_empty() {
        return format!("{what} towards {}", step.toward);
    }
    if road.is_empty() || step.turn.arrives() || matches!(step.turn, Turn::Stop(_)) {
        return what;
    }
    match step.turn {
        Turn::Depart => format!("follow {road}"),
        Turn::Around => format!("{what} on {road}"),
        Turn::Ferry => format!("{what} {road}"),
        _ => format!("{what} onto {road}"),
    }
}

/// The same as a line of a list.
pub fn line(step: &Step) -> String {
    match step.turn {
        Turn::Arrive => "Arrive".to_string(),
        Turn::ArriveLeft => "Arrive, on the left".to_string(),
        Turn::ArriveRight => "Arrive, on the right".to_string(),
        Turn::Stop(_) => "Your stop".to_string(),
        _ => capital(&sentence(step)),
    }
}

/// How fast the user goes, as the signs count: a number and its unit.
pub fn speed(metres: f64, miles: bool) -> (u32, &'static str) {
    if miles { ((metres * 2.23694).round() as u32, "mph") } else { ((metres * 3.6).round() as u32, "km/h") }
}

const MILE: f64 = 1609.344;
const FOOT: f64 = 0.3048;

fn rounded(value: f64, to: f64) -> f64 {
    (value / to).round().max(1.0) * to
}

/// A distance as it is shown.
pub fn distance(metres: f64, metric: bool) -> String {
    if metric {
        return match metres {
            metres if metres < 95.0 => format!("{} m", rounded(metres, 5.0)),
            metres if metres < 975.0 => format!("{} m", rounded(metres, 50.0)),
            metres if metres < 9950.0 => format!("{:.1} km", metres / 1000.0),
            metres => format!("{:.0} km", metres / 1000.0),
        };
    }
    match (metres / FOOT, metres / MILE) {
        (feet, _) if feet < 95.0 => format!("{} ft", rounded(feet, 10.0)),
        (feet, miles) if miles < 0.19 => format!("{} ft", rounded(feet, 50.0)),
        (_, miles) if miles < 9.95 => format!("{miles:.1} mi"),
        (_, miles) => format!("{miles:.0} mi"),
    }
}

fn spoken(metres: f64, metric: bool) -> String {
    if metric {
        return match metres {
            metres if metres < 950.0 => format!("{} metres", rounded(metres, if metres < 100.0 { 10.0 } else { 50.0 })),
            metres => match rounded(metres / 1000.0, 0.5) {
                1.0 => "1 kilometre".to_string(),
                kilometres => format!("{kilometres} kilometres"),
            },
        };
    }
    match metres / MILE {
        miles if miles < 0.19 => format!("{} feet", rounded(metres / FOOT, 50.0)),
        miles if miles < 0.38 => "a quarter of a mile".to_string(),
        miles if miles < 0.75 => "half a mile".to_string(),
        miles => match rounded(miles, 0.5) {
            1.0 => "1 mile".to_string(),
            miles => format!("{miles} miles"),
        },
    }
}

pub fn duration(seconds: f64) -> String {
    let minutes = (seconds / 60.0).round().max(1.0) as u64;
    match (minutes / 60, minutes % 60) {
        (0, minutes) => format!("{minutes} min"),
        (hours, 0) => format!("{hours} h"),
        (hours, minutes) => format!("{hours} h {minutes} min"),
    }
}

#[cfg(test)]
mod tests {
    use super::super::route::tests::{made, route, spot, town};
    use super::super::route::{Wish, World};
    use super::*;

    fn fix(row: f64, column: f64, speed: f64) -> Fix {
        Fix { spot: spot(row, column), accuracy: 5.0, speed, heading: None }
    }

    #[test]
    fn a_drive_is_guided_to_its_end() {
        let map = made("guide", &mut town());
        // North on Second Avenue needs a right turn into Third Street.
        let way = route(&map.0, spot(0.2, 1.0), spot(2.0, 2.7), Mode::Car, None).unwrap();
        let turn = way.steps.iter().position(|step| step.turn == Turn::Right).unwrap();
        assert_eq!((turn, way.steps.len()), (1, 3));
        let corner = way.steps[1].at;
        let street = way.steps[1].name.clone();
        let mut guide = Guide::new(way, true);
        assert_eq!(guide.greeting(), "Follow Second Avenue.");
        let mut said = Vec::new();
        let mut arrived = 0;
        for tick in 0..200 {
            let at = f64::from(tick) * 5.0;
            // Three metres beside the road.
            let place = guide.route.metres.partition_point(|metres| *metres < at);
            let Some(pair) = place.checked_sub(1).and_then(|from| guide.route.spots.get(from..from + 2)) else {
                continue;
            };
            let share = (at - guide.route.metres[place - 1]) / (guide.route.metres[place] - guide.route.metres[place - 1]);
            let on = pair[0].between(pair[1], share);
            let now = Fix { spot: Spot { x: on.x + 3 * 107, y: on.y }, accuracy: 8.0, speed: 5.0, heading: None };
            for news in guide.follow(&now) {
                match news {
                    News::Say(words) => said.push((corner - at, words)),
                    News::Arrived => arrived += 1,
                    News::Lost | News::Stop(_) => panic!("lost at {at}"),
                }
            }
            assert!(at < 6.0 || (guide.done - at).abs() < 8.0, "{} {at}", guide.done);
            if arrived > 0 {
                break;
            }
        }
        assert_eq!(arrived, 1);
        let words: Vec<_> = said.iter().map(|(_, words)| words.as_str()).collect();
        assert_eq!(words[1], format!("Turn right onto {street}."));
        assert!(words[0].starts_with("In ") && words[0].ends_with(&format!("metres, turn right onto {street}.")), "{words:?}");
        assert!((15.0..40.0).contains(&said[1].0));
        assert!(words.last().unwrap().starts_with("You arrive"));
    }

    #[test]
    fn leaving_the_route_is_noticed_but_one_bad_fix_is_not() {
        let map = made("lost", &mut town());
        let way = route(&map.0, spot(0.0, 0.1), spot(0.0, 2.9), Mode::Car, None).unwrap();
        let mut guide = Guide::new(way, false);
        guide.follow(&fix(0.0, 0.3, 8.0));
        assert!(guide.follow(&fix(0.9, 0.4, 8.0)).is_empty() && !guide.on_route);
        guide.follow(&fix(0.0, 0.5, 8.0));
        assert!(guide.on_route);
        let lost: Vec<_> = (0..5).flat_map(|_| guide.follow(&fix(1.0, 1.0, 8.0))).collect();
        assert_eq!(lost, [News::Lost]);
        // Back where it came from.
        let back = Fix { heading: Some(270.0), ..fix(0.0, 0.5, 8.0) };
        assert!((0..9).any(|_| guide.follow(&back).contains(&News::Lost)));
    }

    #[test]
    fn a_stop_is_reached_before_the_way_back() {
        let map = made("stops", &mut town());
        // Along First Street to its third block, and back to the first.
        let places = vec![spot(0.0, 0.1), spot(0.0, 2.5), spot(0.0, 0.3)];
        let wish = Wish { places, mode: Mode::Foot, ..Wish::default() };
        let way = World::new(map.0.clone()).routes(&wish, false).unwrap().swap_remove(0);
        let mut guide = Guide::new(way, true);
        let mut told = Vec::new();
        for tick in 1..=24 {
            told.extend(guide.follow(&fix(0.0, f64::from(tick) / 10.0, 5.0)));
            assert!((guide.done - f64::from(tick - 1) * 10.0).abs() < 3.0, "{} {tick}", guide.done);
        }
        assert_eq!(told.iter().filter(|news| matches!(news, News::Stop(0))).count(), 1);
        told.clear();
        for tick in (4..=24).rev() {
            told.extend(guide.follow(&fix(0.0, f64::from(tick) / 10.0, 5.0)));
        }
        assert!(told.contains(&News::Arrived) && !told.contains(&News::Lost));
    }

    #[test]
    fn distances_and_times_are_easy_to_read() {
        assert_eq!([4.0, 62.0, 340.0, 980.0, 12_400.0].map(|metres| distance(metres, true)), ["5 m", "60 m", "350 m", "1.0 km", "12 km"]);
        assert_eq!([20.0, 200.0, 800.0, 30_000.0].map(|metres| distance(metres, false)), ["70 ft", "650 ft", "0.5 mi", "19 mi"]);
        assert_eq!([240.0, 1_020.0, 2_000.0].map(|metres| spoken(metres, true)), ["250 metres", "1 kilometre", "2 kilometres"]);
        assert_eq!([400.0, 800.0, 1_600.0].map(|metres| spoken(metres, false)), ["a quarter of a mile", "half a mile", "1 mile"]);
        assert_eq!([20.0, 3_600.0, 5_400.0].map(duration), ["1 min", "1 h", "1 h 30 min"]);
        assert_eq!([1, 2, 3, 4, 11, 12, 21].map(ordinal), ["1st", "2nd", "3rd", "4th", "11th", "12th", "21st"]);
    }
}
