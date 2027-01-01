//! Reads ZIM files, the format of the Kiwix project's knowledge packs.
//! See <https://wiki.openzim.org/wiki/ZIM_file_format>.

use std::collections::VecDeque;
use std::fs::File;
use std::io::{self, BufReader, Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::rc::Rc;

const MAGIC: u32 = 0x44D_495A;
const HEADER: usize = 80;
const REDIRECT: u16 = 0xffff;
const NONE: u32 = u32::MAX;
/// Entries that are no longer in use, from this kind on.
const SPECIAL: u16 = 0xfffd;
/// No path or title in a wiki comes near this.
const MAX_ENTRY: usize = 64 * 1024;
/// Clusters are about 2 MB. A larger one is not text.
const MAX_CLUSTER: u64 = 256 * 1024 * 1024;
const KEPT_CLUSTERS: usize = 4;
const MAX_REDIRECTS: usize = 8;

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    kind: u16,
    space: u8,
    /// The entry that a redirect leads to, or the cluster and the place in it.
    target: (u32, u32),
    pub path: String,
    title: String,
}

impl Entry {
    /// Packs leave the title out where it is the same as the path.
    pub fn title(&self) -> String {
        if self.title.is_empty() { self.path.replace('_', " ") } else { self.title.clone() }
    }
}

struct Cluster {
    data: Vec<u8>,
    /// Whether places in it take eight bytes.
    wide: bool,
}

pub struct Zim {
    file: File,
    length: u64,
    entries: u32,
    clusters: u32,
    paths: u64,
    cluster_list: u64,
    main: u32,
    kinds: Vec<String>,
    /// Where the articles are: `C`, or `A` in older files.
    space: u8,
    recent: VecDeque<(u32, Rc<Cluster>)>,
}

fn bad(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what)
}

fn number<const SIZE: usize>(data: &[u8], place: usize) -> io::Result<[u8; SIZE]> {
    data.get(place..place + SIZE)
        .and_then(|bytes| bytes.try_into().ok())
        .ok_or_else(|| bad("the pack ends too early"))
}

fn short(data: &[u8], place: usize) -> io::Result<u16> {
    number(data, place).map(u16::from_le_bytes)
}

fn long(data: &[u8], place: usize) -> io::Result<u32> {
    number(data, place).map(u32::from_le_bytes)
}

fn wide(data: &[u8], place: usize) -> io::Result<u64> {
    number(data, place).map(u64::from_le_bytes)
}

fn text(data: &[u8], place: usize) -> Option<(String, usize)> {
    let end = place + data.get(place..)?.iter().position(|byte| *byte == 0)?;
    Some((String::from_utf8_lossy(&data[place..end]).into_owned(), end + 1))
}

impl Zim {
    pub fn open(path: &Path) -> io::Result<Self> {
        let mut file = File::open(path)?;
        let length = file.metadata()?.len();
        let mut header = [0; HEADER];
        file.read_exact(&mut header)?;
        if long(&header, 0)? != MAGIC {
            return Err(bad("this is not a ZIM file"));
        }
        let (major, minor) = (short(&header, 4)?, short(&header, 6)?);
        if !(5..=6).contains(&major) {
            return Err(bad("this pack has an unknown version"));
        }
        let mut zim = Self {
            file,
            length,
            entries: long(&header, 24)?,
            clusters: long(&header, 28)?,
            paths: wide(&header, 32)?,
            cluster_list: wide(&header, 48)?,
            main: long(&header, 64)?,
            kinds: Vec::new(),
            space: if major == 6 && minor >= 1 { b'C' } else { b'A' },
            recent: VecDeque::new(),
        };
        let kinds = zim.read(wide(&header, 56)?, MAX_ENTRY)?;
        let mut place = 0;
        while let Some((kind, next)) = text(&kinds, place).filter(|(kind, _)| !kind.is_empty()) {
            zim.kinds.push(kind);
            place = next;
        }
        Ok(zim)
    }

    /// Reads up to `size` bytes, or less at the end of the file.
    fn read(&mut self, place: u64, size: usize) -> io::Result<Vec<u8>> {
        let size = self.length.saturating_sub(place).min(size as u64) as usize;
        let mut data = vec![0; size];
        self.file.seek(SeekFrom::Start(place))?;
        self.file.read_exact(&mut data)?;
        Ok(data)
    }

