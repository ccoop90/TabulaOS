//! The window of the keyboard under X11: fingers come in, and keys go out to the app that has
//! the cursor. The window never takes the cursor itself.

use super::paint::Part;
use super::typist::{Out, Press};
use std::collections::{HashMap, VecDeque};
use std::ffi::{c_char, c_int, c_long, c_short, c_uint, c_ulong, c_void, CStr};
use std::ptr::{null, null_mut};

/// By this name the prompt for the keyring finds the window and puts it under itself.
pub const NAME: &CStr = c"Tabula Keyboard";
const SHELL: &str = "mobile-os-shell";

type Display = c_void;
type Window = c_ulong;

#[repr(C)]
struct Attributes {
    background_pixmap: c_ulong,
    background_pixel: c_ulong,
    border_pixmap: c_ulong,
    border_pixel: c_ulong,
    bit_gravity: c_int,
    win_gravity: c_int,
    backing_store: c_int,
    backing_planes: c_ulong,
    backing_pixel: c_ulong,
    save_under: c_int,
    event_mask: c_long,
    do_not_propagate_mask: c_long,
    override_redirect: c_int,
    colormap: c_ulong,
    cursor: c_ulong,
}

#[repr(C)]
struct ClassHint {
    name: *mut c_char,
    class: *mut c_char,
}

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

/// The beginnings of XIDeviceEvent and XIRawEvent.
#[repr(C)]
struct DeviceEvent {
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
    root: Window,
    window: Window,
    child: Window,
    root_x: f64,
    root_y: f64,
    x: f64,
    y: f64,
    flags: c_int,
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
}

#[repr(C)]
struct EventMask {
    device: c_int,
    length: c_int,
    mask: *const u8,
}

#[link(name = "X11")]
extern "C" {
    fn XOpenDisplay(name: *const c_char) -> *mut Display;
    fn XDefaultRootWindow(display: *mut Display) -> Window;
    fn XDefaultScreen(display: *mut Display) -> c_int;
    fn XDefaultVisual(display: *mut Display, screen: c_int) -> *mut c_void;
    fn XDefaultDepth(display: *mut Display, screen: c_int) -> c_int;
    fn XDefaultGC(display: *mut Display, screen: c_int) -> *mut c_void;
    fn XConnectionNumber(display: *mut Display) -> c_int;
    fn XCreateWindow(
        display: *mut Display, parent: Window, x: c_int, y: c_int, width: c_uint, height: c_uint, border: c_uint,
        depth: c_int, class: c_uint, visual: *mut c_void, mask: c_ulong, attributes: *mut Attributes,
    ) -> Window;
    fn XStoreName(display: *mut Display, window: Window, name: *const c_char) -> c_int;
    fn XSetClassHint(display: *mut Display, window: Window, hint: *mut ClassHint) -> c_int;
    fn XGetClassHint(display: *mut Display, window: Window, hint: *mut ClassHint) -> c_int;
    fn XMapRaised(display: *mut Display, window: Window) -> c_int;
    fn XUnmapWindow(display: *mut Display, window: Window) -> c_int;
    fn XMoveResizeWindow(display: *mut Display, window: Window, x: c_int, y: c_int, width: c_uint, height: c_uint) -> c_int;
    fn XTranslateCoordinates(
        display: *mut Display, from: Window, to: Window, x: c_int, y: c_int, to_x: *mut c_int, to_y: *mut c_int,
        child: *mut Window,
    ) -> c_int;
    fn XQueryTree(
        display: *mut Display, window: Window, root: *mut Window, parent: *mut Window, children: *mut *mut Window,
        count: *mut c_uint,
    ) -> c_int;
    fn XCreateImage(
        display: *mut Display, visual: *mut c_void, depth: c_uint, format: c_int, offset: c_int, data: *mut c_char,
        width: c_uint, height: c_uint, pad: c_int, line: c_int,
    ) -> *mut c_void;
    fn XPutImage(
        display: *mut Display, window: Window, gc: *mut c_void, image: *mut c_void, from_x: c_int, from_y: c_int,
        x: c_int, y: c_int, width: c_uint, height: c_uint,
    ) -> c_int;
    fn XFree(data: *mut c_void) -> c_int;
    fn XFlush(display: *mut Display) -> c_int;
    fn XSync(display: *mut Display, discard: c_int) -> c_int;
    fn XPending(display: *mut Display) -> c_int;
    fn XNextEvent(display: *mut Display, event: *mut Event) -> c_int;
    fn XGetEventData(display: *mut Display, cookie: *mut Cookie) -> c_int;
    fn XFreeEventData(display: *mut Display, cookie: *mut Cookie);
    fn XQueryExtension(
        display: *mut Display, name: *const c_char, major: *mut c_int, event: *mut c_int, error: *mut c_int,
    ) -> c_int;
    fn XDisplayKeycodes(display: *mut Display, least: *mut c_int, most: *mut c_int) -> c_int;
    fn XGetKeyboardMapping(display: *mut Display, first: u8, count: c_int, each: *mut c_int) -> *mut c_ulong;
    fn XChangeKeyboardMapping(display: *mut Display, first: c_int, each: c_int, symbols: *const c_ulong, count: c_int) -> c_int;
    fn XRefreshKeyboardMapping(event: *mut Event) -> c_int;
    fn XSetErrorHandler(handler: extern "C" fn(*mut Display, *mut c_void) -> c_int) -> *mut c_void;
}

