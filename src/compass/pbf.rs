//! Reads OpenStreetMap's own file format, `.osm.pbf`.
//!
//! Such a file is a row of compressed blocks. Each is read on a thread of its own, and the
//! results arrive in the order of the file.

use std::fs::File;
use std::io::{self, BufReader, Read};
use std::path::Path;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};

/// No block is allowed to be larger than this.
const MOST_BYTES: usize = 32 * 1024 * 1024;

fn damaged(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("the map data is damaged: {what}"))
}

/// Protocol Buffers, as far as these files use them.
#[derive(Clone, Copy)]
pub struct Message<'a>(pub &'a [u8]);

pub enum Value<'a> {
    Number(u64),
    Bytes(&'a [u8]),
}

impl<'a> Value<'a> {
    pub fn number(&self) -> u64 {
        match self {
            Value::Number(number) => *number,
            Value::Bytes(_) => 0,
        }
    }

    pub fn bytes(&self) -> &'a [u8] {
        match self {
            Value::Number(_) => &[],
            Value::Bytes(bytes) => bytes,
        }
    }
}

fn varint(bytes: &mut &[u8]) -> Option<u64> {
    let mut number = 0u64;
    for shift in (0..64).step_by(7) {
        let (first, rest) = bytes.split_first()?;
        *bytes = rest;
        number |= u64::from(first & 0x7f) << shift;
        if first & 0x80 == 0 {
            return Some(number);
        }
    }
    None
}

pub fn signed(number: u64) -> i64 {
    (number >> 1) as i64 ^ -((number & 1) as i64)
}

impl<'a> Iterator for Message<'a> {
    type Item = (u64, Value<'a>);

    /// Ends at the first thing that makes no sense.
    fn next(&mut self) -> Option<Self::Item> {
        let bytes = &mut self.0;
        let key = varint(bytes)?;
        let fixed = |bytes: &mut &'a [u8], size: usize| {
            let (value, rest) = bytes.split_at_checked(size)?;
            *bytes = rest;
            Some(value)
        };
        let value = match key & 7 {
            0 => Value::Number(varint(bytes)?),
            1 => Value::Bytes(fixed(bytes, 8)?),
            2 => {
                let size = usize::try_from(varint(bytes)?).ok()?;
                Value::Bytes(fixed(bytes, size)?)
            }
            5 => Value::Bytes(fixed(bytes, 4)?),
            _ => return None,
        };
        Some((key >> 3, value))
    }
}

/// Numbers that are packed one after the other.
#[derive(Clone, Copy, Default)]
pub struct Packed<'a>(pub &'a [u8]);

impl Iterator for Packed<'_> {
    type Item = u64;

    fn next(&mut self) -> Option<u64> {
        varint(&mut self.0)
    }
}

pub struct Tags<'a> {
    strings: &'a [&'a [u8]],
    pairs: Vec<(u32, u32)>,
}

impl<'a> Tags<'a> {
    /// Names and values in turn.
    pub fn of(strings: &'a [&'a [u8]]) -> Self {
        let pairs = (0..strings.len() as u32 / 2).map(|pair| (pair * 2, pair * 2 + 1)).collect();
        Self { strings, pairs }
    }

    pub fn is_empty(&self) -> bool {
        self.pairs.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = (&'a str, &'a str)> + '_ {
        let text = |place: u32| {
            self.strings.get(place as usize).and_then(|bytes| std::str::from_utf8(bytes).ok()).unwrap_or("")
        };
        self.pairs.iter().map(move |(key, value)| (text(*key), text(*value)))
    }

    pub fn get(&self, name: &str) -> Option<&'a str> {
        self.iter().find(|(key, _)| *key == name).map(|(_, value)| value)
    }

    pub fn is(&self, name: &str, wanted: &str) -> bool {
        self.get(name) == Some(wanted)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Node,
    Way,
    Relation,
}