    fn entry(&mut self, index: u32) -> io::Result<Entry> {
        if index >= self.entries {
            return Err(bad("the pack refers to a page that it does not have"));
        }
        let place = wide(&self.read(self.paths + 8 * u64::from(index), 8)?, 0)?;
        // Nearly every entry fits in the first piece.
        let mut size = 512;
        loop {
            let data = self.read(place, size)?;
            let kind = short(&data, 0)?;
            let space = *data.get(3).ok_or_else(|| bad("the pack ends too early"))?;
            let (target, start) = match kind {
                REDIRECT => ((long(&data, 8)?, 0), 12),
                SPECIAL.. => ((NONE, 0), 8),
                _ => ((long(&data, 8)?, long(&data, 12)?), 16),
            };
            let words = text(&data, start)
                .and_then(|(path, next)| text(&data, next).map(|(title, _)| (path, title)));
            if let Some((path, title)) = words {
                return Ok(Entry { kind, space, target, path, title });
            }
            if data.len() < size || size >= MAX_ENTRY {
                return Err(bad("the pack has a damaged entry"));
            }
            size *= 8;
        }
    }

    fn find_in(&mut self, space: u8, path: &str) -> io::Result<Option<Entry>> {
        let wanted = (space, path.as_bytes());
        let (mut low, mut high) = (0, self.entries);
        while low < high {
            let middle = low + (high - low) / 2;
            let entry = self.entry(middle)?;
            match (entry.space, entry.path.as_bytes()).cmp(&wanted) {
                std::cmp::Ordering::Less => low = middle + 1,
                std::cmp::Ordering::Greater => high = middle,
                std::cmp::Ordering::Equal => return Ok(Some(entry)),
            }
        }
        Ok(None)
    }

    fn follow(&mut self, mut entry: Entry) -> io::Result<Entry> {
        for _ in 0..MAX_REDIRECTS {
            if entry.kind != REDIRECT {
                return Ok(entry);
            }
            entry = self.entry(entry.target.0)?;
        }
        Err(bad("the pack leads in circles"))
    }

    fn is_page(&self, entry: &Entry) -> bool {
        entry.space == self.space
            && self.kinds.get(entry.kind as usize).is_some_and(|kind| kind.starts_with("text/html"))
    }

    /// The page at a path, wherever its redirects lead. `None` if there is none.
    pub fn page(&mut self, path: &str) -> io::Result<Option<Entry>> {
        let Some(entry) = self.find_in(self.space, path)? else {
            return Ok(None);
        };
        let entry = self.follow(entry)?;
        Ok(self.is_page(&entry).then_some(entry))
    }

    pub fn main_page(&mut self) -> io::Result<Option<Entry>> {
        let entry = match self.main {
            NONE => self.find_in(b'W', "mainPage")?,
            index => Some(self.entry(index)?),
        };
        entry.map(|entry| self.follow(entry)).transpose()
    }

    /// Some page, chosen by numbers from outside. `None` if they all miss.
    pub fn some_page(&mut self, numbers: impl IntoIterator<Item = u64>) -> io::Result<Option<Entry>> {
        if self.entries == 0 {
            return Ok(None);
        }
        for number in numbers {
            let entry = self.entry((number % u64::from(self.entries)) as u32)?;
            let entry = self.follow(entry)?;
            if self.is_page(&entry) {
                return Ok(Some(entry));
            }
        }
        Ok(None)
    }

    /// What the pack says about itself, such as its `Title`.
    #[cfg(test)]
    pub fn detail(&mut self, name: &str) -> io::Result<Option<String>> {
        let Some(entry) = self.find_in(b'M', name)? else {
            return Ok(None);
        };
        Ok(Some(String::from_utf8_lossy(&self.content(&entry)?).trim().to_string()))
    }

    pub fn content(&mut self, entry: &Entry) -> io::Result<Vec<u8>> {
        if entry.kind >= SPECIAL {
            return Err(bad("this page has no content"));
        }
        let (cluster, blob) = entry.target;
        let cluster = self.cluster(cluster)?;
        let size = if cluster.wide { 8 } else { 4 };
        let place = |blob: usize| -> io::Result<usize> {
            let place = blob.checked_mul(size).ok_or_else(|| bad("the pack has a damaged entry"))?;
            Ok(if cluster.wide { wide(&cluster.data, place)? as usize } else { long(&cluster.data, place)? as usize })
        };
        let count = place(0)? / size;
        if blob as usize + 1 >= count {
            return Err(bad("the pack has a damaged entry"));
        }
        cluster
            .data
            .get(place(blob as usize)?..place(blob as usize + 1)?)
            .map(<[u8]>::to_vec)
            .ok_or_else(|| bad("the pack has a damaged entry"))
    }