extern "C" {
    fn dlopen(name: *const c_char, flags: c_int) -> *mut c_void;
    fn dlsym(library: *mut c_void, name: *const c_char) -> *mut c_void;
}

type QueryVersion = unsafe extern "C" fn(*mut Display, *mut c_int, *mut c_int) -> c_int;
type SelectEvents = unsafe extern "C" fn(*mut Display, Window, *const EventMask, c_int) -> c_int;
type FakeKey = unsafe extern "C" fn(*mut Display, c_uint, c_int, c_ulong) -> c_int;

const INPUT_OUTPUT: c_uint = 1;
const MASK_BACK: c_ulong = 1 << 1;
const MASK_OVERRIDE: c_ulong = 1 << 9;
const MASK_EVENTS: c_ulong = 1 << 11;
const EXPOSURES: c_long = 1 << 15;
const EXPOSE: c_int = 12;
const MAPPING: c_int = 34;
const GENERIC: c_int = 35;
const PICTURE: c_int = 2;
const EVERY_POINTER: c_int = 1;
const PRESS: c_int = 4;
const RELEASE: c_int = 5;
const MOTION: c_int = 6;
const RAW_PRESS: c_int = 15;
const TOUCH_BEGIN: c_int = 18;
const TOUCH_UPDATE: c_int = 19;
const TOUCH_END: c_int = 20;
const RAW_TOUCH: c_int = 22;
/// A mouse event that X11 has made out of a touch.
const EMULATED: c_int = 1 << 16;
/// The pointer, where there is no touchscreen.
const MOUSE: u64 = 1 << 40;
const SHIFT: c_ulong = 0xffe1;
const CONTROL: c_ulong = 0xffe3;
const BACKSPACE: c_ulong = 0xff08;
/// Keys without a meaning that are given one when a character has no key.
const MOST_SPARE: usize = 24;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Input {
    Begin(u64, f32, f32),
    Move(u64, f32, f32),
    End(u64, f32, f32),
    /// A finger came down somewhere on the screen. `Begin` with the same number follows if it
    /// was on the keyboard.
    Somewhere(u64),
    /// The window has to be painted again.
    Uncovered,
}

