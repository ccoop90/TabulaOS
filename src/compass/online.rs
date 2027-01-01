//! Reads what servers know: ways from Valhalla, places from Photon, and facts from OpenStreetMap's
//! own tags. `scripts/compass-service.py` asks them.

use super::facts::Facts;
use super::kinds;
use super::pbf::Tags;
use super::region::{Bounds, Spot};
use super::route::{self, Lane, Mode, Route, RoadId, Step, Turn, Wish};
use super::search::{Beside, Place};
use serde_json::{json, Value};

/// So much of a way is asked for its speed signs at once, in metres and in points.
const LIMITS_METRES: f64 = 150_000.0;
const LIMITS_POINTS: usize = 12_000;
/// Places are looked for beside this much of a way.
const AHEAD: f64 = 120_000.0;
/// Farther from the way than this, a place is not beside it.
const BESIDE: f64 = 600.0;

fn costing(mode: Mode) -> &'static str {
    match mode {
        Mode::Car => "auto",
        Mode::Bike => "bicycle",
        Mode::Foot => "pedestrian",
    }
}

fn degrees(spot: Spot) -> (f64, f64) {
    let (lat, lon) = spot.degrees();
    ((lat * 1e6).round() / 1e6, (lon * 1e6).round() / 1e6)
}

/// A question for the ways that fit a wish.
pub fn question(wish: &Wish, others: bool) -> Value {
    let mut places: Vec<Value> = wish
        .places
        .iter()
        .map(|spot| {
            let (lat, lon) = degrees(*spot);
            json!({"lat": lat, "lon": lon})
        })
        .collect();
    if let (Some(heading), Some(first)) = (wish.heading, places.first_mut()) {
        first["heading"] = json!(heading.round() as i64 % 360);
        first["heading_tolerance"] = json!(60);
    }
    let costing = costing(wish.mode);
    let mut options = json!({});
    for (avoid, name) in [(wish.no_tolls, "use_tolls"), (wish.no_motorways, "use_highways"), (wish.no_ferries, "use_ferry")] {
        if avoid {
            options[name] = json!(0.0);
        }
    }
    json!({
        "locations": places, "costing": costing, "costing_options": {costing: options}, "turn_lanes": true,
        "alternates": if others && wish.places.len() == 2 { 2 } else { 0 }, "directions_type": "maneuvers",
    })
}

/// Google's way to write a line in letters, with six digits.
fn spots_of(text: &str) -> Vec<Spot> {
    let mut bytes = text.bytes();
    let mut next = || {
        let mut number = 0i64;
        for shift in (0..60).step_by(5) {
            let part = i64::from(bytes.next()?.checked_sub(63)?);
            number |= (part & 0x1f) << shift;
            if part < 0x20 {
                return Some(if number & 1 == 1 { !(number >> 1) } else { number >> 1 });
            }
        }
        None
    };
    let (mut lat, mut lon) = (0i64, 0i64);
    let mut spots = Vec::new();
    while let (Some(north), Some(east)) = (next(), next()) {
        (lat, lon) = (lat + north, lon + east);
        spots.push(Spot::from_degrees(lat as f64 / 1e6, lon as f64 / 1e6));
    }
    spots
}

fn letters_of(spots: &[Spot]) -> String {
    let mut text = String::new();
    let mut last = (0i64, 0i64);
    for spot in spots {
        let (lat, lon) = spot.degrees();
        let now = ((lat * 1e6).round() as i64, (lon * 1e6).round() as i64);
        for step in [now.0 - last.0, now.1 - last.1] {
            let mut number = if step < 0 { !(step << 1) } else { step << 1 } as u64;
            while number >= 0x20 {
                text.push(char::from((number as u8 & 0x1f | 0x20) + 63));
                number >>= 5;
            }
            text.push(char::from(number as u8 + 63));
        }
        last = now;
    }
    text
}

