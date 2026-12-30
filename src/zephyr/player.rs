//! Decodes one track at a time on its own thread, a little ahead of the speaker.

mod seek;

use makepad_audio_decode::{flac, mp3::Mp3Decoder, vorbis::VorbisDecoder};
use makepad_audio_decode::{sniff, AudioError, AudioFormat, Limits};
use makepad_widgets::makepad_platform::audio::{AudioBuffer, AudioInfo};
use makepad_widgets::{log, SignalToUI};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};

const DEFAULT_RATE: u32 = 48_000;
/// Enough to ride out a busy phone.
const BUFFER_SECONDS: usize = 2;
const MAX_FILE_BYTES: u64 = 1 << 30;
/// No music is slower. A header that says 1 Hz would turn one block into an hour of sound.
const LOWEST_RATE: u32 = 4_000;
/// Pausing fades for this long, because a sudden stop clicks.
const FADE_SECONDS: f32 = 0.008;

type Frame = [f32; 2];

struct State {
    /// Changes with every track and seek. Older decoder threads see that and end.
    generation: u64,
    frames: VecDeque<Frame>,
    playing: bool,
    gain: f32,
    /// Where this generation started, and what it has played since.
    start: f64,
    played: u64,
    rate: u32,
    decoded_all: bool,
    failure: Option<String>,
    reported: bool,
}

struct Shared {
    state: Mutex<State>,
    room: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

#[derive(Debug, PartialEq)]
pub enum Outcome {
    Finished,
    Failed(String),
}

#[derive(Clone)]
pub struct Player(Arc<Shared>);

impl Default for Player {
    fn default() -> Self {
        Self(Arc::new(Shared {
            state: Mutex::new(State {
                generation: 0,
                frames: VecDeque::new(),
                playing: false,
                gain: 0.0,
                start: 0.0,
                played: 0,
                rate: DEFAULT_RATE,
                decoded_all: false,
                failure: None,
                reported: true,
            }),
            room: Condvar::new(),
        }))
    }
}

impl Player {
    /// Loads a track from `start` seconds in, replacing the one before.
    pub fn load(&self, path: PathBuf, start: f64) -> Result<(), String> {
        let generation = {
            let mut state = self.0.lock();
            state.generation += 1;
            state.frames.clear();
            state.gain = 0.0;
            state.start = start;
            state.played = 0;
            state.decoded_all = false;
            state.failure = None;
            state.reported = false;
            state.generation
        };
        self.0.room.notify_all();
        let shared = self.0.clone();
        std::thread::Builder::new()
            .name("zephyr-decoder".to_string())
            .spawn(move || {
                let mut sink = Sink::new(&shared, generation, start);
                let result = decode_file(&path, &mut sink);
                sink.finish();
                let heard = sink.heard;
                let mut state = shared.lock();
                if state.generation != generation {
                    return;
                }
                state.decoded_all = true;
                if let Err(error) = result {
                    log!("mobile-os-shell: Zephyr: {}: {error}", path.display());
                    // A damaged ending still counts as a played track.
                    if !heard {
                        state.failure = Some(error);
                        SignalToUI::set_ui_signal();
                    }
                }
            })
            .map(|_| ())
            .map_err(|error| format!("Cannot start the decoder: {error}"))
    }

    pub fn set_playing(&self, playing: bool) {
        self.0.lock().playing = playing;
    }

    pub fn playing(&self) -> bool {
        self.0.lock().playing
    }

    pub fn position(&self) -> f64 {
        let state = self.0.lock();
        state.start + state.played as f64 / state.rate as f64
    }

    /// Reports the end of the current track, once.
    pub fn poll(&self) -> Option<Outcome> {
        let mut state = self.0.lock();
        if state.reported {
            return None;
        }
        let outcome = if let Some(error) = state.failure.take() {
            Outcome::Failed(error)
        } else if state.decoded_all && state.frames.is_empty() {
            Outcome::Finished
        } else {
            return None;
        };
        state.reported = true;
        Some(outcome)
    }