pub struct Member<'a> {
    pub kind: Kind,
    pub id: i64,
    pub role: &'a str,
}

pub enum Element<'a> {
    /// The place is in ten-millionths of a degree: latitude, then longitude.
    Node { id: i64, place: (i32, i32), tags: Tags<'a> },
    Way { id: i64, nodes: Vec<i64>, tags: Tags<'a> },
    Relation { members: Vec<Member<'a>>, tags: Tags<'a> },
}

/// One block of a file, unpacked.
pub struct Block(Vec<u8>);

impl Block {
    /// Calls `found` with every element of the wanted kind.
    pub fn elements(&self, wanted: Kind, mut found: impl FnMut(Element)) {
        let mut strings: Vec<&[u8]> = Vec::new();
        let (mut granularity, mut lat_offset, mut lon_offset) = (100i64, 0i64, 0i64);
        for (field, value) in Message(&self.0) {
            match field {
                1 => strings = Message(value.bytes()).filter(|(field, _)| *field == 1).map(|(_, text)| text.bytes()).collect(),
                17 => granularity = value.number() as i64,
                19 => lat_offset = value.number() as i64,
                20 => lon_offset = value.number() as i64,
                _ => {}
            }
        }
        let place = |lat: i64, lon: i64| {
            let scale = |offset: i64, number: i64| {
                (offset.wrapping_add(granularity.wrapping_mul(number)) / 100).clamp(-1_800_000_000, 1_800_000_000) as i32
            };
            (scale(lat_offset, lat), scale(lon_offset, lon))
        };
        for (_, group) in Message(&self.0).filter(|(field, _)| *field == 2) {
            for (field, value) in Message(group.bytes()) {
                match (field, wanted) {
                    (1, Kind::Node) => {
                        let (mut id, mut lat, mut lon) = (0, 0, 0);
                        let (mut keys, mut values) = (Packed::default(), Packed::default());
                        for (field, value) in Message(value.bytes()) {
                            match field {
                                1 => id = signed(value.number()),
                                2 => keys = Packed(value.bytes()),
                                3 => values = Packed(value.bytes()),
                                8 => lat = signed(value.number()),
                                9 => lon = signed(value.number()),
                                _ => {}
                            }
                        }
                        let pairs = keys.zip(values).map(|(key, value)| (key as u32, value as u32)).collect();
                        found(Element::Node { id, place: place(lat, lon), tags: Tags { strings: &strings, pairs } });
                    }
                    (2, Kind::Node) => {
                        let mut parts = [Packed::default(); 4];
                        for (field, value) in Message(value.bytes()) {
                            match field {
                                1 => parts[0] = Packed(value.bytes()),
                                8 => parts[1] = Packed(value.bytes()),
                                9 => parts[2] = Packed(value.bytes()),
                                10 => parts[3] = Packed(value.bytes()),
                                _ => {}
                            }
                        }
                        let [ids, lats, lons, mut texts] = parts;
                        let (mut id, mut lat, mut lon) = (0i64, 0i64, 0i64);
                        for ((next_id, next_lat), next_lon) in ids.zip(lats).zip(lons) {
                            id = id.wrapping_add(signed(next_id));
                            lat = lat.wrapping_add(signed(next_lat));
                            lon = lon.wrapping_add(signed(next_lon));
                            let mut pairs = Vec::new();
                            while let Some(key) = texts.next().filter(|key| *key != 0) {
                                pairs.push((key as u32, texts.next().unwrap_or(0) as u32));
                            }
                            let tags = Tags { strings: &strings, pairs };
                            found(Element::Node { id, place: place(lat, lon), tags });
                        }
                    }
                    (3, Kind::Way) | (4, Kind::Relation) => {
                        let mut id = 0;
                        let mut parts = [Packed::default(); 5];
                        for (field, value) in Message(value.bytes()) {
                            match field {
                                1 => id = value.number() as i64,
                                2 => parts[0] = Packed(value.bytes()),
                                3 => parts[1] = Packed(value.bytes()),
                                8 => parts[2] = Packed(value.bytes()),
                                9 => parts[3] = Packed(value.bytes()),
                                10 => parts[4] = Packed(value.bytes()),
                                _ => {}
                            }
                        }
                        let [keys, values, eight, nine, ten] = parts;
                        let pairs = keys.zip(values).map(|(key, value)| (key as u32, value as u32)).collect();
                        let tags = Tags { strings: &strings, pairs };
                        let add = |sum: &mut i64, step: u64| {
                            *sum = sum.wrapping_add(signed(step));
                            Some(*sum)
                        };
                        if wanted == Kind::Way {
                            found(Element::Way { id, nodes: eight.scan(0, add).collect(), tags });
                            continue;
                        }
                        let members = eight
                            .zip(nine.scan(0, add))
                            .zip(ten)
                            .map(|((role, id), kind)| Member {
                                kind: [Kind::Node, Kind::Way, Kind::Relation][(kind as usize).min(2)],
                                id,
                                role: strings
                                    .get(role as usize)
                                    .and_then(|role| std::str::from_utf8(role).ok())
                                    .unwrap_or(""),
                            })
                            .collect();
                        found(Element::Relation { members, tags });
                    }
                    _ => {}
                }
            }
        }
    }
}

/// The next block as it is in the file, with its type.
fn next_blob(file: &mut impl Read) -> io::Result<Option<(String, Vec<u8>)>> {
    let mut size = [0; 4];
    match file.read_exact(&mut size) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(error) => return Err(error),
    }
    let size = u32::from_be_bytes(size) as usize;
    if size > 64 * 1024 {
        return Err(damaged("a header is too long"));
    }
    let mut header = vec![0; size];
    file.read_exact(&mut header)?;
    let (mut kind, mut size) = (String::new(), 0);
    for (field, value) in Message(&header) {
        match field {
            1 => kind = String::from_utf8_lossy(value.bytes()).into_owned(),
            3 => size = value.number() as usize,
            _ => {}
        }
    }
    if size > MOST_BYTES {
        return Err(damaged("a block is too long"));
    }
    let mut blob = vec![0; size];
    file.read_exact(&mut blob)?;
    Ok(Some((kind, blob)))
}

