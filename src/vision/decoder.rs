//! Turns picture files into pixels, each in a process of its own. A file that is damaged, or made
//! to do harm, can end that process or run into its limits, but not the shell.
//!
//! The process is the shell's own program, started with [`OPTION`], a size and the file. It answers
//! with one JSON object on a line, followed by the pixels.

use makepad_widgets::image_cache::{decode_image_from_data, ImageBuffer};
use makepad_widgets::TextureAnimation;
use serde_json::{json, Value};
use std::ffi::OsString;
use std::fs;
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// What tells the shell's program to decode one picture and do nothing else.
pub const OPTION: &str = "--decode-picture";

/// The shorter side of a still, which is a little more than a tile has on the phone.
const STILL_SIZE: f64 = 512.0;
/// Larger pictures are halved. 24 megapixels take 96 MB.
const MAX_PIXELS: usize = 24_000_000;
pub const MAX_SIDE: usize = 8192;
/// The most that all the pictures of an animation may have together. A larger one stands still.
const MAX_SHEET_PIXELS: usize = 64 * 1024 * 1024;
const MAX_SHEET_SIDE: usize = 16384;
/// How many pixels are handed over at a time.
const PORTION: usize = 16 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Size {
    /// As large as the screen can make use of.
    Whole,
    Still,
}

const SIZES: [(&str, Size); 2] = [("whole", Size::Whole), ("still", Size::Still)];

pub struct Decoded {
    pub image: ImageBuffer,
    /// The picture's own size, which may be larger than what was decoded.
    pub width: usize,
    pub height: usize,
}

/// Has a process of its own decode a picture.
pub fn decode(path: &Path, size: Size) -> Result<Decoded, String> {
    // On Linux, this is also right after an update has replaced the file.
    let program = if cfg!(target_os = "linux") {
        PathBuf::from("/proc/self/exe")
    } else {
        std::env::current_exe().map_err(|error| format!("The decoder is not known: {error}"))?
    };
    let name = SIZES.iter().find(|(_, known)| *known == size).map_or("", |(name, _)| name);
    ask(Command::new(program).arg(OPTION).arg(name).arg(path).env_clear())
}

fn ask(command: &mut Command) -> Result<Decoded, String> {
    let mut process = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|error| format!("The decoder cannot start: {error}"))?;
    let answer = match process.stdout.take() {
        Some(output) => read_answer(&mut BufReader::new(output)),
        None => Err(io::ErrorKind::BrokenPipe.into()),
    };
    if answer.is_err() {
        // It has ended already, or nothing that it may still say is of use.
        let _ = process.kill();
    }
    let end = process.wait().map_or_else(|error| error.to_string(), |status| status.to_string());
    answer.unwrap_or_else(|error| Err(format!("The decoder gave up ({end}): {error}")))
}

/// What the process with [`OPTION`] does.
pub fn answer(mut arguments: impl Iterator<Item = OsString>) -> io::Result<()> {
    #[cfg(target_os = "linux")]
    limit_this_process();
    let name = arguments.next().unwrap_or_default();
    let size = SIZES.iter().find(|(known, _)| name == *known).map(|(_, size)| *size);
    let decoded = match (size, arguments.next()) {
        (Some(size), Some(path)) => decode_here(Path::new(&path), size),
        _ => Err("The decoder needs a size and a file.".to_string()),
    };
    write_answer(&mut io::stdout().lock(), &decoded)
}

/// Keeps a picture from taking all of the memory, or from being decoded forever.
#[cfg(target_os = "linux")]
fn limit_this_process() {
    use std::ffi::{c_int, c_ulong};
    #[repr(C)]
    struct Limit {
        now: c_ulong,
        most: c_ulong,
    }
    extern "C" {
        fn setrlimit(what: c_int, limit: *const Limit) -> c_int;
    }
    // RLIMIT_CPU in seconds, RLIMIT_DATA in bytes and RLIMIT_CORE. A photo with 200 megapixels, the
    // largest that phones take, needs 1.5 GB.
    for (what, most) in [(0, 30), (2, 2 << 30), (4, 0)] {
        // SAFETY: the C library only reads the structure, which has the layout that it expects.
        // This only fails where there is a stricter limit already.
        unsafe { setrlimit(what, &Limit { now: most, most }) };
    }
    // If the memory runs out all the same, this is what the system shall end first.
    let _ = fs::write("/proc/self/oom_score_adj", "1000");
}

