//! What the keyboard knows about English, and what it has learned from its user.
//!
//! Every word has a key: its letters a to z, without accents, apostrophes and capitals. So
//! "dont" finds "don't". A search goes through the tree of all keys and weighs how far the
//! finger was from each letter against how common a word is. Costs are natural logarithms of
//! probabilities, so they add up, and less is better.

use serde_json::{json, Value};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BinaryHeap, HashMap, HashSet};
use std::io::Read as _;

static ENGLISH: &[u8] = include_bytes!("english.zst");

/// How common the most common word is, and what one step less costs.
const MOST: u8 = 222;
const STEP: f32 = 0.064;
const MOST_COST: f32 = 3.0;
/// Longer words are not compared one by one.
const LONGEST: usize = 24;
/// Another letter than the one that was hit, at most.
const WRONG: f32 = 6.0;
const LEFT_OUT: f32 = 4.6;
/// One of two equal letters is easily forgotten.
const ONCE: f32 = 1.2;
const TOO_MANY: f32 = 4.8;
/// One letter too many that is the same as the one before.
const TWICE: f32 = 2.6;
/// A vowel for another one is a slip of the head, wherever the finger was.
const VOWEL: f32 = 4.2;
const SWAPPED: f32 = 3.8;
/// The first letter that is not typed yet, and each one after it.
const FIRST_AHEAD: f32 = 1.3;
const AHEAD: f32 = 0.35;
/// Nobody can read taps that lead further than this.
const MOST_PLACES: usize = 5000;
/// What a word costs more where it does not often stand.
const RARE_HERE: f32 = 0.9;
/// A word of its own counts as this common after its first use.
const OWN: f32 = 110.0;
const MOST_OWN: usize = 4000;
const MOST_PAIRS: usize = 8000;
/// An own word is offered from this use on.
const SURE: u32 = 2;
/// The beginning of a sentence, as a word before the first.
pub const BEGIN: u32 = 0;
/// At least every thirtieth time this is the next word.
const OFTEN: u8 = 55;

/// Distances from a tap to every letter, as costs.
pub type Tap = [f32; 26];

/// A tap on the middle of a key, for letters that were not typed with the finger.
pub fn exact(letter: u8) -> Tap {
    let mut tap = [WRONG; 26];
    tap[usize::from(letter - b'a')] = 0.0;
    tap
}

/// A tap as the search reads it.
struct Letter {
    hits: Tap,
    too_many: f32,
}

impl Letter {
    fn hit(&self, letter: u8) -> f32 {
        self.hits[usize::from(letter - b'a')]
    }
}

fn read(taps: &[Tap]) -> Vec<Letter> {
    let vowels = [0, 4, 8, 14, 20];
    let mut last = None;
    taps.iter()
        .map(|tap| {
            let nearest = (0..26).min_by(|a, b| tap[*a].total_cmp(&tap[*b]));
            let mut hits = *tap;
            if nearest.is_some_and(|letter| vowels.contains(&letter)) {
                for vowel in vowels {
                    hits[vowel] = hits[vowel].min(VOWEL);
                }
            }
            let too_many = if nearest == last { TWICE } else { TOO_MANY };
            last = nearest;
            Letter { hits, too_many }
        })
        .collect()
}

struct Word {
    text: Box<str>,
    common: u8,
    hidden: bool,
}

/// A place in the tree of keys.
#[derive(Clone, Copy)]
struct Node {
    /// The first of its children, which lie next to each other, and how many there are.
    children: u32,
    count: u8,
    letter: u8,
    /// How common the best word from here on is.
    best: u8,
    /// Where its words are in `ending`.
    words: u32,
    words_count: u8,
}

pub struct Words {
    words: Vec<Word>,
    nodes: Vec<Node>,
    ending: Vec<u32>,
    /// By text, as it is written in the list.
    numbers: HashMap<Box<str>, u32>,
    next: HashMap<u32, Box<[(u32, u8)]>>,
    pub own: Own,
}

/// What the user has taught the keyboard.
#[derive(Default)]
pub struct Own {
    /// How often words were used that are in no list, with when they were used last.
    words: BTreeMap<String, (u32, u64)>,
    /// How often one word followed another.
    pairs: BTreeMap<String, BTreeMap<String, u32>>,
    clock: u64,
    pub changed: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub text: String,
    pub cost: f32,
    /// The part of it for how the word differs from the taps.
    pub slip: f32,
    /// Whether it has more letters than were typed.
    pub longer: bool,
}

