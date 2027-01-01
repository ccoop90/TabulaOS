//! Two fingers on a map or a graph. Under X11, the shell's window only gets a mouse that follows the first
//! finger. While one of them is on screen, this listens to the touchscreen itself. It takes nothing
//! away from the window or from other programs, and it hears nothing once it is left.

use makepad_widgets::SignalToUI;
use std::ffi::{c_char, c_int, c_long, c_uint, c_ulong, c_void, CStr};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

type Display = c_void;
type Window = c_ulong;

/// As long as the longest event of Xlib.
#[repr(C)]
union Event {
    kind: c_int,
    cookie: Cookie,
    long: [c_long; 24],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Cookie {
    kind: c_int,
    serial: c_ulong,
    sent: c_int,
    display: *mut Display,
    extension: c_int,
    event: c_int,
    cookie: c_uint,
    data: *mut c_void,
}

#[repr(C)]
struct RawEvent {
    kind: c_int,
    serial: c_ulong,
    sent: c_int,
    display: *mut Display,
    extension: c_int,
    event: c_int,
    time: c_ulong,
    device: c_int,
    source: c_int,
    detail: c_int,
    flags: c_int,
    mask_length: c_int,
    mask: *const u8,
    values: *const f64,
    raw: *const f64,
}

#[repr(C)]
struct EventMask {
    device: c_int,
    length: c_int,
    mask: *const u8,
}

#[repr(C)]
struct DeviceInfo {
    device: c_int,
    name: *mut c_char,
    role: c_int,
    attachment: c_int,
    enabled: c_int,
    count: c_int,
    classes: *mut *mut Axis,
}

/// XIValuatorClassInfo. Other classes begin with the same two numbers.
#[repr(C)]
struct Axis {
    kind: c_int,
    source: c_int,
    number: c_int,
    label: c_ulong,
    least: f64,
    most: f64,
    value: f64,
    resolution: c_int,
    mode: c_int,
}

#[repr(C)]
struct Waiting {
    file: c_int,
    events: i16,
    found: i16,
}

#[link(name = "X11")]
extern "C" {
    fn XOpenDisplay(name: *const c_char) -> *mut Display;
    fn XCloseDisplay(display: *mut Display) -> c_int;
    fn XDefaultRootWindow(display: *mut Display) -> Window;
    fn XDefaultScreen(display: *mut Display) -> c_int;
    fn XDisplayWidth(display: *mut Display, screen: c_int) -> c_int;
    fn XDisplayHeight(display: *mut Display, screen: c_int) -> c_int;
    fn XConnectionNumber(display: *mut Display) -> c_int;
    fn XFlush(display: *mut Display) -> c_int;
    fn XPending(display: *mut Display) -> c_int;
    fn XNextEvent(display: *mut Display, event: *mut Event) -> c_int;
    fn XGetEventData(display: *mut Display, cookie: *mut Cookie) -> c_int;
    fn XFreeEventData(display: *mut Display, cookie: *mut Cookie);
    fn XQueryExtension(
        display: *mut Display, name: *const c_char, major: *mut c_int, event: *mut c_int, error: *mut c_int,
    ) -> c_int;
}

extern "C" {
    fn dlopen(name: *const c_char, flags: c_int) -> *mut c_void;
    fn dlsym(library: *mut c_void, name: *const c_char) -> *mut c_void;
    fn poll(files: *mut Waiting, count: c_ulong, milliseconds: c_int) -> c_int;
}

type QueryVersion = unsafe extern "C" fn(*mut Display, *mut c_int, *mut c_int) -> c_int;
type SelectEvents = unsafe extern "C" fn(*mut Display, Window, *const EventMask, c_int) -> c_int;
type QueryDevice = unsafe extern "C" fn(*mut Display, c_int, *mut c_int) -> *mut DeviceInfo;
type FreeDevice = unsafe extern "C" fn(*mut DeviceInfo);

const GENERIC: c_int = 35;
const EVERY_POINTER: c_int = 1;
const AXIS: c_int = 2;
const RAW_BEGIN: c_int = 22;
const RAW_UPDATE: c_int = 23;
const RAW_END: c_int = 24;
const READABLE: i16 = 1;

/// Where the fingers are, in pixels of the screen, in the order in which they came.
type Fingers = Arc<Mutex<Vec<(c_int, (f64, f64))>>>;

/// Listens as long as it exists.
pub struct Listener {
    fingers: Fingers,
    ended: Arc<AtomicBool>,
}

impl Listener {
    pub fn start() -> Option<Self> {
        let listener = Self { fingers: Arc::default(), ended: Arc::default() };
        let (fingers, ended) = (listener.fingers.clone(), listener.ended.clone());
        let begun = std::thread::Builder::new().name("two-fingers".to_string()).spawn(move || listen(&fingers, &ended));
        begun.is_ok().then_some(listener)
    }

