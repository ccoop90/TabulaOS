//! Finds the place in a music file from which a wanted sample can be decoded, so that a jump
//! into a long file does not decode everything before it. Decoding begins a little earlier than
//! needed, and each function tells how many samples come out before the wanted one.

use makepad_audio_decode::flac::frame::{decode_frame, parse_header};
use makepad_audio_decode::flac::metadata::{skip_id3, Metadata, StreamInfo};
use makepad_audio_decode::mp3::{FrameHeader, Mp3Decoder, FILTERBANK_DELAY};
use makepad_audio_decode::ogg;

/// This much of a file is quickly decoded.
const CLOSE: usize = 64 * 1024;

/// In an MP3 file every frame has to be passed, but only its header is read.
pub fn mp3(bytes: &[u8], decoder: &Mp3Decoder, target: u64) -> (usize, u64) {
    let header = |at: usize| {
        FrameHeader::parse(u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
    };
    // As for the decoder, a frame counts as the first only if another one follows.
    let first = (skip_id3(bytes)..bytes.len()).find_map(|at| {
        let frame = header(at)?;
        header(at + frame.frame_bytes)?.compatible_with(&frame).then_some((at, frame))
    });
    let Some((mut at, first)) = first else {
        return (0, target);
    };
    if decoder.declared_frames().is_some() || decoder.gapless().is_some() {
        // This frame describes the file, and has no sound.
        at += first.frame_bytes;
    }
    // The decoder leaves out its own delay wherever it begins, but not the delay of the encoder.
    let target = target.saturating_add(decoder.trim().0 - FILTERBANK_DELAY);
    let mut sample = 0;
    // A frame can need data of the ones before it. One second has enough of them.
    while sample + first.sample_rate as u64 <= target {
        let Some(frame) = header(at).filter(|frame| frame.compatible_with(&first)) else {
            break;
        };
        at += frame.frame_bytes;
        sample += frame.samples_per_frame() as u64;
    }
    // The last frame can be cut off.
    (at.min(bytes.len()), target - sample)
}

/// Every frame of a FLAC file has its number, and needs no other one.
pub fn flac(bytes: &[u8], meta: &Metadata, target: u64) -> (usize, u64) {
    let info = &meta.info;
    let (mut samples, mut parts) = flac_room(info);
    let (place, sample) = halve((meta.first_frame, 0), bytes.len(), target, |from, end| {
        // Sound can look like the start of a frame, but then it does not decode. That is rare,
        // except in a file that was made to keep the phone busy.
        let mut starts =
            (from..end).filter(|at| parse_header(&bytes[*at..], info).is_ok()).take(100);
        starts.find_map(|at| {
            let (frame, _) = decode_frame(&bytes[at..], info, &mut samples, &mut parts).ok()?;
            let counted = if frame.variable_blocksize { 1 } else { info.max_blocksize as u64 };
            Some((at, frame.number * counted))
        })
    });
    (place, target - sample)
}

/// The room that `decode_frame` wants for all samples of a frame, and for each channel.
pub fn flac_room(info: &StreamInfo) -> (Vec<i64>, Vec<Vec<i64>>) {
    let (size, channels) = (info.max_blocksize as usize, info.channels as usize);
    let parts = (0..channels).map(|_| Vec::with_capacity(size)).collect();
    (Vec::with_capacity(size * channels), parts)
}

/// Every page of an Ogg file tells up to which sample it reaches. The Vorbis decoder needs the
/// headers at the start, so this takes away what lies between them and the place. The sound is
/// up to 0.05 s late there, because the decoder has to get going.
pub fn vorbis(bytes: &mut Vec<u8>, target: u64) -> u64 {
    let Some(mut head) = ogg::first_page(bytes) else {
        return target;
    };
    let serial = head.serial;
    let reach = |page: &ogg::Page| {
        (page.serial == serial && page.granule != ogg::GRANULE_NONE).then_some(page.granule)
    };
    while let Some(page) = ogg::parse_page(bytes, head.end) {
        if reach(&page).is_some_and(|sample| sample > 0) {
            break;
        }
        head = page;
    }
    let (place, sample) = halve((head.end, 0), bytes.len(), target, |from, end| {
        (from..end).find_map(|at| {
            let page = ogg::parse_page(bytes, at)?;
            Some((page.end, reach(&page)?))
        })
    });
    bytes.drain(head.end..place);
    target - sample
}

/// Halves the part of a file that can hold the wanted sample until it is small. `next` gives the
/// first place in a part from which sound can be decoded, and the number of its first sample.
fn halve(
    mut place: (usize, u64),
    mut end: usize,
    target: u64,
    mut next: impl FnMut(usize, usize) -> Option<(usize, u64)>,
) -> (usize, u64) {
    while end.saturating_sub(place.0) > CLOSE {
        let middle = place.0 + (end - place.0) / 2;
        match next(middle, end) {
            Some(found) if found.1 <= target => place = found,
            _ => end = middle,
        }
    }
    place
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use makepad_audio_decode::flac::bits::write_utf8_uint;
    use makepad_audio_decode::flac::frame::{crc16, crc8};
    use makepad_audio_decode::flac::metadata::parse_metadata;

    /// MP3 frames of 417 and 208 bytes by turns. The first one describes the file, and says that
    /// the encoder has put 576 samples before the sound.
    fn mp3_file(frames: usize) -> Vec<u8> {
        let mut file = Vec::new();
        for number in 0..frames {
            let (kind, length) = [(0x90, 417), (0x50, 208)][number % 2];
            file.extend([0xff, 0xfb, kind, 0xc0]);
            file.resize(file.len() + length - 4, 0);
        }
        file[21..37].copy_from_slice(b"Xing\0\0\0\x01\0\0\x03\xe7LAME");
        file[54] = 0x24;
        file
    }

    fn mp3_jump(file: &[u8], target: u64) -> (usize, u64) {
        mp3(file, &Mp3Decoder::new(file).unwrap(), target)
    }

    #[test]
    fn an_mp3_is_decoded_from_a_second_before_the_sound() {
        let mut file = mp3_file(1000);
        let at = |sound: usize| (sound + 1) / 2 * 625 + (sound + 1) % 2 * 417;
        assert_eq!(mp3_jump(&file, 0), (at(0), 576));
        for target in [44_100, 500_000, 1_000_000] {
            let (place, before) = mp3_jump(&file, target);
            assert!((42_948..44_100).contains(&before), "{before}");
            assert_eq!((target + 576 - before) % 1152, 0);
            assert_eq!(place, at((target + 576 - before) as usize / 1152));
        }
        // Behind damage the decoder has to find its way itself.
        file[at(300)] = 0;
        assert_eq!(mp3_jump(&file, 1_000_000), (at(300), 1_000_576 - 300 * 1152));
    }

    #[test]
    fn a_jump_does_not_lead_out_of_a_file_that_is_cut_off() {
        let mut file = mp3_file(100);
        file.truncate(file.len() - 100);
        assert_eq!(mp3_jump(&file, u64::MAX).0, file.len());
    }

    /// One channel at 48 kHz, with 4096 samples in a frame. Every sample is its own number.
    pub fn flac_file(frames: u64, variable: bool) -> Vec<u8> {
        let mut file = b"fLaC\x80\0\0\x22\x10\0\x10\0\0\0\0\0\0\0\x0b\xb8\0\xf0".to_vec();
        file.extend((frames as u32 * 4096).to_be_bytes());
        file.extend([0; 16]);
        for number in 0..frames {
            let mut frame = vec![0xff, 0xf8 | variable as u8, 0xc0, 0x08];
            write_utf8_uint(&mut frame, if variable { number * 4096 } else { number });
            frame.push(crc8(&frame));
            frame.push(0x02);
            frame.extend((number * 4096..).take(4096).flat_map(|sample| (sample as u16).to_be_bytes()));
            frame.extend(crc16(&frame).to_be_bytes());
            file.extend(frame);
        }
        file
    }

    #[test]
    fn a_flac_is_decoded_from_a_frame_shortly_before_the_sound() {
        for variable in [false, true] {
            let file = flac_file(200, variable);
            let meta = parse_metadata(&file, 8).unwrap();
            let (mut samples, mut parts) = flac_room(&meta.info);
            for target in [0, 5_000, 300_000, 819_199, 9_000_000] {
                let (place, before) = flac(&file, &meta, target);
                decode_frame(&file[place..], &meta.info, &mut samples, &mut parts).unwrap();
                assert_eq!(samples[0] as u16, (target - before) as u16, "{target}");
                assert!(before < 40_000 || target > 819_200, "{target}: {before}");
            }
        }
    }

    fn page(granule: u64, body: &[u8]) -> Vec<u8> {
        let mut page = b"OggS\0\0".to_vec();
        page.extend(granule.to_le_bytes());
        page.extend([7, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        page.push(body.len().div_ceil(255) as u8);
        page.extend(body.chunks(255).map(|part| part.len() as u8));
        page.extend(body);
        let crc = page.iter().fold(0u32, |crc, byte| {
            (0..8).fold(crc ^ (*byte as u32) << 24, |crc, _| {
                (crc << 1) ^ if crc >> 31 == 1 { 0x04c1_1db7 } else { 0 }
            })
        });
        page[22..26].copy_from_slice(&crc.to_le_bytes());
        page
    }

    #[test]
    fn an_ogg_file_keeps_its_headers_and_what_comes_shortly_before_the_sound() {
        // The second header goes on from one page to the next.
        let headers =
            [page(0, b"first"), page(ogg::GRANULE_NONE, &[1; 510]), page(0, b"last")].concat();
        let mut file = headers.clone();
        for number in 1..=300 {
            let granule = if number % 7 == 0 { ogg::GRANULE_NONE } else { number * 1000 };
            file.extend(page(granule, &[number as u8; 4000]));
        }
        for target in [0, 900, 150_500, 299_999, 900_000] {
            let mut cut = file.clone();
            let before = vorbis(&mut cut, target);
            assert!(cut.starts_with(&headers));
            assert!(before < 20_000 || target > 300_000, "{target}: {before}");
            // The first page holds the sound behind the place.
            let next = ogg::parse_page(&cut, headers.len()).unwrap();
            assert_eq!(cut[next.body], ((target - before) / 1000 + 1) as u8, "{target}");
        }
    }
}