/// The letters a to z of a word, or nothing if it has others.
pub fn key(text: &str) -> Option<String> {
    let mut key = String::with_capacity(text.len());
    for letter in text.chars().flat_map(char::to_lowercase) {
        match letter {
            'a'..='z' => key.push(letter),
            '\'' | '’' | '-' => {}
            _ => key.push_str(plain(letter)?),
        }
    }
    (!key.is_empty()).then_some(key)
}

/// A letter without its accent.
fn plain(letter: char) -> Option<&'static str> {
    Some(match letter {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' | 'ă' | 'ą' => "a",
        'ç' | 'ć' | 'č' | 'ĉ' | 'ċ' => "c",
        'ď' | 'đ' | 'ð' => "d",
        'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ė' | 'ę' | 'ě' => "e",
        'ğ' | 'ģ' => "g",
        'ħ' => "h",
        'ì' | 'í' | 'î' | 'ï' | 'ī' | 'ı' | 'į' => "i",
        'ķ' => "k",
        'ł' | 'ļ' | 'ľ' => "l",
        'ñ' | 'ń' | 'ň' | 'ņ' => "n",
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' | 'ő' => "o",
        'ř' => "r",
        'ś' | 'š' | 'ş' | 'ș' => "s",
        'ß' => "ss",
        'ť' | 'ț' | 'ţ' => "t",
        'ù' | 'ú' | 'û' | 'ü' | 'ū' | 'ů' | 'ű' => "u",
        'ŵ' => "w",
        'ý' | 'ÿ' => "y",
        'ź' | 'ż' | 'ž' => "z",
        'æ' => "ae",
        'œ' => "oe",
        'þ' => "th",
        _ => return None,
    })
}

fn rarity(common: f32) -> f32 {
    MOST_COST + (f32::from(MOST) - common) * STEP
}

/// The parts of the language file: words, next words, emoji.
pub fn parts() -> Result<[String; 3], String> {
    let mut text = String::new();
    ruzstd::decoding::StreamingDecoder::new(ENGLISH)
        .map_err(|error| error.to_string())?
        .read_to_string(&mut text)
        .map_err(|error| error.to_string())?;
    let mut parts = text.split("\n\n").map(str::to_string);
    match (parts.next(), parts.next(), parts.next()) {
        (Some(words), Some(next), Some(emoji)) => Ok([words, next, emoji]),
        _ => Err("the language file is incomplete".to_string()),
    }
}

impl Words {
    pub fn new(list: &str, followers: &str) -> Self {
        let mut words = Vec::new();
        let mut numbers = HashMap::new();
        let mut keys = Vec::new();
        for line in list.lines() {
            let mut fields = line.split('\t');
            let (Some(text), Some(common)) = (fields.next(), fields.next().and_then(|common| common.parse().ok())) else {
                continue;
            };
            let number = words.len() as u32;
            if let Some(key) = key(text) {
                keys.push((key, number));
            }
            numbers.insert(text.into(), number);
            words.push(Word { text: text.into(), common, hidden: fields.next() == Some("!") });
        }
        // Of one key, the most common word comes first.
        keys.sort();
        let mut tree = Self {
            words,
            nodes: vec![Node { children: 0, count: 0, letter: 0, best: 0, words: 0, words_count: 0 }],
            ending: Vec::with_capacity(keys.len()),
            numbers,
            next: HashMap::new(),
            own: Own::default(),
        };
        tree.grow(0, &keys, 0);
        tree.next = followers
            .lines()
            .filter_map(|line| {
                let mut numbers = line.split('\t').map(|number| number.parse::<u32>());
                let before = numbers.next()?.ok()?;
                let mut pairs = Vec::new();
                while let (Some(Ok(next)), Some(Ok(rare))) = (numbers.next(), numbers.next()) {
                    pairs.push((next.checked_sub(1)?, rare.min(255) as u8));
                }
                Some((before, pairs.into_boxed_slice()))
            })
            .collect();
        tree
    }