    pub fn fingers(&self) -> Vec<(f64, f64)> {
        self.fingers.lock().unwrap_or_else(|lock| lock.into_inner()).iter().map(|(_, at)| *at).collect()
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.ended.store(true, Ordering::Relaxed);
    }
}

/// # Safety
/// `T` has to be the type of the function.
unsafe fn function<T: Copy>(name: &CStr) -> Option<T> {
    const { assert!(size_of::<T>() == size_of::<*mut c_void>()) };
    const NOW: c_int = 2;
    let found = unsafe {
        let library = dlopen(c"libXi.so.6".as_ptr(), NOW);
        if library.is_null() { null_mut() } else { dlsym(library, name.as_ptr()) }
    };
    (!found.is_null()).then(|| unsafe { std::mem::transmute_copy(&found) })
}

/// The two numbers of a place, if the event has them: a finger may move along one axis only.
///
/// # Safety
/// `event` has to be a raw touch event of XInput.
unsafe fn place(event: &RawEvent) -> [Option<f64>; 2] {
    let mut next = event.raw;
    [0, 1].map(|axis| unsafe {
        let there = event.mask_length > 0 && *event.mask & 1 << axis != 0;
        there.then(|| {
            let value = *next;
            next = next.add(1);
            value
        })
    })
}

fn listen(fingers: &Fingers, ended: &AtomicBool) {
    // SAFETY: the functions are declared as in the headers of Xlib and XInput, every pointer is to
    // something that lives during the call, and only this thread uses the connection.
    unsafe {
        let display = XOpenDisplay(null());
        if display.is_null() {
            return;
        }
        follow(display, fingers, ended);
        XCloseDisplay(display);
    }
}

/// # Safety
/// `display` has to be a connection that only this thread uses.
unsafe fn follow(display: *mut Display, fingers: &Fingers, ended: &AtomicBool) -> Option<()> {
    unsafe {
        let (mut touches, mut first, mut error) = (0, 0, 0);
        if XQueryExtension(display, c"XInputExtension".as_ptr(), &mut touches, &mut first, &mut error) == 0 {
            return None;
        }
        let query: QueryVersion = function(c"XIQueryVersion")?;
        let select: SelectEvents = function(c"XISelectEvents")?;
        let query_device: QueryDevice = function(c"XIQueryDevice")?;
        let free_device: FreeDevice = function(c"XIFreeDeviceInfo")?;
        let (mut major, mut minor) = (2, 2);
        if query(display, &mut major, &mut minor) != 0 || (major, minor) < (2, 2) {
            return None;
        }
        let mut mask = [0u8; 4];
        for event in [RAW_BEGIN, RAW_UPDATE, RAW_END] {
            mask[event as usize / 8] |= 1 << (event % 8);
        }
        select(display, XDefaultRootWindow(display), &EventMask { device: EVERY_POINTER, length: 4, mask: mask.as_ptr() }, 1);
        XFlush(display);
        let screen = XDefaultScreen(display);
        let size = [f64::from(XDisplayWidth(display, screen)), f64::from(XDisplayHeight(display, screen))];
        // The touchscreen that was used last, and where its axes begin and end.
        let mut device: Option<(c_int, [(f64, f64); 2])> = None;
        while !ended.load(Ordering::Relaxed) {
            if XPending(display) == 0 {
                let mut waiting = Waiting { file: XConnectionNumber(display), events: READABLE, found: 0 };
                poll(&mut waiting, 1, 250);
                if waiting.found & !READABLE != 0 {
                    return None;
                }
                continue;
            }
            let mut event = Event { long: [0; 24] };
            XNextEvent(display, &mut event);
            if event.kind != GENERIC || event.cookie.extension != touches || XGetEventData(display, &mut event.cookie) == 0 {
                continue;
            }
            let (kind, raw) = (event.cookie.event, &*event.cookie.data.cast::<RawEvent>());
            let (finger, source, at) = (raw.detail, raw.source, place(raw));
            XFreeEventData(display, &mut event.cookie);
            if device.is_none_or(|(known, _)| known != source) {
                let mut axes = [(0.0, 0.0); 2];
                let mut count = 0;
                let info = query_device(display, source, &mut count);
                if info.is_null() {
                    continue;
                }
                for class in 0..(*info).count as usize {
                    let axis = *(*info).classes.add(class);
                    if (*axis).kind == AXIS && (0..2).contains(&(*axis).number) {
                        axes[(*axis).number as usize] = ((*axis).least, (*axis).most);
                    }
                }
                free_device(info);
                device = Some((source, axes));
            }
            let Some((_, axes)) = device.filter(|(_, axes)| axes.iter().all(|(least, most)| most > least)) else {
                continue;
            };
            let pixel = |axis: usize| at[axis].map(|value| (value - axes[axis].0) / (axes[axis].1 - axes[axis].0) * size[axis]);
            let mut fingers = fingers.lock().unwrap_or_else(|lock| lock.into_inner());
            let known = fingers.iter().position(|(known, _)| *known == finger);
            match (kind, known) {
                (RAW_END, Some(place)) => {
                    fingers.remove(place);
                }
                (RAW_BEGIN, None) => fingers.push((finger, (pixel(0).unwrap_or(0.0), pixel(1).unwrap_or(0.0)))),
                (_, Some(place)) => {
                    let at = &mut fingers[place].1;
                    *at = (pixel(0).unwrap_or(at.0), pixel(1).unwrap_or(at.1));
                }
                _ => {}
            }
            let several = fingers.len() > 1 || kind == RAW_END;
            drop(fingers);
            // One finger is the mouse's business.
            if several && XPending(display) == 0 {
                SignalToUI::set_ui_signal();
            }
        }
        Some(())
    }
}

const _: () = assert!(size_of::<Event>() == 24 * size_of::<c_long>());

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_finger_may_move_along_one_axis() {
        let of = |mask: u8, raw: &[f64]| {
            let mask = [mask];
            // SAFETY: only the mask and the numbers are read.
            unsafe {
                let mut event: RawEvent = std::mem::zeroed();
                (event.mask_length, event.mask, event.raw) = (1, mask.as_ptr(), raw.as_ptr());
                place(&event)
            }
        };
        assert_eq!(of(0b11, &[5.0, 7.0]), [Some(5.0), Some(7.0)]);
        assert_eq!(of(0b10, &[7.0]), [None, Some(7.0)]);
        assert_eq!(of(0b100, &[7.0]), [None, None]);
    }
}