/// Whether this is what signs call a road: "A 4", "I 95 North".
fn is_number(name: &str) -> bool {
    let digits = name.chars().any(|letter| letter.is_ascii_digit());
    let first = name.split(' ').next().unwrap_or("");
    // "B19a"
    let short = first.strip_suffix(char::is_lowercase).filter(|rest| rest.ends_with(|last: char| last.is_ascii_digit())).unwrap_or(first);
    digits && name.len() <= 14 && first.len() <= 6 && short.chars().all(|letter| !letter.is_lowercase()) && !first.ends_with('.')
        // "5th Avenue", "42 Street"
        && !name.split(' ').skip(1).any(|word| word.len() > 5 || word.chars().next().is_some_and(char::is_lowercase))
}

/// The arrows of a lane, by their bits at Valhalla and here.
const ARROWS: [(u64, u8); 9] = [
    (2, route::THROUGH),
    (4, route::SHARP_LEFT),
    (8, route::LEFT),
    (16, route::SLIGHT_LEFT),
    (32, route::SLIGHT_RIGHT),
    (64, route::RIGHT),
    (128, route::SHARP_RIGHT),
    (256, route::AROUND),
    (1, route::THROUGH),
];

fn lanes(value: &Value) -> Vec<Lane> {
    let lane = |lane: &Value| {
        let directions = lane["directions"].as_u64().unwrap_or(0);
        let arrows = ARROWS.iter().filter(|(bit, _)| directions & bit != 0).fold(0, |arrows, (_, arrow)| arrows | arrow);
        let good = ["active", "valid"].iter().any(|name| lane[*name].as_u64().unwrap_or(0) != 0);
        Lane { arrows: if arrows == 0 { route::THROUGH } else { arrows }, good }
    };
    let lanes: Vec<Lane> = value.as_array().into_iter().flatten().map(lane).collect();
    // Without a good one, or with nothing but good ones, they say nothing.
    let good = lanes.iter().filter(|lane| lane.good).count();
    if good == 0 || good == lanes.len() || lanes.len() > 8 { Vec::new() } else { lanes }
}

fn turn(kind: u64, exits: u8) -> Option<Turn> {
    Some(match kind {
        1..=3 => Turn::Depart,
        4 => Turn::Arrive,
        5 => Turn::ArriveRight,
        6 => Turn::ArriveLeft,
        9 => Turn::SlightRight,
        10 => Turn::Right,
        11 => Turn::SharpRight,
        12 | 13 => Turn::Around,
        14 => Turn::SharpLeft,
        15 => Turn::Left,
        16 => Turn::SlightLeft,
        18 | 20 => Turn::ExitRight,
        19 | 21 => Turn::ExitLeft,
        23 => Turn::KeepRight,
        24 => Turn::KeepLeft,
        25 | 37 | 38 => Turn::Merge,
        26 => Turn::Roundabout(exits),
        28 => Turn::Ferry,
        // To go straight on is nothing to do.
        _ => return None,
    })
}

fn texts(value: &Value) -> Vec<&str> {
    value.as_array().into_iter().flatten().filter_map(|one| one.as_str().or(one["text"].as_str())).collect()
}

fn step(maneuver: &Value, next: Option<&Value>, at: f64) -> Option<Step> {
    let kind = maneuver["type"].as_u64()?;
    let turn = turn(kind, maneuver["roundabout_exit_count"].as_u64().unwrap_or(0).min(20) as u8)?;
    // What matters at a roundabout is the road that leaves it.
    let leads = next.filter(|next| kind == 26 && next["type"] == 27).unwrap_or(maneuver);
    let mut names = texts(&leads["begin_street_names"]);
    if names.is_empty() {
        names = texts(&leads["street_names"]);
    }
    let sign = &maneuver["sign"];
    let mut towards = texts(&sign["exit_toward_elements"]);
    if towards.is_empty() {
        towards = texts(&sign["exit_name_elements"]);
    }
    let find = |number: bool| names.iter().find(|name| is_number(name) == number).map_or(String::new(), |name| name.to_string());
    let branch = texts(&sign["exit_branch_elements"]).first().map(|name| name.to_string());
    Some(Step {
        turn,
        at,
        name: find(false),
        number: branch.unwrap_or_else(|| find(true)),
        toward: towards.into_iter().take(2).collect::<Vec<_>>().join(", "),
        exit: texts(&sign["exit_number_elements"]).first().map_or(String::new(), |exit| exit.to_string()),
        lanes: lanes(&maneuver["lanes"]),
    })
}