fn unpack(blob: &[u8]) -> io::Result<Block> {
    for (field, value) in Message(blob) {
        match field {
            1 => return Ok(Block(value.bytes().to_vec())),
            3 => {
                return miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(value.bytes(), MOST_BYTES)
                    .map(Block)
                    .map_err(|_| damaged("a block cannot be unpacked"))
            }
            _ => {}
        }
    }
    Err(damaged("a block is packed in a way that is not known"))
}

/// Gives every block to `work`, on all processors, and each result to `take`, in order.
/// `take` also learns how many bytes of the file have been read.
pub fn blocks<T: Send>(
    path: &Path,
    work: impl Fn(&Block) -> T + Sync,
    mut take: impl FnMut(T, u64),
) -> io::Result<()> {
    let threads = std::thread::available_parallelism().map_or(4, usize::from).clamp(2, 8);
    let mut file = BufReader::with_capacity(1 << 20, File::open(path)?);
    std::thread::scope(|scope| {
        // Every block brings the way for its own answer, which keeps the order.
        type Order<T> = (Vec<u8>, mpsc::SyncSender<io::Result<T>>);
        let (orders, waiting) = mpsc::sync_channel::<Order<T>>(threads);
        let waiting = Arc::new(Mutex::new(waiting));
        let (answers, results) = mpsc::sync_channel(threads * 2);
        let reader = scope.spawn(move || -> io::Result<()> {
            let mut read = 0u64;
            while let Some((kind, blob)) = next_blob(&mut file)? {
                read += blob.len() as u64;
                if kind != "OSMData" {
                    continue;
                }
                let (answer, result) = mpsc::sync_channel(1);
                // Both fail only if the other side has given up, which has its own error.
                if answers.send((result, read)).is_err() || orders.send((blob, answer)).is_err() {
                    break;
                }
            }
            Ok(())
        });
        for _ in 0..threads {
            let waiting = waiting.clone();
            let work = &work;
            scope.spawn(move || loop {
                let order = waiting.lock().map(|waiting| waiting.recv());
                let Ok(Ok((blob, answer))) = order else {
                    return;
                };
                let _ = answer.send(unpack(&blob).map(|block| work(&block)));
            });
        }
        drop(waiting);
        let mut outcome = Ok(());
        for (result, read) in results {
            match result.recv().unwrap_or_else(|_| Err(damaged("a block cannot be read"))) {
                Ok(result) => take(result, read),
                Err(error) => {
                    outcome = Err(error);
                    break;
                }
            }
        }
        outcome.and(reader.join().unwrap_or_else(|_| Err(damaged("the file cannot be read"))))
    })
}