pub struct Keyboard {
    display: *mut Display,
    root: Window,
    window: Window,
    visual: *mut c_void,
    depth: c_int,
    gc: *mut c_void,
    touches: c_int,
    fake_key: FakeKey,
    pressed: bool,
    shell: Option<Window>,
    /// The key and whether it needs Shift, for each symbol.
    keys: HashMap<c_ulong, (u8, bool)>,
    /// Keys that mean nothing, the one that was used last at the end.
    spare: VecDeque<(u8, c_ulong)>,
}

/// Windows of other programs can go at any time, which is no reason to end.
extern "C" fn carry_on(_display: *mut Display, _error: *mut c_void) -> c_int {
    0
}

/// # Safety
/// `T` has to be the type of the function.
unsafe fn function<T: Copy>(library: &CStr, name: &CStr) -> Result<T, String> {
    const { assert!(size_of::<T>() == size_of::<*mut c_void>()) };
    const NOW: c_int = 2;
    let found = unsafe {
        let library = dlopen(library.as_ptr(), NOW);
        if library.is_null() { null_mut() } else { dlsym(library, name.as_ptr()) }
    };
    if found.is_null() {
        return Err(format!("{}: {} is missing", library.to_string_lossy(), name.to_string_lossy()));
    }
    Ok(unsafe { std::mem::transmute_copy(&found) })
}

fn symbol_of(letter: char) -> c_ulong {
    match letter as u32 {
        0x0a => 0xff0d,
        0x09 => 0xff09,
        code @ (0x20..=0x7e | 0xa0..=0xff) => code.into(),
        code => c_ulong::from(code) | 0x0100_0000,
    }
}

fn mask_of(events: &[c_int]) -> [u8; 4] {
    let mut mask = [0; 4];
    for event in events {
        mask[(event / 8) as usize] |= 1 << (event % 8);
    }
    mask
}

impl Keyboard {
    pub fn open() -> Result<Self, String> {
        // SAFETY: the functions are declared as in Xlib's headers, every pointer is to something
        // that lives during the call, and only this thread uses the connection.
        unsafe {
            let display = XOpenDisplay(null());
            if display.is_null() {
                return Err("there is no X11 screen".to_string());
            }
            XSetErrorHandler(carry_on);
            let screen = XDefaultScreen(display);
            let (root, depth) = (XDefaultRootWindow(display), XDefaultDepth(display, screen));
            if depth != 24 && depth != 32 {
                return Err(format!("the screen has {depth} bits for each pixel"));
            }
            let (mut touches, mut first, mut error) = (0, 0, 0);
            if XQueryExtension(display, c"XInputExtension".as_ptr(), &mut touches, &mut first, &mut error) == 0 {
                return Err("the screen has no XInput".to_string());
            }
            let query: QueryVersion = function(c"libXi.so.6", c"XIQueryVersion")?;
            let select: SelectEvents = function(c"libXi.so.6", c"XISelectEvents")?;
            let fake_key: FakeKey = function(c"libXtst.so.6", c"XTestFakeKeyEvent")?;
            let (mut major, mut minor) = (2, 2);
            if query(display, &mut major, &mut minor) != 0 || (major, minor) < (2, 2) {
                return Err("the screen does not know touches".to_string());
            }
            let mut attributes: Attributes = std::mem::zeroed();
            attributes.background_pixel = 0x14161b;
            attributes.override_redirect = 1;
            attributes.event_mask = EXPOSURES;
            let visual = XDefaultVisual(display, screen);
            let window = XCreateWindow(
                display, root, 0, 0, 16, 16, 0, depth, INPUT_OUTPUT, visual, MASK_BACK | MASK_OVERRIDE | MASK_EVENTS,
                &mut attributes,
            );
            XStoreName(display, window, NAME.as_ptr());
            let class = c"tabula-keyboard".as_ptr().cast_mut();
            XSetClassHint(display, window, &mut ClassHint { name: class, class });
            let mine = mask_of(&[PRESS, RELEASE, MOTION, TOUCH_BEGIN, TOUCH_UPDATE, TOUCH_END]);
            let everywhere = mask_of(&[RAW_PRESS, RAW_TOUCH]);
            for (window, mask) in [(window, &mine), (root, &everywhere)] {
                select(display, window, &EventMask { device: EVERY_POINTER, length: 4, mask: mask.as_ptr() }, 1);
            }
            let gc = XDefaultGC(display, screen);
            let mut keyboard = Self {
                display, root, window, visual, depth, gc, touches, fake_key, pressed: false, shell: None,
                keys: HashMap::new(), spare: VecDeque::new(),
            };
            keyboard.read_keys();
            XSync(display, 0);
            Ok(keyboard)
        }
    }