    /// Fills the speaker's buffer. Runs on the audio thread.
    pub fn fill(&self, info: AudioInfo, output: &mut AudioBuffer) {
        output.zero();
        let rate = info.sample_rate.round() as u32;
        let mut state = self.0.lock();
        if rate > 0 && rate != state.rate {
            // Keep the place; the decoder follows with its next block.
            state.start += state.played as f64 / state.rate as f64;
            state.played = 0;
            state.rate = rate;
            state.frames.clear();
        }
        if !state.playing && state.gain == 0.0 {
            return;
        }
        let step = 1.0 / (FADE_SECONDS * state.rate as f32);
        let channels = output.channel_count();
        let had_frames = !state.frames.is_empty();
        for index in 0..output.frame_count() {
            let target = if state.playing { 1.0 } else { 0.0 };
            state.gain += (target - state.gain).clamp(-step, step);
            if state.gain == 0.0 && !state.playing {
                break;
            }
            let Some(frame) = state.frames.pop_front() else {
                break;
            };
            state.played += 1;
            let gain = state.gain;
            if channels == 1 {
                output.channel_mut(0)[index] = (frame[0] + frame[1]) * 0.5 * gain;
            } else {
                for (channel, sample) in frame.into_iter().enumerate().take(channels) {
                    output.channel_mut(channel)[index] = sample * gain;
                }
            }
        }
        if state.frames.is_empty() {
            // Nothing is left to fade out.
            if !state.playing {
                state.gain = 0.0;
            }
            if had_frames && state.decoded_all {
                SignalToUI::set_ui_signal();
            }
        }
        drop(state);
        self.0.room.notify_one();
    }
}

/// Takes decoded sound to the buffer: skips to the start, mixes to stereo, resamples.
struct Sink<'a> {
    shared: &'a Shared,
    generation: u64,
    start: f64,
    /// So many samples come before the start.
    skip: u64,
    resampler: Option<Resampler>,
    mixed: Vec<Frame>,
    ready: Vec<Frame>,
    heard: bool,
}

impl<'a> Sink<'a> {
    fn new(shared: &'a Shared, generation: u64, start: f64) -> Self {
        Self {
            shared,
            generation,
            start,
            skip: 0,
            resampler: None,
            mixed: Vec::new(),
            ready: Vec::new(),
            heard: false,
        }
    }

    /// The number of the first sample that is wanted.
    fn target(&self, rate: u32) -> u64 {
        (self.start * rate as f64) as u64
    }

    /// Returns false once another track has taken over.
    fn push(
        &mut self,
        format: AudioFormat,
        rate: u32,
        channels: usize,
        samples: &[f32],
    ) -> Result<bool, AudioError> {
        if rate < LOWEST_RATE {
            return Err(AudioError::Unsupported("sample rate below 4 kHz"));
        }
        if channels == 0 {
            return Ok(true);
        }
        let count = samples.len() / channels;
        let skipped = self.skip.min(count as u64) as usize;
        self.skip -= skipped as u64;
        if skipped == count {
            // This must still notice a new track.
            return Ok(self.shared.lock().generation == self.generation);
        }
        self.mixed.clear();
        self.mixed.extend(
            samples[skipped * channels..]
                .chunks_exact(channels)
                .map(|frame| to_stereo(format, frame)),
        );
        let output_rate = self.shared.lock().rate;
        if !self.resampler.as_ref().is_some_and(|r| r.from == rate && r.to == output_rate) {
            self.resampler = Some(Resampler::new(rate, output_rate));
        }
        self.ready.clear();
        if let Some(resampler) = &mut self.resampler {
            resampler.push(&self.mixed, &mut self.ready);
        }
        Ok(self.deliver())
    }

    fn finish(&mut self) {
        self.ready.clear();
        if let Some(resampler) = &mut self.resampler {
            resampler.flush(&mut self.ready);
            self.deliver();
        }
    }

    fn deliver(&mut self) -> bool {
        let mut state = self.shared.lock();
        while state.generation == self.generation
            && state.frames.len() >= BUFFER_SECONDS * state.rate as usize
        {
            state = self.shared.room.wait(state).unwrap_or_else(|poisoned| poisoned.into_inner());
        }
        if state.generation != self.generation {
            return false;
        }
        self.heard |= !self.ready.is_empty();
        state.frames.extend(self.ready.iter().copied());
        true
    }
}

fn decode_file(path: &Path, sink: &mut Sink) -> Result<(), String> {
    let length = std::fs::metadata(path).map_err(|error| error.to_string())?.len();
    if length > MAX_FILE_BYTES {
        return Err("The file is too large.".to_string());
    }
    let bytes = std::fs::read(path).map_err(|error| error.to_string())?;
    decode(bytes, sink).map_err(|error| error.to_string())
}