    fn cluster(&mut self, index: u32) -> io::Result<Rc<Cluster>> {
        if let Some(place) = self.recent.iter().position(|(known, _)| *known == index) {
            let found = self.recent.remove(place).ok_or_else(|| bad("lost a cluster"))?;
            self.recent.push_front(found.clone());
            return Ok(found.1);
        }
        if index >= self.clusters {
            return Err(bad("the pack has a damaged entry"));
        }
        let place = wide(&self.read(self.cluster_list + 8 * u64::from(index), 8)?, 0)?;
        let info = *self.read(place, 1)?.first().ok_or_else(|| bad("the pack ends too early"))?;
        self.file.seek(SeekFrom::Start(place + 1))?;
        let mut data = Vec::new();
        match info & 0x0f {
            0 | 1 => {
                // Nothing says where a plain cluster ends but its own last offset.
                let size = if info & 0x10 != 0 { 8 } else { 4 };
                let mut first = vec![0; size];
                self.file.read_exact(&mut first)?;
                let first = if size == 8 { wide(&first, 0)? } else { u64::from(long(&first, 0)?) };
                let last = self.read(place + 1 + first.saturating_sub(size as u64), size)?;
                let end = if size == 8 { wide(&last, 0)? } else { u64::from(long(&last, 0)?) };
                if end > MAX_CLUSTER {
                    return Err(bad("this page is too large"));
                }
                data = self.read(place + 1, end as usize)?;
            }
            5 => {
                let decoder = ruzstd::decoding::StreamingDecoder::new(&mut self.file)
                    .map_err(|error| bad(&format!("the pack is damaged: {error}")))?;
                if decoder.take(MAX_CLUSTER + 1).read_to_end(&mut data)? as u64 > MAX_CLUSTER {
                    return Err(bad("this page is too large"));
                }
            }
            // Packs until 2020.
            4 => unpack_old(&mut self.file, &mut data)?,
            _ => return Err(bad("this pack is too old: its compression is no longer in use")),
        }
        let cluster = Rc::new(Cluster { data, wide: info & 0x10 != 0 });
        self.recent.push_front((index, cluster.clone()));
        self.recent.truncate(KEPT_CLUSTERS);
        Ok(cluster)
    }
}

fn unpack_old(packed: impl Read, data: &mut Vec<u8>) -> io::Result<()> {
    match lzma_rs::xz_decompress(&mut BufReader::new(packed), &mut Room(data)) {
        // By then all of it has been read and checked. Other clusters follow.
        Err(lzma_rs::error::Error::XzError(problem)) if problem == "Unexpected data after last XZ block" => Ok(()),
        result => result.map_err(|error| bad(&format!("the pack is damaged: {error:?}"))),
    }
}

/// Takes as much as a cluster may hold.
struct Room<'a>(&'a mut Vec<u8>);

impl Write for Room<'_> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if (self.0.len() + data.len()) as u64 > MAX_CLUSTER {
            return Err(bad("this page is too large"));
        }
        self.0.extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Small packs for tests.
#[cfg(test)]
pub mod tests {
    use super::*;

