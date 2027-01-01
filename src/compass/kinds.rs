//! What things on the map are, and how OpenStreetMap's tags say it.

use super::pbf::Tags;
use super::region::{BIKE, CAR, FOOT, LINK, PRIVATE, ROUGH, ROUNDABOUT, STEPS_UP, TOLL};

macro_rules! kinds {
    ($($name:ident = $number:expr;)*) => { $(pub const $name: u8 = $number;)* };
}

// Areas, in the order in which they are drawn.
kinds! {
    TOWN = 1; WORKS = 2; FARM = 3; CAMPUS = 4; GRASS = 5; WOOD = 6; SAND = 7; ICE = 8; PARK = 9;
    PITCH = 10; AIRFIELD = 11; SEA = 12; WATER = 13; SQUARE = 14; RUNWAY_AREA = 15; BUILDING = 16;
}
pub const LAST_AREA: u8 = 31;

// Lines, in the order in which they are drawn.
kinds! {
    STREAM = 32; RIVER = 33; BORDER = 34; STATE_BORDER = 35; PIER = 36; FERRY = 37; TAXIWAY = 38; RUNWAY = 39;
    PATH = 40; CYCLEWAY = 41; TRACK = 42; SERVICE = 43; PEDESTRIAN = 44; STREET = 45; TERTIARY = 46;
    SECONDARY = 47; PRIMARY = 48; TRUNK = 49; MOTORWAY = 50; RAIL = 51; TRAM = 52;
}
pub const LAST_LINE: u8 = 63;

// Points, the most important first.
kinds! {
    CITY = 64; SMALL_CITY = 65; VILLAGE = 66; SUBURB = 67; HAMLET = 68; PEAK = 69;
    STATION = 70; HOSPITAL = 71; FUEL = 72; CHARGING = 73; PHARMACY = 74; POLICE = 75; PARKING = 76;
    HOTEL = 77; FOOD = 78; SHOP = 79; MONEY = 80; SIGHT = 81; SCHOOL = 82; TOILET = 83; CAMP = 84;
    GREEN = 85; OTHER = 86; LAKE = 87; AIRPORT = 88; STOP = 89; HOUSE = 90; COUNTRY = 91; STATE = 92;
    STREET_NAME = 100;
}

pub fn is_settlement(kind: u8) -> bool {
    (CITY..=HAMLET).contains(&kind) || matches!(kind, COUNTRY | STATE)
}

/// Which names come first if there is not room for all.
pub fn order(kind: u8) -> u8 {
    match kind {
        COUNTRY => 0,
        STATE => 1,
        AIRPORT | LAKE => PEAK,
        kind => kind,
    }
}

/// What a kind is called on the screen.
pub fn name_of(kind: u8) -> &'static str {
    match kind {
        CITY => "City",
        SMALL_CITY => "Town",
        VILLAGE => "Village",
        SUBURB => "District",
        HAMLET => "Hamlet",
        PEAK => "Summit",
        STATION => "Station",
        HOSPITAL => "Hospital",
        FUEL => "Fuel",
        CHARGING => "Charging station",
        PHARMACY => "Pharmacy",
        POLICE => "Police",
        PARKING => "Parking",
        HOTEL => "Hotel",
        FOOD => "Food and drink",
        SHOP => "Shop",
        MONEY => "Bank",
        SIGHT => "Sight",
        SCHOOL => "School",
        TOILET => "Toilet",
        CAMP => "Camp site",
        GREEN => "Park",
        LAKE => "Water",
        AIRPORT => "Airport",
        STOP => "Stop",
        HOUSE => "Address",
        COUNTRY => "Country",
        STATE => "Region",
        STREET_NAME => "Street",
        _ => "Place",
    }
}