    /// Adds what comes below a place: all `keys` share their first `depth` letters.
    fn grow(&mut self, at: usize, keys: &[(String, u32)], depth: usize) {
        let here = keys.iter().take_while(|(key, _)| key.len() == depth).count();
        self.nodes[at].words = self.ending.len() as u32;
        self.nodes[at].words_count = here.min(255) as u8;
        self.ending.extend(keys[..here].iter().map(|(_, number)| number));
        let mut best = keys[..here]
            .iter()
            .map(|(_, number)| &self.words[*number as usize])
            .filter(|word| !word.hidden)
            .map(|word| word.common)
            .max()
            .unwrap_or(0);
        let groups: Vec<_> = keys[here..].chunk_by(|a, b| a.0.as_bytes()[depth] == b.0.as_bytes()[depth]).collect();
        let first = self.nodes.len();
        self.nodes[at].children = first as u32;
        self.nodes[at].count = groups.len() as u8;
        for group in &groups {
            let letter = group[0].0.as_bytes()[depth];
            self.nodes.push(Node { children: 0, count: 0, letter, best: 0, words: 0, words_count: 0 });
        }
        for (place, group) in groups.iter().enumerate() {
            self.grow(first + place, group, depth + 1);
            best = best.max(self.nodes[first + place].best);
        }
        self.nodes[at].best = best;
    }

    fn children(&self, node: usize) -> std::ops::Range<usize> {
        let node = &self.nodes[node];
        node.children as usize..node.children as usize + usize::from(node.count)
    }

    fn ends(&self, node: usize) -> &[u32] {
        let node = &self.nodes[node];
        &self.ending[node.words as usize..node.words as usize + usize::from(node.words_count)]
    }

    /// Words with the number that `followers` and `cost` take for what stands before.
    pub fn before(&self, text: &str) -> Option<u32> {
        let find = |text: &str| self.numbers.get(text).map(|number| number + 1);
        find(text).or_else(|| find(&text.to_lowercase())).or_else(|| find(&capital(&text.to_lowercase())))
    }

    /// Whether this is a word, in one of the ways it may be written.
    pub fn knows(&self, text: &str) -> bool {
        let low = text.to_lowercase();
        self.numbers.contains_key(text)
            || self.numbers.contains_key(low.as_str())
            || self.own.uses(text) >= SURE
            // Names and the like in capitals.
            || (text.chars().count() > 1
                && text.chars().all(|letter| !letter.is_lowercase())
                && self.numbers.contains_key(capital(&low).as_str()))
    }

    pub fn is_hidden(&self, text: &str) -> bool {
        self.numbers.get(text).is_some_and(|number| self.words[*number as usize].hidden)
    }

    /// What a word costs where it stands.
    fn cost(&self, number: u32, before: &Before) -> f32 {
        let word = &self.words[number as usize];
        let alone = rarity(f32::from(word.common));
        let text = before.own.and_then(|own| own.get(&*word.text));
        let learned = text.map_or(0.0, |uses| (1.0 + *uses as f32).ln().min(2.5) + 1.0);
        let after = before.next.iter().find(|(next, _)| *next == number);
        let cost = match after {
            Some((_, rare)) => -(0.6 * (-f32::from(*rare) / 16.0).exp() + 0.4 * (-alone).exp()).ln(),
            None => alone + RARE_HERE,
        };
        cost - learned
    }

