//! The short tick under the finger, from the phone's vibration motor.
//!
//! The driver (`qcom-hv-haptics`) ignores the request to stop an effect, and ends a constant one
//! only if it is played at once after it was loaded. So each tick is one of the patterns of the
//! phone, which ends by itself, and is removed afterwards, which switches the motor off in any case.

use std::ffi::{c_int, c_ulong};
use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::os::fd::AsRawFd;
use std::sync::mpsc::{sync_channel, Receiver, SyncSender};
use std::time::Duration;

extern "C" {
    fn ioctl(file: c_int, request: c_ulong, ...) -> c_int;
}

/// The kernel's `struct ff_effect` with a periodic effect.
#[repr(C)]
struct Effect {
    kind: u16,
    id: i16,
    direction: u16,
    trigger: [u16; 2],
    length: u16,
    delay: u16,
    wave: Wave,
}

#[repr(C)]
struct Wave {
    form: u16,
    period: u16,
    strength: i16,
    offset: i16,
    phase: u16,
    envelope: [u16; 4],
    /// The size of `pattern` in bytes.
    size: u32,
    pattern: *mut i16,
}

/// The kernel's `struct input_event`.
#[repr(C)]
struct Event {
    time: [i64; 2],
    kind: u16,
    code: u16,
    value: i32,
}

const UPLOAD: c_ulong = 0x4030_4580;
const REMOVE: c_ulong = 0x4004_4581;
const PERIODIC: u16 = 0x51;
const CUSTOM: u16 = 0x5d;
const FORCE: u16 = 0x15;
/// The driver's "light tick" of 13 milliseconds. The highest bit marks these short patterns.
const TICK: i16 = 0x8007_u16 as i16;
const STRENGTH: i16 = 0x5fff;
/// The tick is over by then.
const OVER: Duration = Duration::from_millis(30);

/// What ticks.
trait Ticker {
    fn start(&mut self) -> io::Result<()>;
    fn stop(&mut self) -> io::Result<()>;
}

struct Device {
    file: File,
    effect: Option<i16>,
}

impl Ticker for Device {
    fn start(&mut self) -> io::Result<()> {
        // The driver writes the length behind the number of the pattern.
        let mut pattern = [TICK, 0, 0];
        let mut effect = Effect {
            kind: PERIODIC, id: -1, direction: 0, trigger: [0; 2], length: 0, delay: 0,
            wave: Wave {
                form: CUSTOM, period: 0, strength: STRENGTH, offset: 0, phase: 0, envelope: [0; 4],
                size: size_of_val(&pattern) as u32, pattern: pattern.as_mut_ptr(),
            },
        };
        // SAFETY: the kernel reads and fills in the effect, which has the size in the request, and
        // the pattern, which outlives the call.
        if unsafe { ioctl(self.file.as_raw_fd(), UPLOAD, &raw mut effect) } < 0 {
            return Err(io::Error::last_os_error());
        }
        self.effect = Some(effect.id);
        let event = Event { time: [0; 2], kind: FORCE, code: effect.id as u16, value: 1 };
        // SAFETY: the event has no gaps between its fields.
        let bytes = unsafe { std::slice::from_raw_parts((&raw const event).cast::<u8>(), size_of::<Event>()) };
        self.file.write_all(bytes)
    }

    fn stop(&mut self) -> io::Result<()> {
        let Some(effect) = self.effect else { return Ok(()) };
        // SAFETY: the request takes a number.
        if unsafe { ioctl(self.file.as_raw_fd(), REMOVE, c_int::from(effect)) } < 0 {
            return Err(io::Error::last_os_error());
        }
        self.effect = None;
        Ok(())
    }
}

/// Ticks when asked, and switches off after each tick, also after one that failed. If that is not
/// possible it gives the motor up, and the kernel switches off what a closed file has left.
fn run(mut motor: impl Ticker, asked: Receiver<()>) {
    while asked.recv().is_ok() {
        let started = motor.start();
        std::thread::sleep(OVER);
        if let Err(error) = motor.stop() {
            return eprintln!("Tabula Keyboard: no more vibration: {error}");
        }
        if let Err(error) = started {
            eprintln!("Tabula Keyboard: no vibration: {error}");
        }
    }
}

pub struct Motor {
    ask: SyncSender<()>,
}

impl Motor {
    /// The motor, if the phone has one that this user may use.
    pub fn open() -> Option<Self> {
        let inputs = std::fs::read_dir("/sys/class/input").ok()?;
        let name = inputs.flatten().find_map(|input| {
            let name = std::fs::read_to_string(input.path().join("device/name")).ok()?;
            let device = input.file_name().into_string().ok()?;
            (device.starts_with("event") && name.to_lowercase().contains("haptics")).then_some(device)
        })?;
        let file = OpenOptions::new().read(true).write(true).open(format!("/dev/input/{name}")).ok()?;
        Self::with(Device { file, effect: None })
    }

    fn with(motor: impl Ticker + Send + 'static) -> Option<Self> {
        let (ask, asked) = sync_channel(1);
        std::thread::Builder::new().name("vibration".to_string()).spawn(move || run(motor, asked)).ok()?;
        Some(Self { ask })
    }

    /// Never waits. Without a tick the keyboard works as well.
    pub fn knock(&self) {
        let _ = self.ask.try_send(());
    }
}

const _: () = assert!(size_of::<Effect>() == 48 && size_of::<Event>() == 24);

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    /// Notes what it was told, and fails from a start or a stop on.
    struct Fake(Arc<Mutex<Vec<&'static str>>>, &'static str);

    impl Fake {
        fn note(&self, what: &'static str) -> io::Result<()> {
            self.0.lock().unwrap().push(what);
            if what == self.1 { Err(io::Error::other("broken")) } else { Ok(()) }
        }
    }

    impl Ticker for Fake {
        fn start(&mut self) -> io::Result<()> {
            self.note("start")
        }
        fn stop(&mut self) -> io::Result<()> {
            self.note("stop")
        }
    }

    fn ticks(fails: &'static str) -> Vec<&'static str> {
        let notes = Arc::new(Mutex::new(Vec::new()));
        let motor = Motor::with(Fake(notes.clone(), fails)).unwrap();
        for _ in 0..3 {
            for _ in 0..50 {
                motor.knock();
            }
            std::thread::sleep(OVER * 4);
        }
        let notes = notes.lock().unwrap().clone();
        notes
    }

    #[test]
    fn every_tick_is_switched_off() {
        for fails in ["", "start"] {
            let told = ticks(fails);
            // Each time one tick, and at most one more that waited for its end.
            assert!((6..=12).contains(&told.len()), "{told:?}");
            assert!(told.chunks(2).all(|tick| tick == ["start", "stop"]), "{told:?}");
        }
        assert_eq!(ticks("stop"), ["start", "stop"]);
    }
}