    pub fn connection(&self) -> c_int {
        // SAFETY: the connection is open as long as this exists.
        unsafe { XConnectionNumber(self.display) }
    }

    /// Learns which key has which symbol.
    fn read_keys(&mut self) {
        let (mut least, mut most, mut each) = (0, 0, 0);
        let kept: Vec<c_ulong> = self.spare.iter().map(|(_, symbol)| *symbol).filter(|symbol| *symbol != 0).collect();
        self.keys.clear();
        self.spare.clear();
        // SAFETY: Xlib returns `each` symbols for every key from `least` to `most`.
        unsafe {
            XDisplayKeycodes(self.display, &mut least, &mut most);
            let symbols = XGetKeyboardMapping(self.display, least as u8, most - least + 1, &mut each);
            if symbols.is_null() {
                return;
            }
            let each = each as usize;
            for key in least..=most {
                let row = std::slice::from_raw_parts(symbols.add((key - least) as usize * each), each);
                let own = row.first().is_some_and(|symbol| kept.contains(symbol)) && row.get(1) == row.first();
                if row.iter().all(|symbol| *symbol == 0) || own {
                    if self.spare.len() < MOST_SPARE {
                        self.spare.push_front((key as u8, 0));
                    }
                    continue;
                }
                for (level, symbol) in row.iter().take(2).enumerate() {
                    if *symbol != 0 {
                        self.keys.entry(*symbol).or_insert((key as u8, level == 1));
                    }
                }
            }
            XFree(symbols.cast());
        }
    }

    /// The key for a symbol. One without a key gets a spare one.
    fn key_for(&mut self, symbol: c_ulong) -> Option<(u8, bool)> {
        if let Some(known) = self.keys.get(&symbol) {
            return Some(*known);
        }
        if let Some(place) = self.spare.iter().position(|(_, known)| *known == symbol) {
            let spare = self.spare.remove(place)?;
            self.spare.push_back(spare);
            return Some((spare.0, false));
        }
        // The one that was not used for the longest time, so that the app has read it long ago.
        let (key, _) = self.spare.pop_front()?;
        // SAFETY: two symbols for one key.
        unsafe {
            XChangeKeyboardMapping(self.display, c_int::from(key), 2, [symbol, symbol].as_ptr(), 1);
            XSync(self.display, 0);
        }
        self.spare.push_back((key, symbol));
        Some((key, false))
    }

    fn send(&mut self, symbol: c_ulong, shift: bool, control: bool) {
        let Some((key, shifted)) = self.key_for(symbol) else { return };
        let with = [(SHIFT, shift || shifted), (CONTROL, control)];
        let with: Vec<u8> = with
            .into_iter()
            .filter(|(_, on)| *on)
            .filter_map(|(symbol, _)| self.keys.get(&symbol).map(|(key, _)| *key))
            .collect();
        // SAFETY: the function comes from libXtst and keys are keys of this screen.
        unsafe {
            for with in &with {
                (self.fake_key)(self.display, c_uint::from(*with), 1, 0);
            }
            (self.fake_key)(self.display, c_uint::from(key), 1, 0);
            (self.fake_key)(self.display, c_uint::from(key), 0, 0);
            for with in with.iter().rev() {
                (self.fake_key)(self.display, c_uint::from(*with), 0, 0);
            }
        }
    }