    fn context<'a>(&'a self, before: Option<&str>) -> Before<'a> {
        let number = match before {
            Some("") => Some(BEGIN),
            Some(text) => self.before(text),
            None => None,
        };
        Before {
            next: number.and_then(|number| self.next.get(&number)).map_or(&[], |next| next),
            own: before.and_then(|text| self.own.pairs.get(&text.to_lowercase())),
        }
    }

    /// The best words for some taps, the best first. `before` is the word before, empty at the
    /// beginning of a sentence.
    ///
    /// The place in the tree that can still lead to the best word is always looked at next, so the
    /// search is over as soon as nothing better can come.
    pub fn search(&self, taps: &[Tap], before: Option<&str>, most: usize) -> Vec<Found> {
        let taps = &read(taps);
        let context = self.context(before);
        let mut found = Best::new(most);
        // Words that often stand here cost less than the tree promises, so they have their own turn.
        let learned = context.own.into_iter().flatten().filter_map(|(text, _)| self.numbers.get(text.as_str()).copied());
        for number in context.next.iter().map(|(number, _)| *number).chain(learned) {
            let word = &self.words[number as usize];
            let compared = key(&word.text).filter(|_| !word.hidden).and_then(|key| compare(taps, key.as_bytes()));
            if let Some((slip, longer)) = compared {
                found.add(&word.text, slip, self.cost(number, &context), longer);
            }
        }
        let mut places = Places { heap: BinaryHeap::new(), nodes: &self.nodes };
        places.add(0, 0, 0.0, f32::MAX);
        let mut seen = HashSet::new();
        for _ in 0..MOST_PLACES {
            let Some((Reverse(worth), at, done, slip)) = places.heap.pop() else { break };
            let (worth, slip, place) = (f32::from_bits(worth), f32::from_bits(slip), at as usize);
            if worth >= found.worst() {
                break;
            }
            if !seen.insert((at, done)) {
                continue;
            }
            let worst = found.worst();
            let done = usize::from(done);
            if done >= taps.len() {
                let longer = done > taps.len();
                for number in self.ends(place) {
                    let word = &self.words[*number as usize];
                    if !word.hidden {
                        found.add(&word.text, slip, self.cost(*number, &context), longer);
                    }
                }
                for child in self.children(place) {
                    places.add(child, taps.len() + 1, slip + if longer { AHEAD } else { FIRST_AHEAD + AHEAD }, worst);
                }
                continue;
            }
            places.add(place, done + 1, slip + taps[done].too_many, worst);
            let last = self.nodes[place].letter;
            for child in self.children(place) {
                let letter = self.nodes[child].letter;
                places.add(child, done + 1, slip + taps[done].hit(letter), worst);
                if done > 0 {
                    places.add(child, done, slip + if letter == last { ONCE } else { LEFT_OUT }, worst);
                }
                let first = taps.get(done + 1).map_or(f32::MAX, |after| after.hit(letter));
                if first < 1.0 {
                    for second in self.children(child) {
                        let both = first + taps[done].hit(self.nodes[second].letter);
                        if both < 1.0 {
                            places.add(second, done + 2, slip + both + SWAPPED, worst);
                        }
                    }
                }
            }
        }
        self.own.search(taps, &context, &mut found);
        found.list
    }

    /// Two words that follow each other, if a text is both of them without the space, and whether
    /// they often do.
    pub fn apart(&self, text: &str) -> Option<(String, bool)> {
        let low = text.to_lowercase();
        (1..low.len()).filter(|at| low.is_char_boundary(*at)).find_map(|at| {
            let (first, second) = low.split_at(at);
            let (before, after) = (self.numbers.get(first)?, self.numbers.get(second)?);
            let often = self.next.get(&(before + 1))?.iter().find(|(next, _)| next == after)?.1 <= OFTEN;
            Some((format!("{first} {second}"), often))
        })
    }

    /// What may come next.
    pub fn next(&self, before: &str, most: usize) -> Vec<String> {
        let context = self.context(Some(before));
        let mut found = Best::new(most);
        for (number, rare) in context.next {
            let word = &self.words[*number as usize];
            if !word.hidden {
                let learned = context.own.and_then(|own| own.get(&*word.text)).map_or(0.0, |uses| (1.0 + *uses as f32).ln() + 1.0);
                found.add(&word.text, 0.0, f32::from(*rare) / 16.0 - learned, false);
            }
        }
        for (text, uses) in context.own.into_iter().flatten().filter(|(_, uses)| **uses >= SURE) {
            found.add(text, 0.0, 3.0 - (1.0 + *uses as f32).ln(), false);
        }
        found.list.into_iter().map(|found| found.text).collect()
    }

    /// All words between two letters, for finding the one that a finger has drawn.
    pub fn between(&self, first: u8, lasts: u32, mut tell: impl FnMut(&str, u32)) {
        let mut path = vec![first];
        if let Some(child) = self.children(0).find(|child| self.nodes[*child].letter == first) {
            self.walk(child, &mut path, lasts, &mut tell);
        }
    }

    fn walk(&self, node: usize, path: &mut Vec<u8>, lasts: u32, tell: &mut impl FnMut(&str, u32)) {
        let last = path[path.len() - 1];
        if lasts & 1 << (last - b'a') != 0 {
            if let Ok(key) = std::str::from_utf8(path) {
                for number in self.ends(node) {
                    let word = &self.words[*number as usize];
                    // Rare words would only be in the way.
                    if !word.hidden && word.common >= 25 {
                        tell(key, *number);
                    }
                }
            }
        }
        for child in self.children(node) {
            path.push(self.nodes[child].letter);
            self.walk(child, path, lasts, tell);
            path.pop();
        }
    }

    pub fn text(&self, number: u32) -> &str {
        &self.words[number as usize].text
    }

    pub fn costs<'a>(&'a self, before: Option<&str>) -> impl Fn(u32) -> f32 + 'a {
        let context = self.context(before);
        move |number| self.cost(number, &context)
    }

    /// The user has written a word. `sure` if they have insisted on it.
    pub fn learn(&mut self, text: &str, before: Option<&str>, sure: bool) {
        let letters = text.chars().filter(|letter| letter.is_alphabetic()).count();
        if letters < 2 || text.chars().count() > 30 || key(text).is_none() || self.is_hidden(&text.to_lowercase()) {
            return;
        }
        let low = text.to_lowercase();
        let listed = if self.numbers.contains_key(text) {
            Some(text.to_string())
        } else {
            self.numbers.contains_key(low.as_str()).then_some(low)
        };
        let text = match listed {
            Some(text) => text,
            None => {
                self.own.use_word(text, sure);
                text.to_string()
            }
        };
        if let Some(before) = before {
            self.own.use_pair(&before.to_lowercase(), &text);
        }
    }
}