/// A road that has no number here gets one from where it is. The same road always gets the same.
fn road_at(spot: Spot) -> RoadId {
    (u16::MAX, (spot.x >> 6).wrapping_mul(0x9e37_79b1) ^ (spot.y >> 6).wrapping_mul(0x85eb_ca77))
}

fn leg(value: &Value, mode: Mode, summary: &Value) -> Option<Route> {
    let spots = spots_of(value["shape"].as_str()?);
    if spots.len() < 2 {
        return None;
    }
    let mut metres = vec![0.0];
    for pair in spots.windows(2) {
        metres.push(metres[metres.len() - 1] + pair[0].distance(pair[1]));
    }
    let maneuvers = value["maneuvers"].as_array()?;
    let last = spots.len() - 1;
    let place = |maneuver: &Value, name: &str| (maneuver[name].as_u64().unwrap_or(0) as usize).min(last);
    let (mut seconds, mut steps) = (vec![0.0; spots.len()], Vec::new());
    let mut passed = 0.0;
    for (number, maneuver) in maneuvers.iter().enumerate() {
        let (from, to) = (place(maneuver, "begin_shape_index"), place(maneuver, "end_shape_index"));
        let time = maneuver["time"].as_f64().unwrap_or(0.0).max(0.0);
        let length = metres[to] - metres[from.min(to)];
        for at in from + 1..=to {
            seconds[at] = passed + if length > 0.0 { time * (metres[at] - metres[from]) / length } else { time };
        }
        passed += time;
        steps.extend(step(maneuver, maneuvers.get(number + 1), metres[from]));
    }
    // Time never runs backwards, whatever the server says.
    for at in 1..seconds.len() {
        seconds[at] = f64::max(seconds[at], seconds[at - 1]);
    }
    let end = metres[last];
    let plain = |turn: Turn, at: f64| Step {
        turn, at, name: String::new(), number: String::new(), toward: String::new(), exit: String::new(), lanes: Vec::new(),
    };
    if steps.first().is_none_or(|step| step.turn != Turn::Depart) {
        steps.insert(0, plain(Turn::Depart, 0.0));
    }
    if steps.last().is_none_or(|step| !step.turn.arrives()) {
        steps.push(plain(Turn::Arrive, end));
    }
    if let Some(arrival) = steps.last_mut() {
        arrival.at = end;
    }
    let mut bounds = Bounds::NOTHING;
    spots.iter().for_each(|spot| bounds.add(*spot));
    Some(Route {
        mode,
        bounds,
        steps,
        roads: spots.iter().zip(&metres).take(last).map(|(spot, at)| (*at, road_at(*spot))).collect(),
        limits: Vec::new(),
        tolls: summary["has_toll"] == true,
        ferries: summary["has_ferry"] == true,
        spots,
        metres,
        seconds,
    })
}

fn trip(value: &Value, mode: Mode) -> Option<Route> {
    let mut whole: Option<Route> = None;
    for (number, one) in value["legs"].as_array()?.iter().enumerate() {
        let leg = leg(one, mode, &one["summary"])?;
        whole = Some(match whole {
            None => leg,
            Some(before) => route::joined(before, leg, number as u8 - 1),
        });
    }
    whole
}

/// The ways in an answer, the best first.
pub fn ways(answer: &Value, mode: Mode) -> Result<Vec<Route>, String> {
    let others = answer["alternates"].as_array().into_iter().flatten().map(|other| &other["trip"]);
    let mut ways: Vec<Route> = Vec::new();
    for way in [&answer["trip"]].into_iter().chain(others).filter_map(|value| trip(value, mode)) {
        if ways.iter().all(|known| route::shared_part(known, &way) < 0.9) {
            ways.push(way);
        }
    }
    if ways.is_empty() { Err("The answer to the question for the way cannot be read.".to_string()) } else { Ok(ways) }
}

/// Why there is no way, by Valhalla's number for it.
pub fn refusal(code: u64, mode: Mode) -> String {
    match (code, mode) {
        (154, Mode::Car) => "This is too far for one way. Plan it in parts.",
        (154, Mode::Bike) => "This is too far by bicycle.",
        (154, Mode::Foot) => "This is too far on foot.",
        (170 | 171 | 442, Mode::Car) => "No road leads there by car.",
        (170 | 171 | 442, Mode::Bike) => "No way leads there by bicycle.",
        (170 | 171 | 442, Mode::Foot) => "No way leads there on foot.",
        _ => "The server for ways has no answer at the moment. Try again in a minute.",
    }
    .to_string()
}