fn decode(mut bytes: Vec<u8>, sink: &mut Sink) -> Result<(), AudioError> {
    let format = sniff(&bytes).ok_or(AudioError::UnknownFormat)?;
    // Room for audiobooks and long mixes; nothing is held in memory for it.
    let limits = Limits::with_max_frames(48_000 * 60 * 60 * 48);
    match format {
        AudioFormat::Mp3 => {
            let decoder = Mp3Decoder::with_limits(&bytes, limits)?;
            let (at, skip) = seek::mp3(&bytes, &decoder, sink.target(decoder.rate()));
            sink.skip = skip;
            let mut decoder = match Mp3Decoder::with_limits(&bytes[at..], limits) {
                // The start lies after the end.
                Err(AudioError::Empty) => return Ok(()),
                decoder => decoder?,
            };
            while let Some(frame) = decoder.next_frame()? {
                if !sink.push(format, frame.rate, frame.channels as usize, frame.pcm)? {
                    return Ok(());
                }
            }
        }
        AudioFormat::Flac => {
            let meta = flac::metadata::parse_metadata(&bytes, limits.max_channels)?;
            let info = &meta.info;
            let (mut at, skip) = seek::flac(&bytes, &meta, sink.target(info.sample_rate));
            sink.skip = skip;
            let (mut samples, mut parts) = seek::flac_room(info);
            let loudest = (1u64 << (info.bits_per_sample - 1)) as f32;
            let mut pcm = Vec::new();
            // FlacDecoder can begin only with the first frame.
            while at < bytes.len() {
                let (_, length) =
                    flac::frame::decode_frame(&bytes[at..], info, &mut samples, &mut parts)?;
                at += length;
                pcm.clear();
                pcm.extend(samples.iter().map(|sample| *sample as f32 / loudest));
                if !sink.push(format, info.sample_rate, info.channels as usize, &pcm)? {
                    return Ok(());
                }
            }
        }
        AudioFormat::OggVorbis => {
            let rate = VorbisDecoder::with_limits(&bytes, limits)?.rate();
            sink.skip = seek::vorbis(&mut bytes, sink.target(rate));
            let mut decoder = VorbisDecoder::with_limits(&bytes, limits)?;
            let channels = decoder.channels() as usize;
            while let Some(block) = decoder.next_block()? {
                if !sink.push(format, rate, channels, block)? {
                    return Ok(());
                }
            }
        }
    }
    Ok(())
}

fn to_stereo(format: AudioFormat, frame: &[f32]) -> Frame {
    // Front left, front right, centre, back left, back right.
    let (left, right, centre, back) = match (format, frame.len()) {
        (_, 0) => return [0.0; 2],
        (_, 1) => return [frame[0]; 2],
        (_, 2) => return [frame[0], frame[1]],
        (AudioFormat::OggVorbis, 3) => (0, 2, Some(1), None),
        (AudioFormat::OggVorbis, 5..) => (0, 2, Some(1), Some((3, 4))),
        (_, 3) => (0, 1, Some(2), None),
        (_, 4) => (0, 1, None, Some((2, 3))),
        (_, 5) => (0, 1, Some(2), Some((3, 4))),
        _ => (0, 1, Some(2), Some((4, 5))),
    };
    let side = std::f32::consts::FRAC_1_SQRT_2;
    let centre = centre.map_or(0.0, |index| frame[index] * side);
    let (back_left, back_right) =
        back.map_or((0.0, 0.0), |(left, right)| (frame[left] * side, frame[right] * side));
    // Loud passages in every channel at once must not clip.
    let scale = 1.0 / (1.0 + 2.0 * side);
    [
        (frame[left] + centre + back_left) * scale,
        (frame[right] + centre + back_right) * scale,
    ]
}

/// Windowed-sinc resampling between any two rates.
struct Resampler {
    from: u32,
    to: u32,
    half: usize,
    /// One row of `2 * half` weights per phase, and one more to blend into.
    weights: Vec<f32>,
    history: Vec<Frame>,
    at: f64,
}

impl Resampler {
    const PHASES: usize = 256;
    const ZEROS: f64 = 16.0;