    /// Types into the app that has the cursor.
    pub fn type_out(&mut self, out: &[Out]) {
        for out in out {
            match out {
                Out::Type(text) => text.chars().for_each(|letter| self.send(symbol_of(letter), false, false)),
                Out::Erase(count) => (0..*count).for_each(|_| self.send(BACKSPACE, false, false)),
                Out::Press { key, shift, control } => {
                    let symbol = match key {
                        Press::Enter => 0xff0d,
                        Press::Home => 0xff50,
                        Press::Left => 0xff51,
                        Press::Up => 0xff52,
                        Press::Right => 0xff53,
                        Press::Down => 0xff54,
                        Press::End => 0xff57,
                        Press::Letter(letter) => symbol_of(*letter),
                    };
                    self.send(symbol, *shift, *control);
                }
            }
        }
        // SAFETY: the connection is open.
        unsafe { XFlush(self.display) };
    }

    /// The window of the shell, in which the place for the keyboard is measured.
    fn find_shell(&self, window: Window, depth: u32) -> Option<Window> {
        let (mut root, mut parent, mut children, mut count) = (0, 0, null_mut(), 0);
        // SAFETY: Xlib fills the results, and the lists are freed.
        unsafe {
            let mut hint = ClassHint { name: null_mut(), class: null_mut() };
            if XGetClassHint(self.display, window, &mut hint) != 0 {
                let name = |text: *mut c_char| !text.is_null() && CStr::from_ptr(text).to_bytes() == SHELL.as_bytes();
                let found = name(hint.name) || name(hint.class);
                for text in [hint.name, hint.class] {
                    if !text.is_null() {
                        XFree(text.cast());
                    }
                }
                if found {
                    return Some(window);
                }
            }
            if depth == 0 || XQueryTree(self.display, window, &mut root, &mut parent, &mut children, &mut count) == 0 || children.is_null() {
                return None;
            }
            let list = std::slice::from_raw_parts(children, count as usize).to_vec();
            XFree(children.cast());
            list.into_iter().find_map(|child| self.find_shell(child, depth - 1))
        }
    }

    /// Shows the window over a part of the shell.
    pub fn show(&mut self, (x, y, width, height): (i32, i32, u32, u32)) {
        let (mut left, mut top, mut child) = (0, 0, 0);
        for _ in 0..2 {
            let shell = self.shell.or_else(|| self.find_shell(self.root, 3));
            // SAFETY: Xlib fills the results. A window that has gone gives no place.
            let found = shell.is_some_and(|shell| unsafe {
                XTranslateCoordinates(self.display, shell, self.root, 0, 0, &mut left, &mut top, &mut child) != 0
            });
            self.shell = shell.filter(|_| found);
            if found {
                break;
            }
        }
        // SAFETY: the window belongs to this connection.
        unsafe {
            XMoveResizeWindow(self.display, self.window, left + x, top + y, width.max(1), height.max(1));
            XMapRaised(self.display, self.window);
            XFlush(self.display);
        }
    }

    pub fn hide(&mut self) {
        self.pressed = false;
        // SAFETY: as in `show`.
        unsafe {
            XUnmapWindow(self.display, self.window);
            XFlush(self.display);
        }
    }

    /// Brings parts of the picture to the screen.
    pub fn put(&mut self, pixels: &mut [u32], width: usize, height: usize, parts: &[Part]) {
        if parts.is_empty() || width * height == 0 || pixels.len() < width * height {
            return;
        }
        // SAFETY: the image borrows the pixels, which hold `height` lines of `width` pixels. It is
        // freed without them.
        unsafe {
            let image = XCreateImage(
                self.display, self.visual, self.depth as c_uint, PICTURE, 0, pixels.as_mut_ptr().cast(), width as c_uint,
                height as c_uint, 32, 0,
            );
            if image.is_null() {
                return;
            }
            for part in parts {
                let (x, y) = (part.x as c_int, part.y as c_int);
                let (wide, high) = ((part.right - part.x) as c_uint, (part.bottom - part.y) as c_uint);
                XPutImage(self.display, self.window, self.gc, image, x, y, x, y, wide, high);
            }
            XFlush(self.display);
            XFree(image);
        }
    }