/// More words that a place of this kind is found by.
pub fn words_of(kind: u8) -> &'static str {
    match kind {
        STATION => "station train",
        HOSPITAL => "hospital emergency",
        FUEL => "fuel gas petrol station",
        CHARGING => "charging ev station",
        PHARMACY => "pharmacy drugstore chemist",
        POLICE => "police",
        PARKING => "parking car park",
        HOTEL => "hotel hostel lodging",
        FOOD => "food restaurant cafe bar",
        SHOP => "shop store",
        MONEY => "bank atm cash",
        SCHOOL => "school university",
        TOILET => "toilet restroom",
        CAMP => "camp site",
        GREEN => "park",
        _ => "",
    }
}

/// Places that are worth showing even if they have no name.
pub fn useful_without_name(kind: u8) -> bool {
    matches!(kind, FUEL | CHARGING | PHARMACY | HOSPITAL | POLICE | PARKING | TOILET | MONEY)
}

pub fn area(tags: &Tags) -> Option<u8> {
    let mut found = None;
    for (key, value) in tags.iter() {
        let kind = match (key, value) {
            ("area", "no") => return None,
            ("natural", "water") | ("waterway", "riverbank" | "dock") | ("landuse", "reservoir" | "basin") => WATER,
            ("leisure", "swimming_pool") => WATER,
            ("natural", "wood" | "scrub") | ("landuse", "forest") => WOOD,
            ("natural", "grassland" | "heath" | "fell" | "wetland")
            | ("landuse", "grass" | "meadow" | "village_green" | "recreation_ground" | "cemetery" | "greenfield") => GRASS,
            ("leisure", "park" | "garden" | "golf_course" | "nature_reserve" | "dog_park") => PARK,
            ("leisure", "pitch" | "track" | "playground" | "stadium") => PITCH,
            ("natural", "sand" | "beach" | "shingle") => SAND,
            ("natural", "glacier") => ICE,
            ("landuse", "farmland" | "orchard" | "vineyard" | "farmyard" | "allotments") => FARM,
            ("landuse", "residential") => TOWN,
            ("landuse", "industrial" | "commercial" | "retail" | "quarry" | "railway" | "construction" | "military") => WORKS,
            ("amenity", "school" | "university" | "college" | "hospital") => CAMPUS,
            ("aeroway", "aerodrome") => AIRFIELD,
            ("aeroway", "apron" | "runway") => RUNWAY_AREA,
            ("man_made", "pier") => SQUARE,
            ("building", value) if value != "no" => BUILDING,
            _ => continue,
        };
        // A hospital's building is a building.
        found = found.max(Some(kind));
    }
    // A street that is an area is one only if it says so.
    if found.is_none() && tags.is("area", "yes") && matches!(tags.get("highway"), Some("pedestrian" | "footway" | "service")) {
        return Some(SQUARE);
    }
    found
}

pub fn line(tags: &Tags) -> Option<u8> {
    for (key, value) in tags.iter() {
        let kind = match (key, value) {
            ("waterway", "river" | "canal") => RIVER,
            ("waterway", "stream" | "ditch" | "drain") => STREAM,
            ("railway", "rail" | "light_rail" | "subway" | "narrow_gauge") => RAIL,
            ("railway", "tram") => TRAM,
            ("aeroway", "runway") => RUNWAY,
            ("aeroway", "taxiway") => TAXIWAY,
            ("man_made", "pier") => PIER,
            ("route", "ferry") => FERRY,
            ("boundary", "administrative") => match tags.get("admin_level") {
                Some("2") => BORDER,
                Some("3" | "4") => STATE_BORDER,
                _ => continue,
            },
            _ => continue,
        };
        if matches!(kind, RAIL | RIVER | STREAM) && tags.get("tunnel").is_some_and(|tunnel| tunnel != "no") {
            return None;
        }
        return Some(kind);
    }
    None
}