/// Parts of a way to ask for speed signs: where each begins, and its line in letters.
pub fn parts_for_limits(route: &Route) -> Vec<(usize, String)> {
    let mut parts = Vec::new();
    let mut from = 0;
    while from + 1 < route.spots.len() && parts.len() < 6 {
        let far = route.metres.partition_point(|at| *at <= route.metres[from] + LIMITS_METRES);
        let to = far.min(from + LIMITS_POINTS).max(from + 2).min(route.spots.len());
        parts.push((from, letters_of(&route.spots[from..to])));
        from = to - 1;
    }
    parts
}

/// The speed signs in an answer: points of the way and kilometres per hour.
pub fn add_limits(route: &mut Route, first: usize, answer: &Value, metric: bool) {
    for pair in answer.as_array().into_iter().flatten() {
        let (Some(place), Some(speed)) = (pair[0].as_u64(), pair[1].as_f64()) else {
            continue;
        };
        let Some(at) = route.metres.get(first + place as usize) else {
            continue;
        };
        // Signs are in steps of five, in kilometres as well as in miles.
        let sign = if metric { speed } else { speed / 1.609 };
        let sign = if (1.0..=200.0).contains(&speed) { ((sign / 5.0).round() * 5.0) as u8 } else { 0 };
        route.limits.push((*at, (sign, !metric)));
    }
    route.limits.sort_by(|a, b| a.0.total_cmp(&b.0));
    route.limits.dedup_by(|next, before| next.1 == before.1);
}

/// Countries where the number comes before the street.
const NUMBER_FIRST: [&str; 12] = ["US", "CA", "GB", "IE", "AU", "NZ", "FR", "LU", "ZA", "IN", "SG", "PH"];

/// A place as Photon describes it.
pub fn place(value: &Value) -> Option<Place> {
    let said = &value["properties"];
    let text = |name: &str| said[name].as_str().unwrap_or_default().trim();
    let at = &value["geometry"]["coordinates"];
    let spot = Spot::from_degrees(at[1].as_f64()?, at[0].as_f64()?);
    let (key, kind_of) = (text("osm_key"), text("osm_value"));
    let strings = [key.as_bytes(), kind_of.as_bytes()];
    let kind = match (key, text("type")) {
        ("place", "country") | (_, "country") => kinds::COUNTRY,
        (_, "state" | "county") => kinds::STATE,
        ("highway", _) => kinds::STREET_NAME,
        ("building" | "office", _) => kinds::OTHER,
        (_, kind) => kinds::point(&Tags::of(&strings)).unwrap_or(match kind {
            "city" => kinds::SMALL_CITY,
            "district" | "locality" => kinds::SUBURB,
            _ => kinds::OTHER,
        }),
    };
    let (street, house) = (text("street"), text("housenumber"));
    let address = match (street.is_empty(), house.is_empty()) {
        (true, _) => house.to_string(),
        (_, true) => street.to_string(),
        _ if NUMBER_FIRST.contains(&text("countrycode")) => format!("{house} {street}"),
        _ => format!("{street} {house}"),
    };
    let name = if text("name").is_empty() { address.clone() } else { text("name").to_string() };
    if name.is_empty() {
        return None;
    }
    let known = kind < kinds::STREET_NAME && kind != kinds::OTHER;
    let town = [text("city"), text("town"), text("village"), text("county")].into_iter().find(|town| !town.is_empty()).unwrap_or("");
    let mut detail: Vec<&str> = Vec::new();
    for part in [if known { kinds::name_of(kind) } else { "" }, address.as_str(), town, text("state"), text("country")] {
        if !part.is_empty() && part != name && !detail.contains(&part) {
            detail.push(part);
        }
    }
    // The state says more than the country to one who lives there.
    if detail.len() > 4 {
        detail.truncate(4);
    }
    Some(Place { name, detail: detail.join(", "), kind, spot, facts: Facts::default() })
}