    fn new(from: u32, to: u32) -> Self {
        // Going down, everything above the new limit has to be removed first.
        let cutoff = (to as f64 / from as f64).min(1.0) * 0.95;
        let half = (Self::ZEROS / cutoff).ceil() as usize;
        let mut weights = Vec::new();
        if from != to {
            for phase in 0..=Self::PHASES {
                let offset = phase as f64 / Self::PHASES as f64;
                let row: Vec<f64> = (0..2 * half)
                    .map(|tap| {
                        let distance = tap as f64 - (half - 1) as f64 - offset;
                        let x = std::f64::consts::PI * distance * cutoff;
                        let sinc = if x.abs() < 1e-9 { 1.0 } else { x.sin() / x };
                        let window = (std::f64::consts::PI * distance / half as f64).clamp(
                            -std::f64::consts::PI,
                            std::f64::consts::PI,
                        );
                        sinc * (0.42 + 0.5 * window.cos() + 0.08 * (2.0 * window).cos())
                    })
                    .collect();
                let sum: f64 = row.iter().sum();
                weights.extend(row.iter().map(|weight| (weight / sum) as f32));
            }
        }
        Self {
            from,
            to,
            half,
            weights,
            history: vec![[0.0; 2]; half - 1],
            at: (half - 1) as f64,
        }
    }

    fn push(&mut self, input: &[Frame], output: &mut Vec<Frame>) {
        if self.from == self.to {
            output.extend_from_slice(input);
            return;
        }
        self.history.extend_from_slice(input);
        let step = self.from as f64 / self.to as f64;
        let taps = 2 * self.half;
        while self.at as usize + self.half < self.history.len() {
            let index = self.at as usize;
            let phase = (self.at - index as f64) * Self::PHASES as f64;
            let row = phase as usize;
            let blend = (phase - row as f64) as f32;
            let first = &self.weights[row * taps..(row + 1) * taps];
            let second = &self.weights[(row + 1) * taps..(row + 2) * taps];
            let frames = &self.history[index + 1 - self.half..index + 1 + self.half];
            let mut sum = [0.0; 2];
            for ((frame, first), second) in frames.iter().zip(first).zip(second) {
                let weight = first + (second - first) * blend;
                sum[0] += frame[0] * weight;
                sum[1] += frame[1] * weight;
            }
            output.push(sum);
            self.at += step;
        }
        let used = (self.at as usize + 1).saturating_sub(self.half).min(self.history.len());
        self.history.drain(..used);
        self.at -= used as f64;
    }

