//! Finds places, streets and houses in the maps on the phone.

use super::facts::Facts;
use super::kinds;
use super::region::{Entry, Region, Spot};
use std::collections::HashMap;

const MOST: usize = 40;

#[derive(Clone, Debug, PartialEq)]
pub struct Place {
    pub name: String,
    pub detail: String,
    pub kind: u8,
    pub spot: Spot,
    pub facts: Facts,
}

/// Letters without their marks, as they are typed in a hurry.
fn plain(letter: char) -> Option<&'static str> {
    Some(match letter {
        'à'..='å' | 'ā' | 'ă' | 'ą' | 'ǎ' => "a",
        'æ' => "ae",
        'ç' | 'ć' | 'ĉ' | 'ċ' | 'č' => "c",
        'ď' | 'đ' | 'ð' => "d",
        'è'..='ë' | 'ē' | 'ĕ' | 'ė' | 'ę' | 'ě' => "e",
        'ĝ' | 'ğ' | 'ġ' | 'ģ' => "g",
        'ĥ' | 'ħ' => "h",
        'ì'..='ï' | 'ĩ' | 'ī' | 'ĭ' | 'į' | 'ı' => "i",
        'ĵ' => "j",
        'ķ' => "k",
        'ĺ' | 'ļ' | 'ľ' | 'ŀ' | 'ł' => "l",
        'ñ' | 'ń' | 'ņ' | 'ň' => "n",
        'ò'..='ö' | 'ø' | 'ō' | 'ŏ' | 'ő' | 'ơ' => "o",
        'œ' => "oe",
        'ŕ' | 'ŗ' | 'ř' => "r",
        'ś' | 'ŝ' | 'ş' | 'š' | 'ș' => "s",
        'ß' => "ss",
        'ţ' | 'ť' | 'ŧ' | 'ț' => "t",
        'ù'..='ü' | 'ũ' | 'ū' | 'ŭ' | 'ů' | 'ű' | 'ų' | 'ư' => "u",
        'ŵ' => "w",
        'ý' | 'ÿ' | 'ŷ' => "y",
        'þ' => "th",
        'ź' | 'ż' | 'ž' => "z",
        _ => return None,
    })
}

/// Text as it is compared: small letters and numbers, with one space between words.
pub fn fold(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    for letter in text.chars().flat_map(char::to_lowercase) {
        if let Some(plain) = plain(letter) {
            result.push_str(plain);
        } else if letter.is_alphanumeric() {
            result.push(letter);
        } else if !matches!(letter, '\'' | '’' | '.' | '\u{300}'..='\u{36f}') && !result.ends_with(' ') && !result.is_empty() {
            result.push(' ');
        }
    }
    result.truncate(result.trim_end().len());
    result
}

/// Short forms whose letters are not simply the first ones of the word.
fn long_form(word: &str) -> Option<&'static str> {
    Some(match word {
        "rd" => "road",
        "blvd" => "boulevard",
        "hwy" => "highway",
        "ln" => "lane",
        "pkwy" => "parkway",
        "ct" => "court",
        "sq" => "square",
        "pl" => "place",
        "ne" => "northeast",
        "nw" => "northwest",
        "se" => "southeast",
        "sw" => "southwest",
        "mt" => "mount",
        "str" => "strasse",
        _ => return None,
    })
}

/// Whether one of the words begins like this, and whether it is the first.
fn begins(words: &str, start: &str) -> Option<bool> {
    let mut from = 0;
    while let Some(place) = words[from..].find(start) {
        let place = from + place;
        if place == 0 || words.as_bytes()[place - 1] == b' ' {
            return Some(place == 0);
        }
        from = place + start.len();
    }
    None
}

/// "51.5, -0.12", also with N, S, E and W.
pub fn coordinates(text: &str) -> Option<Spot> {
    let text = text.trim().to_uppercase();
    let parts: Vec<&str> = text.split([',', ' ']).filter(|part| !part.is_empty()).collect();
    let number = |part: &str, minus: char, plus: char| {
        let sign = if part.contains(minus) { -1.0 } else { 1.0 };
        let digits = part.trim_matches(|letter| letter == minus || letter == plus || letter == '°');
        digits.parse::<f64>().ok().filter(|number| number.is_finite()).map(|number| number * sign)
    };
    let (lat, lon) = match parts.as_slice() {
        [lat, lon] => (number(lat, 'S', 'N')?, number(lon, 'W', 'E')?),
        [lat, south, lon, west] if ["N", "S"].contains(south) && ["E", "W"].contains(west) => {
            (number(&format!("{lat}{south}"), 'S', 'N')?, number(&format!("{lon}{west}"), 'W', 'E')?)
        }
        _ => return None,
    };
    // "12 34" could be a house number, so there has to be a point.
    (text.contains('.') && lat.abs() <= 85.0 && lon.abs() <= 180.0).then(|| Spot::from_degrees(lat, lon))
}