/// The address of a spot, from what Photon has beside it.
pub fn address(value: &Value) -> Option<Place> {
    let mut value = value.clone();
    let said = value["properties"].as_object_mut()?;
    // The shop in the house is not what was asked for.
    if said.get("type").is_some_and(|kind| kind == "house") && said.contains_key("street") {
        said.remove("name");
        said.insert("osm_key".to_string(), json!("place"));
    }
    place(&value)
}

/// The places in Photon's answer, each one once.
pub fn places(answer: &Value) -> Vec<Place> {
    let mut found: Vec<Place> = Vec::new();
    for place in answer.as_array().into_iter().flatten().filter_map(place) {
        // Streets come in many pieces.
        let same = |known: &Place| known.name == place.name && (known.detail == place.detail || known.spot.distance(place.spot) < 60.0);
        if !found.iter().any(same) {
            found.push(place);
        }
    }
    found
}

/// Facts in OpenStreetMap's tags.
pub fn facts(tags: &Value) -> Facts {
    let pairs: Vec<(&str, &str)> =
        tags.as_object().into_iter().flatten().filter_map(|(key, value)| Some((key.as_str(), value.as_str()?))).collect();
    let strings: Vec<&[u8]> = pairs.iter().flat_map(|(key, value)| [key.as_bytes(), value.as_bytes()]).collect();
    Facts::from(&Tags::of(&strings))
}

/// A place as Overpass describes it: what OpenStreetMap has, as it is.
pub fn tagged_place(value: &Value, kind: u8) -> Option<Place> {
    let at = if value["center"].is_object() { &value["center"] } else { value };
    let spot = Spot::from_degrees(at["lat"].as_f64()?, at["lon"].as_f64()?);
    let text = |name: &str| value["tags"][name].as_str().unwrap_or_default();
    if matches!(text("access"), "private" | "no") {
        return None;
    }
    let what = kinds::name_of(kind);
    let name = ["name", "brand", "operator"].into_iter().map(text).find(|name| !name.is_empty());
    let facts = facts(&value["tags"]);
    let detail = if name.is_some() { what } else { "" };
    let detail = [detail, facts.address.as_str()].into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join("  ·  ");
    Some(Place { name: name.unwrap_or(what).to_string(), detail, kind, spot, facts })
}

/// The rest of a way in few points, to look for places beside it.
pub fn rest_of(spots: &[Spot], metres: &[f64], from: f64) -> Vec<(f64, f64)> {
    let first = metres.partition_point(|at| *at < from).saturating_sub(1);
    let end = metres.partition_point(|at| *at <= from + AHEAD);
    let part = &spots[first.min(spots.len())..end.max(first).min(spots.len())];
    let Some(begin) = part.first() else {
        return Vec::new();
    };
    let line: Vec<_> = part.iter().map(|spot| (f64::from(spot.x), f64::from(spot.y))).collect();
    let mut least = 60.0 / begin.metres();
    let mut simple = super::shape::simpler(&line, least);
    while simple.len() > 90 {
        least *= 1.6;
        simple = super::shape::simpler(&line, least);
    }
    simple.into_iter().map(|(x, y)| degrees(Spot { x: x as u32, y: y as u32 })).collect()
}

/// Which places lie beside the rest of a way, in the order in which they come.
pub fn beside(places: Vec<Place>, spots: &[Spot], metres: &[f64], from: f64) -> Vec<Beside> {
    let first = metres.partition_point(|at| *at < from).saturating_sub(1);
    let mut found: Vec<Beside> = Vec::new();
    for place in places {
        let mut best = (f64::MAX, 0.0);
        for (at, pair) in spots.windows(2).enumerate().skip(first) {
            // Most of the way is far away, which is quickly seen.
            let near = pair[0].x.abs_diff(place.spot.x).max(pair[0].y.abs_diff(place.spot.y));
            if f64::from(near) * place.spot.metres() > BESIDE * 2.0 + metres[at + 1] - metres[at] {
                continue;
            }
            let (on, share) = place.spot.on_line(pair[0], pair[1]);
            let off = place.spot.distance(on);
            if off < best.0 {
                best = (off, metres[at] + (metres[at + 1] - metres[at]) * share);
            }
        }
        if best.0 <= BESIDE && best.1 >= from {
            found.push(Beside { place, at: best.1, off: best.0 });
        }
    }
    found.sort_by(|a, b| a.at.total_cmp(&b.at));
    found.truncate(60);
    found
}