/// What is known from the word before.
struct Before<'a> {
    next: &'a [(u32, u8)],
    own: Option<&'a BTreeMap<String, u32>>,
}

/// The best words so far, without doubles.
struct Best {
    list: Vec<Found>,
    most: usize,
}

/// A place in the tree with what it costs so far, and how many taps are used up.
struct Places<'a> {
    heap: BinaryHeap<(Reverse<u32>, u32, u16, u32)>,
    nodes: &'a [Node],
}

impl Places<'_> {
    fn add(&mut self, node: usize, done: usize, slip: f32, worst: f32) {
        let worth = slip + rarity(f32::from(self.nodes[node].best)) + RARE_HERE;
        if worth < worst {
            // The bits of positive numbers have the same order as the numbers.
            self.heap.push((Reverse(worth.to_bits()), node as u32, done as u16, slip.to_bits()));
        }
    }
}

impl Best {
    fn new(most: usize) -> Self {
        Self { list: Vec::with_capacity(most + 1), most }
    }

    fn worst(&self) -> f32 {
        if self.list.len() < self.most { f32::MAX } else { self.list[self.list.len() - 1].cost }
    }

    fn add(&mut self, text: &str, slip: f32, rest: f32, longer: bool) {
        let cost = slip + rest;
        if cost >= self.worst() {
            return;
        }
        if let Some(known) = self.list.iter().position(|found| found.text == text) {
            if self.list[known].cost <= cost {
                return;
            }
            self.list.remove(known);
        }
        let place = self.list.partition_point(|found| found.cost <= cost);
        self.list.insert(place, Found { text: text.to_string(), cost, slip, longer });
        self.list.truncate(self.most);
    }
}

impl Own {
    pub fn load(text: &str) -> Self {
        let value: Value = serde_json::from_str(text).unwrap_or(Value::Null);
        let count = |value: &Value| value.as_u64().map_or(0, |count| count.min(1_000_000) as u32);
        let mut own = Self::default();
        for (word, uses) in value["words"].as_object().into_iter().flatten() {
            let last = uses[1].as_u64().unwrap_or(0);
            own.clock = own.clock.max(last);
            own.words.insert(word.clone(), (count(&uses[0]), last));
        }
        for (before, next) in value["pairs"].as_object().into_iter().flatten() {
            let next = next.as_object().into_iter().flatten().map(|(word, uses)| (word.clone(), count(uses)));
            own.pairs.insert(before.clone(), next.collect());
        }
        own
    }

    pub fn save(&self) -> String {
        json!({"words": self.words, "pairs": self.pairs}).to_string()
    }

    pub fn uses(&self, text: &str) -> u32 {
        self.words.get(text).map_or(0, |(uses, _)| *uses)
    }

    pub fn forget(&mut self, text: &str) -> bool {
        let known = self.words.remove(text).is_some();
        if known {
            self.pairs.remove(&text.to_lowercase());
            for next in self.pairs.values_mut() {
                next.remove(text);
            }
            self.changed = true;
        }
        known
    }

    pub fn forget_all(&mut self) {
        *self = Self { changed: true, ..Self::default() };
    }