    fn flush(&mut self, output: &mut Vec<Frame>) {
        if self.from != self.to {
            self.push(&vec![[0.0; 2]; self.half], output);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use makepad_widgets::makepad_platform::audio::AudioDeviceId;
    use makepad_widgets::LiveId;

    fn resample(from: u32, to: u32, hertz: f64) -> Vec<Frame> {
        let input: Vec<Frame> = (0..from)
            .map(|n| {
                let value = (n as f64 / from as f64 * hertz * std::f64::consts::TAU).sin() as f32;
                [value, -value]
            })
            .collect();
        let mut resampler = Resampler::new(from, to);
        let mut output = Vec::new();
        // Uneven blocks, as decoders give them.
        for block in input.chunks(1153) {
            resampler.push(block, &mut output);
        }
        resampler.flush(&mut output);
        output
    }

    #[test]
    fn resampling_keeps_length_pitch_and_level() {
        for (from, to) in [(44_100, 48_000), (22_050, 48_000), (96_000, 48_000), (48_000, 44_100), (11_025, 48_000)] {
            let output = resample(from, to, 1000.0);
            assert!((output.len() as i64 - to as i64).abs() <= 1, "{from}->{to}: {}", output.len());
            let worst = (to as usize / 10..to as usize * 9 / 10)
                .map(|n| {
                    let wanted = (n as f64 / to as f64 * 1000.0 * std::f64::consts::TAU).sin() as f32;
                    (output[n][0] - wanted).abs().max((output[n][1] + wanted).abs())
                })
                .fold(0.0, f32::max);
            assert!(worst < 0.001, "{from}->{to}: error {worst}");
        }
    }

    #[test]
    fn resampling_down_removes_what_would_alias() {
        let output = resample(96_000, 48_000, 30_000.0);
        let loudest = output[4800..43_200].iter().map(|f| f[0].abs()).fold(0.0, f32::max);
        assert!(loudest < 0.001, "{loudest}");
    }

    #[test]
    fn surround_sound_is_mixed_without_clipping() {
        for format in [AudioFormat::Flac, AudioFormat::OggVorbis] {
            for channels in 1..=8 {
                let mixed = to_stereo(format, &vec![1.0; channels]);
                assert!(mixed[0] > 0.0 && mixed[0] <= 1.0001 && mixed[0] == mixed[1]);
            }
        }
        // Vorbis has the centre between left and right.
        assert_eq!(to_stereo(AudioFormat::OggVorbis, &[1.0, 0.0, 0.0])[1], 0.0);
        assert_eq!(to_stereo(AudioFormat::OggVorbis, &[0.0, 0.0, 1.0])[0], 0.0);
    }

    fn info(rate: f64) -> AudioInfo {
        AudioInfo { device_id: AudioDeviceId(LiveId(0)), time: None, sample_rate: rate }
    }

    fn queued(player: &Player, frames: usize) {
        let mut state = player.0.lock();
        state.frames.extend(std::iter::repeat([1.0; 2]).take(frames));
        state.reported = false;
        state.playing = true;
    }

    #[test]
    fn position_follows_what_the_speaker_has_taken() {
        let player = Player::default();
        queued(&player, 48_000);
        let mut buffer = AudioBuffer::new_with_size(24_000, 2);
        player.fill(info(48_000.0), &mut buffer);
        assert!((player.position() - 0.5).abs() < 1e-9);
        assert_eq!(player.poll(), None);
    }

    #[test]
    fn pausing_fades_out_and_then_holds_the_position() {
        let player = Player::default();
        queued(&player, 48_000);
        let mut buffer = AudioBuffer::new_with_size(1000, 2);
        player.fill(info(48_000.0), &mut buffer);
        assert_eq!(buffer.channel(0)[999], 1.0);
        player.set_playing(false);
        player.fill(info(48_000.0), &mut buffer);
        assert!(buffer.channel(0)[0] > 0.9 && buffer.channel(0)[999] == 0.0);
        let steepest = buffer.channel(0).windows(2).map(|w| (w[0] - w[1]).abs()).fold(0.0, f32::max);
        assert!(steepest < 0.01, "{steepest}");
        let held = player.position();
        player.fill(info(48_000.0), &mut buffer);
        assert_eq!(player.position(), held);
    }

    #[test]
    fn the_end_is_reported_once_and_only_after_the_last_sound() {
        let player = Player::default();
        queued(&player, 100);
        player.0.lock().decoded_all = true;
        assert_eq!(player.poll(), None);
        player.fill(info(48_000.0), &mut AudioBuffer::new_with_size(480, 2));
        assert_eq!(player.poll(), Some(Outcome::Finished));
        assert_eq!(player.poll(), None);
    }

    #[test]
    fn a_damaged_header_does_not_fill_the_memory() {
        let player = Player::default();
        let mut sink = Sink::new(&player.0, 0, 0.0);
        for rate in [0, 1, 3_999] {
            assert!(sink.push(AudioFormat::Flac, rate, 1, &[0.5; 16]).is_err(), "{rate}");
        }
        assert_eq!(sink.push(AudioFormat::Flac, 8_000, 1, &[0.5; 160]), Ok(true));
        assert!(!player.0.lock().frames.is_empty());
    }

    #[test]
    fn a_jump_into_a_file_begins_with_the_wanted_sample() {
        let player = Player::default();
        let mut sink = Sink::new(&player.0, 0, 7.5);
        decode(seek::tests::flac_file(100, false), &mut sink).unwrap();
        let state = player.0.lock();
        assert_eq!(state.frames.len(), 100 * 4096 - 360_000);
        assert_eq!(state.frames[0][0], 360_000u32 as i16 as f32 / 32_768.0);
    }

    #[test]
    fn a_missing_file_fails_instead_of_hanging() {
        let player = Player::default();
        player.load(PathBuf::from("/nonexistent/track.mp3"), 0.0).unwrap();
        for _ in 0..200 {
            if let Some(outcome) = player.poll() {
                assert!(matches!(outcome, Outcome::Failed(_)));
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("no failure was reported");
    }
}