/// Decodes a file in this process, which is only right for one that Vision has written.
pub fn decode_file(path: &Path) -> Result<ImageBuffer, String> {
    let data = fs::read(path).map_err(|error| error.to_string())?;
    // Some decoders panic when a file is damaged.
    std::panic::catch_unwind(|| decode_image_from_data(&data))
        .map_err(|_| "The picture is damaged.".to_string())?
        .map_err(|error| error.to_string())
}

pub fn decode_here(path: &Path, size: Size) -> Result<Decoded, String> {
    let mut image = decode_file(path)?;
    let (width, height) = match &image.animation {
        Some(animation) => (animation.width, animation.height),
        None => (image.width, image.height),
    };
    let too_large = image.width * image.height > MAX_SHEET_PIXELS || image.width.max(image.height) > MAX_SHEET_SIDE;
    if size == Size::Still || too_large {
        image = first_picture(image);
    }
    if image.animation.is_none() {
        image = match size {
            Size::Whole => {
                halve_while(image, |width, height| width * height > MAX_PIXELS || width.max(height) > MAX_SIDE)
            }
            Size::Still => {
                // Halving is quick, and only the last step has to be exact.
                let image = halve_while(image, |width, height| still_scale(width, height) <= 0.5);
                let scale = still_scale(image.width, image.height);
                shrink(image, scale)
            }
        };
    }
    Ok(Decoded { image, width, height })
}

fn write_answer(output: &mut impl Write, answer: &Result<Decoded, String>) -> io::Result<()> {
    let Decoded { image, width, height } = match answer {
        Ok(decoded) => decoded,
        Err(error) => return writeln!(output, "{}", json!({ "error": error })),
    };
    let animation = image.animation.as_ref().map(|animation| {
        json!({
            "width": animation.width, "height": animation.height,
            "frames": animation.num_frames, "delays": animation.frame_delays,
        })
    });
    let head = json!({
        "width": image.width, "height": image.height, "own_width": width, "own_height": height,
        "animation": animation,
    });
    writeln!(output, "{head}")?;
    let mut bytes = Vec::with_capacity(PORTION * 4);
    for pixels in image.data.chunks(PORTION) {
        bytes.clear();
        bytes.extend(pixels.iter().flat_map(|pixel| pixel.to_le_bytes()));
        output.write_all(&bytes)?;
    }
    output.flush()
}

/// The outer error is one of the connection, the inner one is about the picture.
fn read_answer(input: &mut impl BufRead) -> io::Result<Result<Decoded, String>> {
    let mut head = String::new();
    input.read_line(&mut head)?;
    if head.is_empty() {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    let head: Value = serde_json::from_str(&head)?;
    if let Some(error) = head["error"].as_str() {
        return Ok(Err(error.to_string()));
    }
    let number = |value: &Value| {
        let number = value.as_u64().and_then(|number| usize::try_from(number).ok());
        number.ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "a number is missing"))
    };
    let mut image = ImageBuffer::default();
    (image.width, image.height) = (number(&head["width"])?, number(&head["height"])?);
    let pixels = image.width.checked_mul(image.height).filter(|pixels| *pixels <= MAX_SHEET_PIXELS);
    let pixels = pixels.ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "too many pixels"))?;
    let animation = &head["animation"];
    if !animation.is_null() {
        let delays = animation["delays"].as_array().into_iter().flatten().filter_map(Value::as_f64);
        image.animation = Some(TextureAnimation {
            width: number(&animation["width"])?,
            height: number(&animation["height"])?,
            num_frames: number(&animation["frames"])?,
            frame_delays: delays.collect(),
        });
    }
    image.data = vec![0; pixels];
    let mut bytes = vec![0; PORTION * 4];
    for pixels in image.data.chunks_mut(PORTION) {
        let bytes = &mut bytes[..pixels.len() * 4];
        input.read_exact(bytes)?;
        for (pixel, bytes) in pixels.iter_mut().zip(bytes.chunks_exact(4)) {
            *pixel = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
        }
    }
    Ok(Ok(Decoded { image, width: number(&head["own_width"])?, height: number(&head["own_height"])? }))
}