    /// What has happened since the last time.
    pub fn inputs(&mut self) -> Vec<Input> {
        let mut inputs = Vec::new();
        // SAFETY: an event is as large as Xlib's, and the data of a cookie is read between getting
        // and freeing it, as the type that its event has.
        unsafe {
            while XPending(self.display) > 0 {
                let mut event = Event { long: [0; 24] };
                XNextEvent(self.display, &mut event);
                match event.kind {
                    EXPOSE => inputs.push(Input::Uncovered),
                    MAPPING => {
                        XRefreshKeyboardMapping(&mut event);
                        self.follow_keys();
                    }
                    GENERIC if event.cookie.extension == self.touches => {
                        if XGetEventData(self.display, &mut event.cookie) != 0 {
                            if let Some(input) = self.input(event.cookie.event, event.cookie.data) {
                                inputs.push(input);
                            }
                            XFreeEventData(self.display, &mut event.cookie);
                        }
                    }
                    _ => {}
                }
            }
        }
        inputs
    }

    /// Another program has changed the keys, or this one has.
    fn follow_keys(&mut self) {
        let before: Vec<_> = self.spare.iter().copied().collect();
        self.read_keys();
        // What was given to spare keys is still there.
        for (key, symbol) in before {
            if let Some(place) = self.spare.iter().position(|(known, _)| *known == key) {
                self.spare.remove(place);
                self.spare.push_back((key, symbol));
            }
        }
    }

    /// # Safety
    /// `data` has to be what XInput gives with this event.
    unsafe fn input(&mut self, event: c_int, data: *const c_void) -> Option<Input> {
        if matches!(event, RAW_PRESS | RAW_TOUCH) {
            let raw = unsafe { &*data.cast::<RawEvent>() };
            return match event {
                RAW_TOUCH => Some(Input::Somewhere(raw.detail as u64)),
                _ => (raw.flags & EMULATED == 0 && raw.detail == 1).then_some(Input::Somewhere(MOUSE)),
            };
        }
        let at = unsafe { &*data.cast::<DeviceEvent>() };
        let (touch, x, y) = (at.detail as u64, at.x as f32, at.y as f32);
        match event {
            TOUCH_BEGIN => Some(Input::Begin(touch, x, y)),
            TOUCH_UPDATE => Some(Input::Move(touch, x, y)),
            TOUCH_END => Some(Input::End(touch, x, y)),
            _ if at.flags & EMULATED != 0 => None,
            PRESS if at.detail == 1 => {
                self.pressed = true;
                Some(Input::Begin(MOUSE, x, y))
            }
            MOTION if self.pressed => Some(Input::Move(MOUSE, x, y)),
            RELEASE if at.detail == 1 && std::mem::take(&mut self.pressed) => Some(Input::End(MOUSE, x, y)),
            _ => None,
        }
    }
}

const _: () = assert!(size_of::<Event>() == 24 * size_of::<c_long>() && size_of::<c_short>() == 2);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn characters_have_their_symbols() {
        assert_eq!((symbol_of('a'), symbol_of('é'), symbol_of('\n')), (0x61, 0xe9, 0xff0d));
        assert_eq!((symbol_of('ē'), symbol_of('😀')), (0x0100_0113, 0x0101_f600));
    }

    #[test]
    fn events_are_selected_by_their_bits() {
        assert_eq!(mask_of(&[4, 5, 18]), [0x30, 0, 4, 0]);
    }
}