pub fn point(tags: &Tags) -> Option<u8> {
    let mut found: Option<u8> = None;
    for (key, value) in tags.iter() {
        let kind = match (key, value) {
            ("place", "city") => CITY,
            ("place", "town") => SMALL_CITY,
            ("place", "village") => VILLAGE,
            ("place", "suburb" | "quarter" | "borough") => SUBURB,
            ("place", "hamlet" | "neighbourhood" | "isolated_dwelling" | "locality") => HAMLET,
            ("natural", "peak" | "volcano") => PEAK,
            ("railway", "station" | "halt") | ("aeroway", "aerodrome" | "terminal") | ("amenity", "bus_station" | "ferry_terminal") => STATION,
            ("amenity", "hospital" | "clinic" | "doctors") => HOSPITAL,
            ("amenity", "fuel") => FUEL,
            ("amenity", "charging_station") => CHARGING,
            ("amenity", "pharmacy") => PHARMACY,
            ("amenity", "police" | "fire_station" | "embassy") => POLICE,
            ("amenity", "parking") if !matches!(tags.get("access"), Some("private" | "no" | "customers" | "permit")) => PARKING,
            ("amenity", "restaurant" | "cafe" | "fast_food" | "bar" | "pub" | "ice_cream" | "biergarten" | "food_court") => FOOD,
            ("amenity", "bank" | "atm" | "bureau_de_change") => MONEY,
            ("amenity", "school" | "university" | "college" | "kindergarten" | "library") => SCHOOL,
            ("amenity", "toilets") => TOILET,
            ("amenity", "theatre" | "cinema" | "arts_centre" | "place_of_worship" | "marketplace" | "townhall")
            | ("tourism", "museum" | "attraction" | "gallery" | "viewpoint" | "zoo" | "theme_park" | "artwork")
            | ("historic", "castle" | "monument" | "memorial" | "ruins" | "fort")
            | ("leisure", "stadium" | "sports_centre" | "marina") => SIGHT,
            ("amenity", "post_office" | "community_centre" | "courthouse" | "veterinary" | "dentist") | ("office", _) => OTHER,
            ("tourism", "hotel" | "hostel" | "motel" | "guest_house" | "apartment" | "alpine_hut") => HOTEL,
            ("tourism", "camp_site" | "caravan_site") => CAMP,
            ("leisure", "park" | "nature_reserve" | "garden" | "golf_course") => GREEN,
            ("shop", value) if !matches!(value, "no" | "vacant") => SHOP,
            _ => continue,
        };
        found = Some(found.map_or(kind, |known| known.min(kind)));
    }
    found
}

/// A road as its tags describe it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Way {
    pub kind: u8,
    pub speed: u8,
    /// The number on the signs, or 0, and whether it counts miles.
    pub limit: (u8, bool),
    pub flags: u32,
    pub forward: u32,
    pub backward: u32,
}

/// The number on a speed sign, and whether it counts miles.
fn speed_sign(text: &str) -> Option<(u8, bool)> {
    let digits = text.find(|letter: char| !letter.is_ascii_digit()).unwrap_or(text.len());
    let number: u8 = text[..digits].parse().ok()?;
    (number >= 5).then_some((number, text.contains("mph")))
}

/// In kilometres per hour.
pub fn speed_of((number, miles): (u8, bool)) -> f64 {
    f64::from(number) * if miles { 1.609 } else { 1.0 }
}