#[cfg(test)]
mod tests {
    use super::super::guide;
    use super::*;

    fn line() -> Vec<Spot> {
        (0..=100).map(|step| Spot::from_degrees(47.0 + f64::from(step) * 0.0001, 9.5)).collect()
    }

    fn answer() -> Value {
        let maneuver = |kind: u64, from: u64, to: u64, more: Value| {
            let mut value = json!({"type": kind, "begin_shape_index": from, "end_shape_index": to, "time": (to - from) as f64});
            value.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            value
        };
        let shape = letters_of(&line());
        json!({"trip": {"legs": [{"shape": shape, "summary": {"has_toll": true}, "maneuvers": [
            maneuver(2, 0, 20, json!({"street_names": ["Main Street"]})),
            maneuver(8, 20, 30, json!({"street_names": ["Long Road"]})),
            maneuver(26, 30, 40, json!({"roundabout_exit_count": 2, "street_names": ["Circle"]})),
            maneuver(27, 40, 60, json!({"street_names": ["A 4", "Herrengasse"]})),
            maneuver(20, 60, 100, json!({"street_names": ["Ramp"],
                "sign": {"exit_number_elements": [{"text": "26"}], "exit_toward_elements": [{"text": "Luzern"}, {"text": "Gotthard"}, {"text": "x"}]},
                "lanes": [{"directions": 2}, {"directions": 66, "active": 64}]})),
            maneuver(5, 100, 100, json!({})),
        ]}]}})
    }

    #[test]
    fn a_way_is_read_with_its_turns() {
        let ways = ways(&answer(), Mode::Car).unwrap();
        let way = &ways[0];
        assert_eq!((ways.len(), way.spots.len(), way.tolls), (1, 101, true));
        assert!((way.length() - 1_112.0).abs() < 12.0 && (way.time() - 100.0).abs() < 1e-6, "{}", way.length());
        let lines: Vec<String> = way.steps.iter().map(guide::line).collect();
        assert_eq!(lines, [
            "Follow Main Street", "At the roundabout, take the 2nd exit onto Herrengasse", "Take exit 26 towards Luzern, Gotthard",
            "Arrive, on the right",
        ]);
        assert!((way.steps[1].at - way.metres[30]).abs() < 1e-6 && way.steps[3].at == way.length());
        assert_eq!(way.steps[1].number, "A 4");
        assert_eq!(way.steps[2].lanes, [
            Lane { arrows: route::THROUGH, good: false }, Lane { arrows: route::THROUGH | route::RIGHT, good: true },
        ]);
        let spot = way.spots[50];
        assert!(spot.distance(line()[50]) < 0.2);
    }

    #[test]
    fn legs_become_one_way_and_the_same_way_is_offered_once() {
        let mut two = answer();
        let leg = two["trip"]["legs"][0].clone();
        two["alternates"] = json!([{"trip": two["trip"].clone()}]);
        assert_eq!(ways(&two, Mode::Car).unwrap().len(), 1);
        two["trip"]["legs"] = json!([leg, leg]);
        two["alternates"] = json!([]);
        let way = ways(&two, Mode::Car).unwrap().remove(0);
        assert!(way.steps.iter().any(|step| step.turn == Turn::Stop(0)) && way.steps.last().unwrap().turn == Turn::ArriveRight);
        for broken in [json!({}), json!({"trip": {"legs": [{"shape": "??", "maneuvers": []}]}}), json!({"trip": {"legs": []}})] {
            assert!(ways(&broken, Mode::Car).is_err());
        }
    }

    #[test]
    fn speed_signs_are_put_on_the_way() {
        let mut way = ways(&answer(), Mode::Car).unwrap().remove(0);
        let parts = parts_for_limits(&way);
        assert_eq!((parts.len(), parts[0].0), (1, 0));
        assert_eq!(spots_of(&parts[0].1).len(), 101);
        let signs = json!([[0, 50], [10, 50], [20, 81], [30, 0], [999, 30]]);
        add_limits(&mut way, 0, &signs, true);
        let limits: Vec<_> = way.limits.iter().map(|(_, limit)| *limit).collect();
        assert_eq!(limits, [(50, false), (80, false), (0, false)]);
        way.limits.clear();
        add_limits(&mut way, 0, &json!([[0, 40], [20, 89]]), false);
        assert_eq!(way.limits.iter().map(|(_, limit)| *limit).collect::<Vec<_>>(), [(25, true), (55, true)]);
    }