/// The first picture of an animation, which stands at the top left of all of them.
fn first_picture(image: ImageBuffer) -> ImageBuffer {
    let Some(animation) = &image.animation else {
        return image;
    };
    let mut first = ImageBuffer::default();
    first.width = animation.width;
    first.height = animation.height;
    first.data = image
        .data
        .chunks(image.width)
        .take(animation.height)
        .flat_map(|line| line[..animation.width].iter().copied())
        .collect();
    first
}

fn halve_while(mut image: ImageBuffer, too_large: impl Fn(usize, usize) -> bool) -> ImageBuffer {
    while image.width > 1 && image.height > 1 && too_large(image.width, image.height) {
        let (width, height) = (image.width / 2, image.height / 2);
        let mut data = Vec::with_capacity(width * height);
        for y in 0..height {
            let upper = &image.data[y * 2 * image.width..][..width * 2];
            let lower = &image.data[(y * 2 + 1) * image.width..][..width * 2];
            for (upper, lower) in upper.chunks_exact(2).zip(lower.chunks_exact(2)) {
                data.push(average([upper[0], upper[1], lower[0], lower[1]]));
            }
        }
        let mut half = ImageBuffer::default();
        half.width = width;
        half.height = height;
        half.data = data;
        image = half;
    }
    image
}

/// How much smaller than a picture its still is.
fn still_scale(width: usize, height: usize) -> f64 {
    let (width, height) = (width as f64, height as f64);
    (STILL_SIZE / width.min(height))
        // A long, thin picture would still be large, and the grid shows only its middle.
        .min((STILL_SIZE * STILL_SIZE * 4.0 / (width * height)).sqrt())
        .min(MAX_SIDE as f64 / width.max(height))
        .min(1.0)
}

/// Makes a picture smaller. Every new pixel is the mean of the area that it covers.
fn shrink(image: ImageBuffer, scale: f64) -> ImageBuffer {
    let side = |length: usize| ((length as f64 * scale).round() as usize).clamp(1, length);
    let (width, height) = (side(image.width), side(image.height));
    if (width, height) == (image.width, image.height) {
        return image;
    }
    // The old pixels under a new one, along one side, and their shares of it.
    let covered = |at: usize, from: usize, to: usize| {
        let (start, end) = (at * from, (at + 1) * from);
        (start / to..end.div_ceil(to)).map(move |old| {
            (old, (end.min((old + 1) * to) - start.max(old * to)) as f32 / from as f32)
        })
    };
    let columns: Vec<Vec<_>> = (0..width).map(|x| covered(x, image.width, width).collect()).collect();
    let mut small = ImageBuffer::default();
    small.width = width;
    small.height = height;
    small.data.reserve_exact(width * height);
    let mut sums = vec![[0.0f32; 4]; width];
    for y in 0..height {
        sums.fill([0.5; 4]);
        for (line, down) in covered(y, image.height, height) {
            let line = &image.data[line * image.width..][..image.width];
            for (sums, column) in sums.iter_mut().zip(&columns) {
                for (old, across) in column {
                    for (sum, byte) in sums.iter_mut().zip(line[*old].to_le_bytes()) {
                        *sum += f32::from(byte) * down * across;
                    }
                }
            }
        }
        small.data.extend(sums.iter().map(|sums| u32::from_le_bytes(sums.map(|sum| sum as u8))));
    }
    small
}