#[cfg(test)]
pub mod tests {
    use super::*;

    fn put(out: &mut Vec<u8>, mut number: u64) {
        while number >= 0x80 {
            out.push(number as u8 | 0x80);
            number >>= 7;
        }
        out.push(number as u8);
    }

    fn field(out: &mut Vec<u8>, name: u64, bytes: &[u8]) {
        put(out, name << 3 | 2);
        put(out, bytes.len() as u64);
        out.extend(bytes);
    }

    fn zigzag(number: i64) -> u64 {
        (number << 1 ^ number >> 63) as u64
    }

    type Pairs<'a> = &'a [(&'a str, &'a str)];

    /// Makes map data for tests, in degrees.
    #[derive(Default)]
    pub struct Writer {
        strings: Vec<String>,
        nodes: Vec<u8>,
        ways: Vec<u8>,
        relations: Vec<u8>,
    }

    impl Writer {
        fn text(&mut self, text: &str) -> u64 {
            if self.strings.is_empty() {
                self.strings.push(String::new());
            }
            let place = self.strings.iter().position(|known| known == text).unwrap_or_else(|| {
                self.strings.push(text.to_string());
                self.strings.len() - 1
            });
            place as u64
        }

        fn tags(&mut self, out: &mut Vec<u8>, tags: Pairs) {
            let (mut keys, mut values) = (Vec::new(), Vec::new());
            for (key, value) in tags {
                put(&mut keys, self.text(key));
                put(&mut values, self.text(value));
            }
            field(out, 2, &keys);
            field(out, 3, &values);
        }

        pub fn node(&mut self, id: i64, (lat, lon): (f64, f64), tags: Pairs) -> &mut Self {
            let mut out = vec![1 << 3];
            put(&mut out, zigzag(id));
            self.tags(&mut out, tags);
            for (name, degrees) in [(8, lat), (9, lon)] {
                put(&mut out, name << 3);
                put(&mut out, zigzag((degrees * 1e7).round() as i64));
            }
            field(&mut self.nodes, 1, &out);
            self
        }

        pub fn way(&mut self, id: i64, nodes: &[i64], tags: Pairs) -> &mut Self {
            let mut out = vec![1 << 3];
            put(&mut out, id as u64);
            self.tags(&mut out, tags);
            let (mut refs, mut last) = (Vec::new(), 0);
            for node in nodes {
                put(&mut refs, zigzag(node - last));
                last = *node;
            }
            field(&mut out, 8, &refs);
            field(&mut self.ways, 3, &out);
            self
        }

        pub fn relation(&mut self, id: i64, members: &[(Kind, i64, &str)], tags: Pairs) -> &mut Self {
            let mut out = vec![1 << 3];
            put(&mut out, id as u64);
            self.tags(&mut out, tags);
            let (mut roles, mut ids, mut kinds, mut last) = (Vec::new(), Vec::new(), Vec::new(), 0);
            for (kind, id, role) in members {
                put(&mut roles, self.text(role));
                put(&mut ids, zigzag(id - last));
                put(&mut kinds, *kind as u64);
                last = *id;
            }
            field(&mut out, 8, &roles);
            field(&mut out, 9, &ids);
            field(&mut out, 10, &kinds);
            field(&mut self.relations, 4, &out);
            self
        }