    fn use_word(&mut self, text: &str, sure: bool) {
        self.clock += 1;
        let uses = self.words.entry(text.to_string()).or_insert((0, 0));
        uses.0 = (uses.0 + 1).max(if sure { SURE } else { 0 });
        uses.1 = self.clock;
        self.changed = true;
        if self.words.len() > MOST_OWN {
            // A word that was used once long ago was a slip.
            let oldest = self.words.iter().min_by_key(|(_, (uses, last))| (*uses >= SURE, *last));
            if let Some(word) = oldest.map(|(word, _)| word.clone()) {
                self.words.remove(&word);
            }
        }
    }

    fn use_pair(&mut self, before: &str, text: &str) {
        *self.pairs.entry(before.to_string()).or_default().entry(text.to_string()).or_insert(0) += 1;
        self.changed = true;
        if self.pairs.values().map(BTreeMap::len).sum::<usize>() > MOST_PAIRS {
            self.pairs.retain(|_, next| {
                next.retain(|_, uses| {
                    *uses /= 2;
                    *uses > 0
                });
                !next.is_empty()
            });
        }
    }

    /// Own words that fit some taps. There are few of them, so each is compared.
    fn search(&self, taps: &[Letter], context: &Before, found: &mut Best) {
        for (text, (uses, _)) in self.words.iter().filter(|(_, (uses, _))| *uses >= SURE) {
            let Some(key) = key(text).filter(|key| key.len() + 2 >= taps.len()) else { continue };
            let Some((slip, longer)) = compare(taps, key.as_bytes()) else { continue };
            let next = context.own.and_then(|own| own.get(text)).map_or(0.0, |uses| (1.0 + *uses as f32).ln() + 1.0);
            let common = (OWN + 12.0 * (*uses as f32).ln()).min(190.0);
            found.add(text, slip, rarity(common) - next, longer);
        }
    }
}

/// What it costs to read the taps as this key, or as its beginning.
fn compare(taps: &[Letter], key: &[u8]) -> Option<(f32, bool)> {
    let all = taps.len();
    if key.is_empty() || key.len() > LONGEST || all > LONGEST {
        return None;
    }
    let hit = |done: usize, place: usize| taps[done].hit(key[place]);
    // By letters of the key, and then by taps.
    let mut rows = [[f32::MAX; LONGEST + 1]; LONGEST + 1];
    rows[0][0] = 0.0;
    for done in 1..=all {
        rows[0][done] = rows[0][done - 1] + taps[done - 1].too_many;
    }
    let mut best = (f32::MAX, false);
    for place in 1..=key.len() {
        let left_out = if place > 1 && key[place - 1] == key[place - 2] { ONCE } else { LEFT_OUT };
        for done in 1..=all {
            let mut cost = (rows[place - 1][done - 1] + hit(done - 1, place - 1)).min(rows[place][done - 1] + taps[done - 1].too_many);
            if done < all {
                cost = cost.min(rows[place - 1][done] + left_out);
            }
            if place > 1 && done > 1 {
                let both = hit(done - 1, place - 2) + hit(done - 2, place - 1);
                if both < 1.0 {
                    cost = cost.min(rows[place - 2][done - 2] + both + SWAPPED);
                }
            }
            rows[place][done] = cost;
        }
        let rest = key.len() - place;
        let cost = rows[place][all] + if rest > 0 { FIRST_AHEAD + rest as f32 * AHEAD } else { 0.0 };
        if cost < best.0 {
            best = (cost, rest > 0);
        }
    }
    (best.0 < 9.0).then_some(best)
}