pub fn road(tags: &Tags) -> Option<Way> {
    let ferry = tags.is("route", "ferry");
    let highway = tags.get("highway").or(ferry.then_some("ferry"))?;
    let kind_name = highway.strip_suffix("_link").unwrap_or(highway);
    let everyone = CAR | BIKE | FOOT;
    let (kind, speed, mut access) = match kind_name {
        "motorway" => (MOTORWAY, 110, CAR),
        "trunk" => (TRUNK, 90, everyone),
        "primary" => (PRIMARY, 65, everyone),
        "secondary" => (SECONDARY, 60, everyone),
        "tertiary" => (TERTIARY, 50, everyone),
        "unclassified" => (STREET, 40, everyone),
        "residential" | "road" => (STREET, 30, everyone),
        "living_street" => (STREET, 10, everyone),
        "service" => (SERVICE, 15, everyone),
        "track" => (TRACK, 15, everyone),
        "pedestrian" => (PEDESTRIAN, 5, FOOT),
        "busway" | "bus_guideway" => (SERVICE, 15, 0),
        "cycleway" => (CYCLEWAY, 15, BIKE | FOOT),
        "bridleway" | "path" => (PATH, 5, BIKE | FOOT),
        "footway" | "corridor" | "steps" => (PATH, 5, FOOT),
        "ferry" => (FERRY, 15, everyone),
        _ => return None,
    };
    let mut flags = 0;
    let link = highway.ends_with("_link");
    if link {
        flags |= LINK;
    }
    if tags.is("highway", "steps") {
        flags |= STEPS_UP;
    }
    let allowed = |value: &str| matches!(value, "yes" | "designated" | "permissive" | "official");
    let refused = |value: &str| matches!(value, "no" | "agricultural" | "forestry" | "agricultural;forestry" | "emergency" | "use_sidepath");
    let private = |value: &str| matches!(value, "private" | "destination" | "customers" | "delivery" | "residents" | "permit");
    // From what holds for all to what holds for one.
    for (name, who) in [
        ("access", everyone),
        ("vehicle", CAR | BIKE),
        ("motor_vehicle", CAR),
        ("motorcar", CAR),
        ("bicycle", BIKE),
        ("foot", FOOT),
    ] {
        let Some(value) = tags.get(name) else {
            continue;
        };
        if refused(value) {
            access &= !who;
        } else if private(value) {
            if who & CAR != 0 {
                flags |= PRIVATE;
            }
            if value == "private" && name == "access" && kind != SERVICE && kind != TRACK {
                access &= !who;
            }
        } else if allowed(value) && (name != "access" || kind_name != "busway") {
            // A path is not a street because everyone may use it.
            access |= if name == "access" { access } else { who };
            if who & CAR != 0 {
                flags &= !PRIVATE;
            }
        }
    }
    if access == 0 || tags.is("area", "yes") {
        return None;
    }
    let roundabout = matches!(tags.get("junction"), Some("roundabout" | "circular"));
    if roundabout {
        flags |= ROUNDABOUT;
    }
    if tags.is("toll", "yes") {
        flags |= TOLL;
    }
    let surface = tags.get("surface").unwrap_or("");
    let rough = matches!(surface, "unpaved" | "gravel" | "dirt" | "ground" | "grass" | "sand" | "earth" | "mud" | "pebblestone" | "compacted" | "fine_gravel");
    if rough || kind == TRACK && surface.is_empty() {
        flags |= ROUGH;
    }
    let (mut forward, mut backward) = (access, access);
    let oneway = tags.get("oneway").unwrap_or(if roundabout || kind == MOTORWAY { "yes" } else { "no" });
    let against = tags.is("oneway:bicycle", "no")
        || tags.iter().any(|(key, value)| key.starts_with("cycleway") && value.starts_with("opposite"));
    let closed = if against { CAR } else { CAR | BIKE };
    match oneway {
        "yes" | "true" | "1" => backward &= !closed,
        "-1" | "reverse" => forward &= !closed,
        "reversible" | "alternating" => {
            forward &= !CAR;
            backward &= !CAR;
        }
        _ => {}
    }
    let limit = tags.get("maxspeed").and_then(speed_sign).filter(|_| kind != FERRY);
    let speed = match limit {
        Some(limit) => speed_of(limit).min(160.0) as u8,
        _ if link => speed * 2 / 3,
        _ if rough => speed * 2 / 3,
        _ => speed,
    };
    Some(Way { kind, speed, limit: limit.unwrap_or((0, false)), flags, forward, backward })
}