    #[test]
    fn a_question_says_what_was_wished() {
        let wish = Wish {
            places: vec![Spot::from_degrees(47.0, 9.5), Spot::from_degrees(47.1, 9.6)], heading: Some(359.9), no_tolls: true, ..Wish::default()
        };
        let asked = question(&wish, true);
        assert_eq!((asked["costing"].as_str(), asked["alternates"].as_u64()), (Some("auto"), Some(2)));
        assert_eq!(asked["costing_options"]["auto"], json!({"use_tolls": 0.0}));
        assert_eq!((asked["locations"][0]["heading"].as_i64(), asked["locations"][0]["lat"].as_f64()), (Some(0), Some(47.0)));
        assert_eq!(question(&wish, false)["alternates"], 0);
    }

    #[test]
    fn numbers_of_roads_are_told_from_names() {
        for number in ["A 4", "I 95", "US 1 North", "3", "B19a", "M25"] {
            assert!(is_number(number), "{number}");
        }
        for name in ["5th Avenue", "Main Street", "Route de 1848", "42 Street", "Straße des 17. Juni"] {
            assert!(!is_number(name), "{name}");
        }
    }

    #[test]
    fn places_and_their_facts_are_read() {
        let feature = |said: Value| json!({"properties": said, "geometry": {"coordinates": [9.5, 47.0]}});
        let castle = json!({"osm_key": "historic", "osm_value": "castle", "type": "house", "name": "Vaduz Castle", "street": "Schlossweg",
            "housenumber": "150", "city": "Vaduz", "country": "Liechtenstein", "countrycode": "LI"});
        let house = json!({"osm_key": "place", "osm_value": "house", "type": "house", "housenumber": "10", "street": "Main Street",
            "city": "York", "state": "Pennsylvania", "country": "United States", "countrycode": "US"});
        let found = places(&json!([feature(castle.clone()), feature(castle), feature(house), feature(json!({"type": "house"})), {}]));
        assert_eq!(found.len(), 2);
        assert_eq!((found[0].detail.as_str(), found[0].kind), ("Sight, Schlossweg 150, Vaduz, Liechtenstein", kinds::SIGHT));
        assert_eq!((found[1].name.as_str(), found[1].detail.as_str()), ("10 Main Street", "York, Pennsylvania, United States"));
        let fuel = json!({"lat": 47.0, "lon": 9.5, "tags": {"amenity": "fuel", "brand": "Avia", "opening_hours": "24/7", "phone": "+1; +2"}});
        let place = tagged_place(&fuel, kinds::FUEL).unwrap();
        assert_eq!((place.name.as_str(), place.facts.hours.as_str(), place.facts.phone.as_str()), ("Avia", "24/7", "+1"));
        assert!(tagged_place(&json!({"lat": 1.0, "lon": 1.0, "tags": {"access": "private"}}), kinds::FUEL).is_none());
    }

    #[test]
    fn places_beside_the_rest_of_a_way_come_in_order() {
        let way = ways(&answer(), Mode::Car).unwrap().remove(0);
        let at = |lat: f64, lon: f64| Place { name: format!("{lat}"), detail: String::new(), kind: kinds::FUEL, spot: Spot::from_degrees(lat, lon), facts: Facts::default() };
        let places = vec![at(47.009, 9.5005), at(47.001, 9.5), at(47.005, 9.501), at(47.006, 9.6)];
        let found = beside(places, &way.spots, &way.metres, 200.0);
        assert_eq!(found.iter().map(|one| one.place.name.as_str()).collect::<Vec<_>>(), ["47.005", "47.009"]);
        assert!((found[0].off - 76.0).abs() < 2.0);
        let rest = rest_of(&way.spots, &way.metres, 200.0);
        assert_eq!(rest.len(), 2);
        assert!((rest[1].0 - 47.01).abs() < 1e-5);
    }
}