/// The best places for the words, those near `near` first.
pub fn search(regions: &[Region], words: &str, near: Spot) -> Vec<Place> {
    let folded = fold(words);
    let words: Vec<&str> = folded.split(' ').filter(|word| !word.is_empty()).collect();
    if words.is_empty() {
        return Vec::new();
    }
    // One of the words may be the number of a house.
    let number = words.iter().position(|word| word.starts_with(|letter: char| letter.is_ascii_digit())).filter(|_| words.len() > 1);
    let mut best: Vec<(f64, Place)> = Vec::new();
    for region in regions {
        for entry in region.entries() {
            let mut first = false;
            let fits = |(place, word): (usize, &&str), first: &mut bool| {
                let found = begins(entry.words, word).or_else(|| begins(entry.words, long_form(word)?));
                if let Some(start) = found {
                    *first |= start && place == 0;
                }
                found.is_some()
            };
            let all = words.iter().enumerate().all(|word| fits(word, &mut first));
            let mut house = None;
            if !all {
                let Some(number) = number.filter(|_| entry.houses.1 > 0) else {
                    continue;
                };
                if !words.iter().enumerate().filter(|(place, _)| *place != number).all(|(place, word)| {
                    first |= begins(entry.words, word) == Some(true);
                    fits((place, word), &mut first)
                }) {
                    continue;
                }
                house = region.houses(entry.houses).find(|(text, _)| fold(text) == words[number]);
                if house.is_none() {
                    continue;
                }
            }
            let name = region.text(entry.name);
            let spot = house.map_or(entry.spot, |(_, spot)| spot);
            let distance = near.distance(spot);
            // A town far away is as good as a shop around the corner.
            let weight = match entry.kind {
                _ if house.is_some() => 0.5,
                kinds::CITY => 0.0,
                kinds::SMALL_CITY => 0.8,
                kinds::VILLAGE => 1.6,
                kinds::SUBURB => 2.0,
                kinds::STATION | kinds::HOSPITAL => 2.0,
                kinds::STREET_NAME => 2.6,
                _ => 2.4,
            };
            let whole = fold(name) == folded;
            let score = weight + (1.0 + distance / 1000.0).ln() * 0.9 - f64::from(u8::from(whole)) * 2.5
                - f64::from(u8::from(first)) * 1.5;
            if best.len() >= MOST && best.last().is_some_and(|(worst, _)| *worst <= score) {
                continue;
            }
            let name = match house {
                Some((number, _)) => format!("{name} {number}"),
                None if name.is_empty() => kinds::name_of(entry.kind).to_string(),
                None => name.to_string(),
            };
            let detail = [region.text(entry.within), if house.is_some() { "" } else { kinds::name_of(entry.kind) }];
            let detail = detail.into_iter().filter(|part| !part.is_empty() && *part != name).collect::<Vec<_>>().join("  ·  ");
            let facts = if house.is_some() { Facts::default() } else { Facts::read(region.text(entry.facts)) };
            let place = Place { name, detail, kind: entry.kind, spot, facts };
            let at = best.partition_point(|(known, _)| *known <= score);
            best.insert(at, (score, place));
            best.truncate(MOST);
        }
    }
    let mut places: Vec<Place> = Vec::new();
    for (_, place) in best {
        // Two maps can hold the same place at their border.
        if !places.iter().any(|known| known.name == place.name && known.spot.distance(place.spot) < 60.0) {
            places.push(place);
        }
    }
    places
}

/// A place of the map as it is listed.
fn place_of(region: &Region, entry: &Entry) -> Place {
    let kind = kinds::name_of(entry.kind);
    let (name, facts) = (region.text(entry.name), Facts::read(region.text(entry.facts)));
    let detail = [if name.is_empty() { "" } else { kind }, facts.address.as_str(), &facts.more];
    Place {
        name: if name.is_empty() { kind } else { name }.to_string(),
        detail: detail.into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join("  ·  "),
        kind: entry.kind,
        spot: entry.spot,
        facts,
    }
}

/// The nearest places of a kind.
pub fn around(regions: &[Region], kind: u8, near: Spot) -> Vec<Place> {
    let mut found: Vec<(f64, usize, Entry)> = Vec::new();
    for (number, region) in regions.iter().enumerate() {
        let entries = region.entries().filter(|entry| entry.kind == kind);
        found.extend(entries.map(|entry| (near.distance(entry.spot), number, entry)));
    }
    found.sort_by(|a, b| a.0.total_cmp(&b.0));
    // Two maps can hold the same place at their border.
    found.dedup_by(|a, b| a.2.spot == b.2.spot);
    found.truncate(MOST);
    found.into_iter().map(|(_, number, entry)| place_of(&regions[number], &entry)).collect()
}

/// A place beside a way: where along it, and how far off, in metres.
#[derive(Clone, Debug, PartialEq)]
pub struct Beside {
    pub place: Place,
    pub at: f64,
    pub off: f64,
}