/// Whether a node keeps cars from going on.
pub fn stops_cars(tags: &Tags) -> bool {
    let barrier = matches!(tags.get("barrier"), Some("bollard" | "block" | "cycle_barrier" | "jersey_barrier" | "debris" | "log" | "chain" | "stile" | "turnstile" | "kissing_gate" | "planter"));
    let who = tags.get("motorcar").or(tags.get("motor_vehicle")).or(tags.get("vehicle")).or(tags.get("access"));
    match who {
        Some("no") => tags.get("barrier").is_some(),
        Some("yes" | "destination" | "permissive") => false,
        _ => barrier,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compass::pbf::tests::Writer;
    use crate::compass::pbf::{blocks, Element, Kind};

    fn with<T: Send>(tags: &[(&str, &str)], work: impl Fn(&Tags) -> T + Sync) -> T {
        let path = std::env::temp_dir().join(format!("compass-tags-{}-{:?}", std::process::id(), std::thread::current().id()));
        std::fs::write(&path, Writer::default().way(1, &[1, 2], tags).finish()).unwrap();
        let mut found = None;
        blocks(&path, |block| {
            let mut result = None;
            block.elements(Kind::Way, |element| {
                if let Element::Way { tags, .. } = element {
                    result = Some(work(&tags));
                }
            });
            result
        }, |result, _| found = found.take().or(result)).unwrap();
        std::fs::remove_file(path).unwrap();
        found.unwrap()
    }

    fn way(tags: &[(&str, &str)]) -> Option<Way> {
        with(tags, road)
    }

    #[test]
    fn roads_know_who_may_use_them() {
        let access = |tags: &[(&str, &str)]| way(tags).map(|way| (way.forward, way.backward));
        assert_eq!(access(&[("highway", "residential")]), Some((7, 7)));
        assert_eq!(access(&[("highway", "residential"), ("oneway", "yes")]), Some((7, FOOT)));
        assert_eq!(access(&[("highway", "residential"), ("oneway", "yes"), ("oneway:bicycle", "no")]), Some((7, BIKE | FOOT)));
        assert_eq!(access(&[("highway", "motorway")]), Some((CAR, 0)));
        assert_eq!(access(&[("highway", "footway")]), Some((FOOT, FOOT)));
        assert_eq!(access(&[("highway", "footway"), ("bicycle", "yes")]), Some((BIKE | FOOT, BIKE | FOOT)));
        assert_eq!(access(&[("highway", "footway"), ("access", "yes")]), Some((FOOT, FOOT)));
        assert_eq!(access(&[("highway", "service"), ("access", "no"), ("foot", "yes")]), Some((FOOT, FOOT)));
        assert_eq!(access(&[("highway", "residential"), ("motor_vehicle", "no")]), Some((BIKE | FOOT, BIKE | FOOT)));
        assert_eq!(access(&[("highway", "residential"), ("access", "private")]), None);
        assert_eq!(access(&[("highway", "construction")]), None);
        assert_eq!(way(&[("highway", "service"), ("access", "private")]).unwrap().flags, PRIVATE);
    }

    #[test]
    fn speeds_come_from_the_signs() {
        let speed = |tags: &[(&str, &str)]| way(tags).unwrap().speed;
        assert_eq!(speed(&[("highway", "primary"), ("maxspeed", "80")]), 80);
        assert_eq!(speed(&[("highway", "primary"), ("maxspeed", "50 mph")]), 80);
        assert_eq!(speed(&[("highway", "primary"), ("maxspeed", "none")]), 65);
        assert_eq!(speed(&[("highway", "motorway_link")]), 73);
        let sign = |value: &str| way(&[("highway", "primary"), ("maxspeed", value)]).unwrap().limit;
        assert_eq!([sign("80"), sign("50 mph"), sign("none"), sign("US:urban")], [(80, false), (50, true), (0, false), (0, false)]);
    }

    #[test]
    fn places_and_areas_are_recognised() {
        assert_eq!(with(&[("amenity", "fuel"), ("shop", "convenience")], point), Some(FUEL));
        assert_eq!(with(&[("shop", "vacant")], point), None);
        assert_eq!(with(&[("building", "yes"), ("amenity", "school")], area), Some(BUILDING));
        assert_eq!(with(&[("highway", "pedestrian"), ("area", "yes")], area), Some(SQUARE));
        assert_eq!(with(&[("highway", "pedestrian")], area), None);
        assert_eq!(with(&[("railway", "subway"), ("tunnel", "yes")], line), None);
    }
}