    /// A pack with pages and redirects, given as `(path, title, page or target)`.
    /// Its main page is the first in alphabetical order.
    pub fn pack(pages: &[(&str, &str, Result<&str, &str>)]) -> Vec<u8> {
        let mut pages = pages.to_vec();
        pages.sort();
        let find = |path: &str| pages.iter().position(|(known, _, _)| *known == path).unwrap() as u32;
        let texts: Vec<&str> = pages.iter().filter_map(|(_, _, page)| page.ok()).collect();
        let mut entries = Vec::new();
        let mut blob = 0u32;
        for (path, title, page) in &pages {
            let mut entry = Vec::new();
            let kind = if page.is_ok() { 0u16 } else { REDIRECT };
            entry.extend(kind.to_le_bytes());
            entry.extend([0, b'C']);
            entry.extend(0u32.to_le_bytes());
            match page {
                Ok(_) => {
                    entry.extend(0u32.to_le_bytes());
                    entry.extend(blob.to_le_bytes());
                    blob += 1;
                }
                Err(target) => entry.extend(find(target).to_le_bytes()),
            }
            entry.extend(path.as_bytes());
            entry.push(0);
            entry.extend(title.as_bytes());
            entry.push(0);
            entries.push(entry);
        }
        let kinds = b"text/html\0\0";
        let paths = HEADER + kinds.len();
        let clusters = paths + 8 * entries.len();
        let mut place = clusters + 8;
        let mut file = Vec::new();
        file.extend(MAGIC.to_le_bytes());
        file.extend(6u16.to_le_bytes());
        file.extend(1u16.to_le_bytes());
        file.extend([0; 16]);
        file.extend((entries.len() as u32).to_le_bytes());
        file.extend(1u32.to_le_bytes());
        for value in [paths as u64, 0, clusters as u64, HEADER as u64] {
            file.extend(value.to_le_bytes());
        }
        file.extend(0u32.to_le_bytes());
        file.extend(NONE.to_le_bytes());
        file.extend(0u64.to_le_bytes());
        assert_eq!(file.len(), HEADER);
        file.extend(kinds);
        for entry in &entries {
            file.extend((place as u64).to_le_bytes());
            place += entry.len();
        }
        file.extend((place as u64).to_le_bytes());
        entries.iter().for_each(|entry| file.extend(entry));
        file.push(1);
        let mut offset = 4 * (texts.len() + 1);
        for text in &texts {
            file.extend((offset as u32).to_le_bytes());
            offset += text.len();
        }
        file.extend((offset as u32).to_le_bytes());
        texts.iter().for_each(|text| file.extend(text.as_bytes()));
        file
    }

    fn open(name: &str, data: &[u8]) -> io::Result<Zim> {
        let path = std::env::temp_dir().join(format!("almanac-{name}-{}.zim", std::process::id()));
        std::fs::write(&path, data).unwrap();
        let zim = Zim::open(&path);
        std::fs::remove_file(path).unwrap();
        zim
    }

    fn sample() -> Vec<u8> {
        pack(&[
            ("Water", "", Ok("<p>Wet.</p>")),
            ("Fire_drill", "Fire drill!", Ok("<p>Hot.</p>")),
            ("H2O", "", Err("Aqua")),
            ("Aqua", "", Err("Water")),
            ("Loop", "", Err("Pool")),
            ("Pool", "", Err("Loop")),
        ])
    }

    #[test]
    fn pages_are_found_through_redirects() {
        let mut zim = open("pages", &sample()).unwrap();
        let water = zim.page("H2O").unwrap().unwrap();
        assert_eq!((water.path.as_str(), water.title()), ("Water", "Water".to_string()));
        assert_eq!(zim.content(&water).unwrap(), b"<p>Wet.</p>");
        let fire = zim.page("Fire_drill").unwrap().unwrap();
        assert_eq!(fire.title(), "Fire drill!");
        assert_eq!(zim.content(&fire).unwrap(), b"<p>Hot.</p>");
        assert_eq!(zim.page("Earth").unwrap(), None);
        assert!(zim.page("Loop").is_err());
        assert_eq!(zim.main_page().unwrap().unwrap().path, "Water");
        assert_eq!(zim.some_page([5]).unwrap().unwrap().path, "Water");
    }

    #[test]
    fn the_compression_of_old_packs_is_read_with_something_behind_it() {
        let mut packed = Vec::new();
        lzma_rs::xz_compress(&mut &b"Bring water to the boil."[..], &mut packed).unwrap();
        let end = packed.len();
        packed.extend(b"the next cluster");
        let mut data = Vec::new();
        unpack_old(&packed[..], &mut data).unwrap();
        assert_eq!(data, b"Bring water to the boil.");
        assert!(unpack_old(&packed[..end - 9], &mut Vec::new()).is_err());
        packed[20] ^= 1;
        assert!(unpack_old(&packed[..], &mut Vec::new()).is_err());
    }

    #[test]
    fn damaged_packs_are_errors_and_nothing_worse() {
        let whole = sample();
        assert!(open("other", b"PK\x03\x04 something else entirely, but long enough to have a header of eighty bytes..").is_err());
        for length in (0..whole.len()).step_by(3) {
            if let Ok(mut zim) = open("cut", &whole[..length]) {
                let _ = zim.page("Water").map(|entry| entry.map(|entry| zim.content(&entry)));
            }
        }
        for place in 24..whole.len() {
            let mut damaged = whole.clone();
            damaged[place] ^= 0xff;
            if let Ok(mut zim) = open("bent", &damaged) {
                let _ = zim.main_page();
                let _ = zim.page("H2O").map(|entry| entry.map(|entry| zim.content(&entry)));
            }
        }
    }
}