        pub fn finish(&mut self) -> Vec<u8> {
            self.text("");
            let (mut strings, mut file) = (Vec::new(), Vec::new());
            for text in &self.strings {
                field(&mut strings, 1, text.as_bytes());
            }
            let mut blob = |kind: &str, data: &[u8]| {
                let mut packed = Vec::new();
                field(&mut packed, 3, &miniz_oxide::deflate::compress_to_vec_zlib(data, 6));
                let mut header = Vec::new();
                field(&mut header, 1, kind.as_bytes());
                put(&mut header, 3 << 3);
                put(&mut header, packed.len() as u64);
                file.extend((header.len() as u32).to_be_bytes());
                file.extend(header);
                file.extend(packed);
            };
            blob("OSMHeader", &[]);
            for group in [&self.nodes, &self.ways, &self.relations] {
                let mut block = Vec::new();
                field(&mut block, 1, &strings);
                field(&mut block, 2, group);
                blob("OSMData", &block);
            }
            file
        }
    }

    fn all(path: &Path, kind: Kind) -> io::Result<Vec<String>> {
        let mut found = Vec::new();
        let work = |block: &Block| {
            let mut texts = Vec::new();
            block.elements(kind, |element| {
                texts.push(match element {
                    Element::Node { id, place, tags } => format!("{id} {place:?} {:?}", tags.iter().collect::<Vec<_>>()),
                    Element::Way { id, nodes, tags } => format!("{id} {nodes:?} {:?}", tags.get("name")),
                    Element::Relation { members, tags } => {
                        let members: Vec<_> = members.iter().map(|member| (member.kind, member.id, member.role)).collect();
                        format!("{members:?} {}", tags.is("type", "x"))
                    }
                })
            });
            texts
        };
        blocks(path, work, |texts, _| found.extend(texts))?;
        Ok(found)
    }

    #[test]
    fn what_was_written_is_read() {
        let file = Writer::default()
            .node(5, (52.1, -5.25), &[("name", "Café")])
            .node(-3, (-1.0, 179.9), &[])
            .way(7, &[5, -3, 5], &[("name", "Ring")])
            .relation(9, &[(Kind::Way, 7, "outer"), (Kind::Node, 5, "")], &[("type", "x")])
            .finish();
        let path = std::env::temp_dir().join(format!("compass-pbf-{}", std::process::id()));
        std::fs::write(&path, &file).unwrap();
        assert_eq!(
            all(&path, Kind::Node).unwrap(),
            ["5 (521000000, -52500000) [(\"name\", \"Café\")]", "-3 (-10000000, 1799000000) []"]
        );
        assert_eq!(all(&path, Kind::Way).unwrap(), ["7 [5, -3, 5] Some(\"Ring\")"]);
        assert_eq!(all(&path, Kind::Relation).unwrap(), ["[(Way, 7, \"outer\"), (Node, 5, \"\")] true"]);

        // A file that ends early, or is damaged, gives an error or less, but never a crash.
        std::fs::write(&path, &file[..file.len() - 20]).unwrap();
        assert!(all(&path, Kind::Relation).is_err());
        let mut seed = 7u32;
        for _ in 0..1500 {
            let mut bad = file.clone();
            for _ in 0..3 {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let place = (seed >> 8) as usize % bad.len();
                bad[place] = seed as u8;
            }
            std::fs::write(&path, &bad).unwrap();
            for kind in [Kind::Node, Kind::Way, Kind::Relation] {
                let _ = all(&path, kind);
            }
        }
        std::fs::remove_file(&path).unwrap();
    }
}
