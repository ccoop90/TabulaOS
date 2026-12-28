//! What plays next.

use super::library::Track;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Repeat {
    #[default]
    Off,
    All,
    One,
}

impl Repeat {
    pub fn next(self) -> Self {
        match self {
            Self::Off => Self::All,
            Self::All => Self::One,
            Self::One => Self::Off,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::All => "all",
            Self::One => "one",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        [Self::Off, Self::All, Self::One].into_iter().find(|repeat| repeat.name() == name)
    }
}

#[derive(Default)]
pub struct Queue {
    tracks: Vec<Arc<Track>>,
    /// Indices into `tracks`, in playing order.
    order: Vec<usize>,
    at: usize,
    pub shuffle: bool,
    pub repeat: Repeat,
}

impl Queue {
    pub fn set(&mut self, tracks: Vec<Arc<Track>>, start: usize, seed: u64) {
        self.tracks = tracks;
        self.arrange(start, seed);
    }

    pub fn len(&self) -> usize {
        self.tracks.len()
    }

    pub fn current(&self) -> Option<&Arc<Track>> {
        self.tracks.get(*self.order.get(self.at)?)
    }

    pub fn set_shuffle(&mut self, shuffle: bool, seed: u64) {
        self.shuffle = shuffle;
        if let Some(&current) = self.order.get(self.at) {
            self.arrange(current, seed);
        }
    }

    /// Shuffled queues start with the current track, so that every other one follows.
    fn arrange(&mut self, current: usize, seed: u64) {
        self.order = (0..self.tracks.len()).collect();
        self.at = current.min(self.tracks.len().saturating_sub(1));
        if !self.shuffle || self.order.is_empty() {
            return;
        }
        self.order.swap(0, self.at);
        self.at = 0;
        let mut random = seed | 1;
        for last in (2..self.order.len()).rev() {
            random ^= random << 13;
            random ^= random >> 7;
            random ^= random << 17;
            self.order.swap(last, 1 + (random % last as u64) as usize);
        }
    }

    /// Moves on. `ended` says that the track played out, which is when it may repeat.
    pub fn advance(&mut self, ended: bool) -> bool {
        if self.order.is_empty() {
            return false;
        }
        if ended && self.repeat == Repeat::One {
            return true;
        }
        if self.at + 1 < self.order.len() {
            self.at += 1;
            return true;
        }
        if self.repeat == Repeat::Off {
            return false;
        }
        self.at = 0;
        true
    }

    pub fn go_back(&mut self) {
        if self.at > 0 {
            self.at -= 1;
        } else if self.repeat != Repeat::Off {
            self.at = self.order.len().saturating_sub(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn queue(length: usize, start: usize, shuffle: bool) -> Queue {
        let tracks = (0..length)
            .map(|number| Arc::new(Track { number: number as u32, ..Default::default() }))
            .collect();
        let mut queue = Queue { shuffle, ..Default::default() };
        queue.set(tracks, start, 99);
        queue
    }

    fn number(queue: &Queue) -> u32 {
        queue.current().unwrap().number
    }

    #[test]
    fn plays_to_the_end_and_stops() {
        let mut queue = queue(3, 1, false);
        assert!(queue.advance(true));
        assert_eq!(number(&queue), 2);
        assert!(!queue.advance(true));
        assert_eq!(number(&queue), 2);
    }

    #[test]
    fn repeat_one_yields_to_the_next_button() {
        let mut queue = queue(2, 0, false);
        queue.repeat = Repeat::One;
        assert!(queue.advance(true));
        assert_eq!(number(&queue), 0);
        assert!(queue.advance(false));
        assert_eq!(number(&queue), 1);
    }

    #[test]
    fn repeat_all_wraps_both_ways() {
        let mut queue = queue(3, 2, false);
        queue.repeat = Repeat::All;
        assert!(queue.advance(true));
        assert_eq!(number(&queue), 0);
        queue.go_back();
        assert_eq!(number(&queue), 2);
    }

    #[test]
    fn shuffle_plays_everything_once_and_starts_with_the_chosen_track() {
        for length in [1, 2, 3, 50] {
            let mut queue = queue(length, length / 2, true);
            assert_eq!(number(&queue) as usize, length / 2);
            let mut heard = vec![number(&queue)];
            while queue.advance(true) {
                heard.push(number(&queue));
            }
            heard.sort();
            assert_eq!(heard, (0..length as u32).collect::<Vec<_>>());
        }
    }

    #[test]
    fn turning_shuffle_off_continues_from_the_same_track() {
        let mut queue = queue(20, 4, true);
        queue.advance(false);
        let current = number(&queue);
        queue.set_shuffle(false, 1);
        assert_eq!(number(&queue), current);
        assert_eq!(queue.advance(false), current < 19);
    }

    #[test]
    fn an_empty_queue_has_nothing_to_play() {
        let mut queue = Queue::default();
        queue.go_back();
        assert!(!queue.advance(true));
        assert!(queue.current().is_none());
    }
}