/// The places of a kind that lie beside a way from some point on, in the order in which they come.
pub fn beside(regions: &[Region], kind: u8, spots: &[Spot], metres: &[f64], from: f64) -> Vec<Beside> {
    /// Farther from the way than this is not beside it.
    const REACH: f64 = 900.0;
    // The parts of the way by the tile that they are in, and the tiles around it.
    let mut tiles: HashMap<(u32, u32), Vec<usize>> = HashMap::new();
    for place in metres.partition_point(|at| *at < from).saturating_sub(1)..spots.len().saturating_sub(1) {
        let (a, b) = (spots[place].tile(14), spots[place + 1].tile(14));
        for x in a.0.min(b.0).saturating_sub(1)..=a.0.max(b.0) + 1 {
            for y in a.1.min(b.1).saturating_sub(1)..=a.1.max(b.1) + 1 {
                tiles.entry((x, y)).or_default().push(place);
            }
        }
    }
    let mut found: Vec<Beside> = Vec::new();
    for region in regions {
        for entry in region.entries().filter(|entry| entry.kind == kind) {
            let parts = tiles.get(&entry.spot.tile(14)).map_or(&[][..], Vec::as_slice);
            let near = parts.iter().map(|place| {
                let (on, share) = entry.spot.on_line(spots[*place], spots[place + 1]);
                (entry.spot.distance(on), metres[*place] + (metres[place + 1] - metres[*place]) * share)
            });
            let Some((off, at)) = near.min_by(|a, b| a.0.total_cmp(&b.0)) else {
                continue;
            };
            if off < REACH && at >= from && !found.iter().any(|known| known.place.spot == entry.spot) {
                found.push(Beside { place: place_of(region, &entry), at, off });
            }
        }
    }
    found.sort_by(|a, b| a.at.total_cmp(&b.at));
    found.truncate(MOST);
    found
}

/// What the maps know about the place of a kind at a spot.
pub fn facts_at(regions: &[Region], kind: u8, spot: Spot) -> Facts {
    let here = regions.iter().filter(|region| region.bounds.has(spot));
    here.flat_map(|region| region.entries().filter(|entry| entry.kind == kind).map(move |entry| (region, entry)))
        .find(|(_, entry)| entry.spot.distance(spot) < 2.0)
        .map_or_else(Facts::default, |(region, entry)| Facts::read(region.text(entry.facts)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_are_compared_without_marks() {
        assert_eq!(fold("  Café “Zürich”, St. John's "), "cafe zurich st johns");
        assert_eq!(fold("Łódź Straße 5-7"), "lodz strasse 5 7");
    }

    #[test]
    fn a_word_is_found_by_its_beginning() {
        assert_eq!(begins("north main street", "main"), Some(false));
        assert_eq!(begins("north main street", "nor"), Some(true));
        assert_eq!(begins("north main street", "ain"), None);
        assert_eq!(begins("aab ab", "ab"), Some(false));
    }

    #[test]
    fn coordinates_are_told_from_addresses() {
        let near = |text: &str, lat: f64, lon: f64| {
            let spot = coordinates(text).unwrap_or_else(|| panic!("{text}"));
            assert!(spot.distance(Spot::from_degrees(lat, lon)) < 1.0, "{text}");
        };
        near("51.5,-0.12", 51.5, -0.12);
        near(" 51.5° N, 0.12° W ", 51.5, -0.12);
        near("33.86S 151.2E", -33.86, 151.2);
        for text in ["12 34", "12 Main Street", "1.5", "99.5,10", "nan,inf", ""] {
            assert!(coordinates(text).is_none(), "{text}");
        }
    }

    #[test]
    fn places_of_a_kind_are_found_near_and_along_a_way() {
        use super::super::route::tests::{at, made, spot, town};
        let mut writer = town();
        for (id, row, column) in [(901, 0.2, 2.6), (902, 0.1, 1.2), (903, 0.1, 0.1)] {
            let name = format!("Pump {id}");
            writer.node(id, at(row, column), &[("amenity", "fuel"), ("name", &name), ("opening_hours", "24/7"), ("phone", "+1 555 0100")]);
        }
        writer.node(904, at(0.1, 1.9), &[("amenity", "pharmacy")]);
        let map = made("beside", &mut writer);
        let near = around(&map.0, kinds::FUEL, spot(0.0, 3.0));
        assert_eq!(near.iter().map(|place| place.name.as_str()).collect::<Vec<_>>(), ["Pump 901", "Pump 902", "Pump 903"]);
        assert_eq!((near[0].facts.hours.as_str(), near[0].facts.phone.as_str()), ("24/7", "+1 555 0100"));
        let way = [spot(0.0, 0.0), spot(0.0, 2.0), spot(0.0, 3.0)];
        let along = beside(&map.0, kinds::FUEL, &way, &[0.0, 200.0, 300.0], 50.0);
        assert_eq!(along.iter().map(|one| one.place.name.as_str()).collect::<Vec<_>>(), ["Pump 902", "Pump 901"]);
        assert!((along[1].at - 260.0).abs() < 2.0 && (along[1].off - 20.0).abs() < 1.0);
        assert_eq!(facts_at(&map.0, kinds::FUEL, spot(0.2, 2.6)).hours, "24/7");
        assert_eq!(facts_at(&map.0, kinds::FUEL, spot(0.0, 1.0)), Facts::default());
    }
}