pub fn capital(text: &str) -> String {
    let mut letters = text.chars();
    letters.next().map(|first| first.to_uppercase().chain(letters).collect()).unwrap_or_default()
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::sync::{Mutex, MutexGuard, OnceLock};

    /// The real words, which take a moment to read.
    pub fn english() -> MutexGuard<'static, Words> {
        static WORDS: OnceLock<Mutex<Words>> = OnceLock::new();
        let words = WORDS.get_or_init(|| {
            let [words, next, _] = parts().unwrap();
            Mutex::new(Words::new(&words, &next))
        });
        let mut words = words.lock().unwrap_or_else(|lock| lock.into_inner());
        words.own = Own::default();
        words
    }

    fn taps(text: &str) -> Vec<Tap> {
        text.bytes().map(exact).collect()
    }

    fn found(words: &Words, text: &str, before: Option<&str>) -> Vec<String> {
        words.search(&taps(text), before, 5).into_iter().map(|found| found.text).collect()
    }

    #[test]
    fn words_are_found_with_their_apostrophes_and_capitals() {
        let words = english();
        assert_eq!(found(&words, "dont", None)[0], "don't");
        assert_eq!(found(&words, "london", None)[0], "London");
        assert_eq!(found(&words, "cafe", None)[0], "cafe");
        assert!(words.knows("don't") && words.knows("Hello") && words.knows("LONDON"));
        assert!(!words.knows("dont") && !words.knows("london"));
    }

    #[test]
    fn slips_are_repaired() {
        let words = english();
        for (typed, meant) in [
            ("teh", "the"), ("becuase", "because"), ("tomorow", "tomorrow"), ("acommodate", "accommodate"),
            ("wprk", "work"), ("definately", "definitely"), ("thsi", "this"), ("recieve", "receive"),
            ("helo", "hello"), ("hapen", "happen"),
        ] {
            let found = found(&words, typed, None);
            assert_eq!(found[0], meant, "{typed}: {found:?}");
        }
    }

    #[test]
    fn beginnings_are_completed() {
        let words = english();
        assert!(found(&words, "tomor", None).contains(&"tomorrow".to_string()));
        assert!(found(&words, "restaur", None).contains(&"restaurant".to_string()));
        assert!(words.search(&taps("restaur"), None, 5)[0].longer);
    }

    #[test]
    fn the_word_before_helps() {
        let words = english();
        assert!(words.next("how", 3).iter().any(|next| next == "are" || next == "to"), "{:?}", words.next("how", 3));
        assert!(words.next("thank", 3).contains(&"you".to_string()));
        assert!(!words.next("", 3).is_empty());
        assert!(words.next("qwertz", 3).is_empty());
    }

    #[test]
    fn own_words_are_offered_after_a_second_use_and_can_be_forgotten() {
        let mut words = english();
        words.learn("Zyxelo", Some("dear"), false);
        assert!(!found(&words, "zyxelo", None).contains(&"Zyxelo".to_string()));
        words.learn("Zyxelo", Some("dear"), false);
        assert_eq!(found(&words, "zyxelo", None)[0], "Zyxelo");
        assert_eq!(found(&words, "zyxwlo", None)[0], "Zyxelo");
        assert!(words.knows("Zyxelo"));
        assert!(words.next("dear", 9).contains(&"Zyxelo".to_string()));
        let kept = Own::load(&words.own.save());
        assert_eq!((kept.uses("Zyxelo"), kept.clock), (2, 2));
        assert!(words.own.forget("Zyxelo"));
        assert!(!words.knows("Zyxelo") && !words.next("dear", 9).contains(&"Zyxelo".to_string()));
    }

    #[test]
    fn what_is_learned_stays_small_and_damage_is_ignored() {
        let mut own = Own::default();
        for number in 0..MOST_OWN + 50 {
            own.use_word(&format!("word{number}"), number < 10);
        }
        assert_eq!(own.words.len(), MOST_OWN);
        assert_eq!(own.uses("word3"), SURE);
        for number in 0..MOST_PAIRS + 1 {
            own.use_pair(&format!("a{}", number % 100), &format!("b{number}"));
        }
        assert!(own.pairs.is_empty());
        assert!(Own::load("{\"words\": {\"a\": 3}, \"pairs\": []}").pairs.is_empty());
        assert!(Own::load("nonsense").words.is_empty());
    }

    #[test]
    fn offensive_words_are_known_but_never_offered() {
        let words = Words::new("shot\t90\nshit\t150\t!\n", "");
        assert!(words.knows("shit") && words.is_hidden("shit"));
        assert_eq!(found(&words, "shit", None), ["shot"]);
    }

    #[test]
    fn a_letter_is_looked_up_at_once() {
        let words = english();
        let (mut worst, mut all, mut count) = (0.0f32, 0.0, 0);
        for text in ["definately", "restaurant", "wprk", "the", "unfortunatly", "qwrtzpsdf", "ssssssss"] {
            for end in 1..=text.len() {
                let taps = taps(&text[..end]);
                let begin = std::time::Instant::now();
                words.search(&taps, Some("the"), 5);
                let time = begin.elapsed().as_secs_f32() * 1000.0;
                (worst, all, count) = (worst.max(time), all + time, count + 1);
            }
        }
        println!("{:.2} ms a letter, {worst:.2} ms at most", all / count as f32);
        assert!(worst < 100.0);
    }
}