/// The mean of four pixels, two of their bytes at a time.
fn average(pixels: [u32; 4]) -> u32 {
    let sum = |shift: u32| pixels.iter().map(|pixel| pixel >> shift & 0x00ff00ff).sum::<u32>();
    let half = |sum: u32| ((sum + 0x00020002) >> 2) & 0x00ff00ff;
    half(sum(0)) | half(sum(8)) << 8
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub fn picture(width: usize, height: usize, pixel: u32) -> ImageBuffer {
        let mut image = ImageBuffer::default();
        image.width = width;
        image.height = height;
        image.data = vec![pixel; width * height];
        image
    }

    fn handed_over(answer: Result<Decoded, String>) -> Result<Decoded, String> {
        let mut bytes = Vec::new();
        write_answer(&mut bytes, &answer).unwrap();
        read_answer(&mut &bytes[..]).unwrap()
    }

    #[test]
    fn pictures_and_errors_are_handed_over_whole() {
        // More than one portion, and not a whole number of them.
        let mut image = picture(150, 131, 0);
        image.data = (0..150 * 131u32).map(|number| number.wrapping_mul(0x01020304)).collect();
        image.animation =
            Some(TextureAnimation { width: 75, height: 131, num_frames: 2, frame_delays: vec![0.1, 0.25] });
        let sent = image.data.clone();
        let decoded = handed_over(Ok(Decoded { image, width: 4000, height: 3000 })).ok().unwrap();
        assert_eq!((decoded.width, decoded.height), (4000, 3000));
        assert_eq!((decoded.image.width, decoded.image.height), (150, 131));
        assert_eq!(decoded.image.data, sent);
        let animation = decoded.image.animation.unwrap();
        assert_eq!((animation.width, animation.height, animation.num_frames), (75, 131, 2));
        assert_eq!(animation.frame_delays, [0.1, 0.25]);
        assert_eq!(handed_over(Err("no \"picture\"\n".to_string())).err().unwrap(), "no \"picture\"\n");
    }

    #[test]
    #[cfg(unix)]
    fn a_decoder_that_ends_early_or_talks_nonsense_is_an_error() {
        let head = r#"{"width":2,"height":1,"own_width":2,"own_height":1,"animation":null}"#;
        for (script, reason) in [
            ("kill -9 $$".to_string(), "signal: 9"),
            (format!("echo '{head}'; printf abcd; kill -9 $$"), "signal: 9"),
            ("echo nonsense; exec sleep 60".to_string(), "expected"),
            (format!("echo '{}'; exec sleep 60", head.replace(":2,", ":99999999999,")), "too many pixels"),
        ] {
            let error = ask(Command::new("/bin/sh").arg("-c").arg(&script)).err().unwrap();
            assert!(error.contains(reason), "{script}: {error}");
        }
        let decoded = ask(Command::new("/bin/sh").arg("-c").arg(format!("echo '{head}'; printf abcdefgh")));
        assert_eq!(decoded.ok().unwrap().image.data, [0x64636261, 0x68676665]);
    }

    #[test]
    fn pixels_are_averaged_without_running_into_each_other() {
        assert_eq!(average([0xffffffff; 4]), 0xffffffff);
        assert_eq!(average([0xff00ff00, 0xff000000, 0xff00ff00, 0xff000000]), 0xff008000);
        assert_eq!(average([0xff0000ff, 0xffff0000, 0xff0000ff, 0xffff0000]), 0xff800080);
    }

    #[test]
    fn large_pictures_are_halved_until_they_fit() {
        let image = halve_while(picture(1001, 601, 0xff123456), |width, _| width > 300);
        assert_eq!((image.width, image.height), (250, 150));
        assert_eq!(image.data, vec![0xff123456; 250 * 150]);
    }

    #[test]
    fn stills_have_one_size_whatever_the_picture_has() {
        let size = |width: usize, height: usize| {
            let scale = still_scale(width, height);
            [width, height].map(|side| (side as f64 * scale).round() as usize)
        };
        assert_eq!(size(4000, 3000), [683, 512]);
        assert_eq!(size(1440, 3168), [512, 1126]);
        assert_eq!(size(300, 200), [300, 200]);
        assert_eq!(size(1000, 16000), [256, 4096]);
        assert_eq!(size(10, 90000), [1, MAX_SIDE]);
    }

    #[test]
    fn a_smaller_picture_has_the_means_of_the_larger_one() {
        let mut image = picture(3, 2, 0xff000000);
        image.data = vec![0xff000000, 0xff0000ff, 0xffff0000, 0xff000000, 0xff0000ff, 0xffff0000];
        let small = shrink(image, 0.6);
        assert_eq!((small.width, small.height), (2, 1));
        // The middle column belongs to both new pixels, half as much as their own.
        assert_eq!(small.data, [0xff000055, 0xffaa0055]);
        let image = shrink(picture(997, 613, 0xffffffff), 0.7);
        assert_eq!((image.width, image.height), (698, 429));
        assert!(image.data.iter().all(|pixel| *pixel == 0xffffffff));
    }
}
