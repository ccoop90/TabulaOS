pub use makepad_widgets;
use makepad_widgets::*;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

mod abacus;
use abacus::Abacus;
mod almanac;
use almanac::Almanac;
mod beacon;
use beacon::Beacon;
mod compass;
use compass::Compass;
mod courier;
use courier::{Courier, Tab, Wish};
mod door;
mod folders;
mod keyboard;
use keyboard::{InputState, Keyboard, Target};
mod list;
mod native_apps;
mod navigation;
mod pinch;
mod power;
use native_apps::NativeApps;
mod battery;
mod chronos;
use chronos::{Chronos, Entry};
mod service;
mod settings;
use settings::{HardwareSettings, REFRESH};
mod storage;
mod vision;
use vision::Vision;
mod zephyr;
use zephyr::Zephyr;
use makepad_widgets::makepad_draw::text::{fonts::Fonts, rasterizer::OutlineRasterizationMode};
use makepad_widgets::makepad_platform::{
    event::TouchState, HttpMethod, HttpRequest, NetworkResponse,
};
use navigation::{NavigationGesture, NavigationGestureTracker, Origin, Origins, Press};
use serde_json::Value;
use storage::DataStore;

/// Makepad's way to start the shell. It also makes a `main` of its own, which goes unused.
#[allow(dead_code)]
mod program {
    use super::*;
    app_main!(App);
}

fn main() {
    let mut arguments = std::env::args_os().skip(1);
    let option = arguments.next();
    if option.as_ref().is_some_and(|argument| argument == vision::decoder::OPTION) {
        // Nobody listens any more if this fails.
        let _ = vision::decoder::answer(arguments);
        return;
    }
    if option.as_ref().is_some_and(|argument| argument == compass::build::OPTION) {
        std::process::exit(compass::build::answer(arguments));
    }
    if option.is_some_and(|argument| argument == keyboard::OPTION) {
        if let Err(error) = keyboard::run(arguments) {
            eprintln!("Tabula Keyboard: {error}");
            std::process::exit(1);
        }
        return;
    }
    program::app_main();
}

const HOME_APPS: [(&str, &str, &str); 13] = [
    ("courier", "Courier", "COURIER"),
    ("browser", "Beacon", "BEACON"),
    ("camera", "Camera", "CAMERA"),
    ("photos", "Vision", "VISION"),
    ("maps", "Compass", "COMPASS"),
    ("music", "Zephyr", "ZEPHYR"),
    ("chronos", "Chronos", "CHRONOS"),
    ("weather", "Weather", "WEATHER"),
    ("files", "Files", "FILES"),
    ("notes", "Notes", "NOTES"),
    ("calculator", "Abacus", "ABACUS"),
    ("settings", "Settings", "SETTINGS"),
    ("almanac", "Almanac", "ALMANAC"),
];

fn home_app_slots() -> [&'static [LiveId]; 13] {
    [
        ids!(courier_button),
        ids!(browser_button),
        ids!(camera_button),
        ids!(photos_button),
        ids!(maps_button),
        ids!(music_button),
        ids!(chronos_button),
        ids!(weather_button),
        ids!(files_button),
        ids!(notes_button),
        ids!(calculator_button),
        ids!(settings_button),
        ids!(almanac_button),
    ]
}

/// The pictures on the slates: how much of the line's colour each point has.
fn slate_icons() -> [(&'static [LiveId], &'static [u8]); 9] {
    [
        (ids!(abacus_icon), include_bytes!("icons/abacus.png")),
        (ids!(almanac_icon), include_bytes!("icons/almanac.png")),
        (ids!(beacon_icon), include_bytes!("icons/beacon.png")),
        (ids!(chronos_icon), include_bytes!("icons/chronos.png")),
        (ids!(compass_icon), include_bytes!("icons/compass.png")),
        (ids!(courier_icon), include_bytes!("icons/courier.png")),
        (ids!(remus_icon), include_bytes!("icons/remus.png")),
        (ids!(vision_icon), include_bytes!("icons/vision.png")),
        (ids!(zephyr_icon), include_bytes!("icons/zephyr.png")),
    ]
}

#[derive(Clone, Default)]
struct AppUsage(BTreeMap<String, u64>);

impl AppUsage {
    fn from_state(state: Option<&str>) -> Result<Self, String> {
        match state {
            None => Ok(Self::default()),
            Some(value) => serde_json::from_str(value)
                .map(|counts| Self(counts).with_chronos())
                .map_err(|error| format!("Invalid app usage data: {error}")),
        }
    }

    /// Chronos has taken the place of two apps, and gets what was counted for them.
    fn with_chronos(mut self) -> Self {
        let counts = ["calendar", "clock"].map(|old| self.0.remove(old).unwrap_or(0));
        let count = counts.into_iter().fold(0, u64::saturating_add);
        if count > 0 {
            let all = self.0.entry("chronos".to_string()).or_default();
            *all = all.saturating_add(count);
        }
        self
    }

    fn ordered(&self) -> Vec<(&'static str, &'static str, &'static str)> {
        let mut apps = HOME_APPS.to_vec();
        apps.sort_by_key(|(id, _, _)| std::cmp::Reverse(self.0.get(*id).copied().unwrap_or(0)));
        apps
    }

    fn record(&mut self, id: &str) -> Result<(), String> {
        let count = self.0.entry(id.to_string()).or_default();
        *count = count.checked_add(1).ok_or("App usage count is full.")?;
        Ok(())
    }
}

struct ShellColors {
    background: Vec4,
    text: Vec4,
    hover: Vec4,
    line: Vec4,
    toolbar: Vec4,
}

fn shell_colors() -> ShellColors {
    ShellColors {
        background: vec4(16.0 / 255.0, 17.0 / 255.0, 20.0 / 255.0, 1.0),
        text: vec4(236.0 / 255.0, 234.0 / 255.0, 228.0 / 255.0, 1.0),
        hover: vec4(46.0 / 255.0, 50.0 / 255.0, 59.0 / 255.0, 1.0),
        line: vec4(46.0 / 255.0, 50.0 / 255.0, 59.0 / 255.0, 1.0),
        toolbar: vec4(23.0 / 255.0, 25.0 / 255.0, 30.0 / 255.0, 1.0),
    }
}

script_mod! {
    use mod.prelude.widgets.*

    let ShellBg = #(shell_colors().background)
    let ShellText = #(shell_colors().text)
    let ShellHover = #(shell_colors().hover)
    let ShellLine = #(shell_colors().line)
    let ShellToolbar = #(shell_colors().toolbar)
    let SlateGraphite = #x1b1e24
    let SlateAmber = #xd49a42
    let SlateGold = #xdfb334
    let SlateSteel = #x283645
    let SlateIndigo = #x243b55
    let SlatePassive = #x15171c
    let SlatePassiveLine = #x262a33
    // Remus's palette; its background, ink and lines are already the shell's.
    let RemusPanel = #x17191e
    let RemusSecondary = #xa3a8b3

    // On a touchscreen a tile is only lit while a finger is on it. Any longer, and the
    // app that covers it would stop the fade half way and leave it lit for good.
    let UtilityTile = Button{
        grab_key_focus: false
        reset_hover_on_click: true
        width: Fill
        height: 68
        margin: 0
        padding: Inset{left: 2 right: 2 top: 8 bottom: 12}
        align: Align{x: 0.0 y: 0.5}
        draw_text +: {
            color: ShellText
            color_hover: ShellText
            color_down: ShellText
            text_style: theme.font_regular{font_size: 10}
        }
        draw_bg +: {
            shell_bg: uniform(ShellBg)
            shell_hover: uniform(ShellHover)
            shell_line: uniform(ShellLine)
            pixel: fn() {
                let sdf = Sdf2d.viewport(self.pos * self.rect_size)
                sdf.rect(0.0, 0.0, self.rect_size.x, self.rect_size.y)
                sdf.fill(mix(self.shell_bg, self.shell_hover, max(max(self.hover, self.focus), self.down)))
                sdf.rect(0.0, self.rect_size.y - 10.0, self.rect_size.x, 2.0)
                sdf.fill(self.shell_line)
                return sdf.result
            }
        }
    }

    // The stock button can have gradients, four different corners and a spinner, and its shader works all of
    // that out for every pixel. This one draws what the stock one draws for a plain rectangle with a line
    // around it, pixel for pixel, with a fraction of the work. The phone has no graphics processor to do it.
    let PlainButton = Button{
        draw_bg +: {
            pixel: fn() {
                let at = self.pos * self.rect_size
                let smooth = Sdf2d.viewport(at).aa
                let half = self.rect_size * 0.5
                let out = abs(at - half) - half + vec2(self.border_size, self.border_size)
                // How far outside the line's middle: below zero within it.
                let far = min(max(out.x, out.y), 0.0) + length(max(out, vec2(0.0, 0.0)))
                let face = mix(mix(mix(mix(self.color, self.color_focus, self.focus),
                    self.color_hover, self.hover), self.color_down, self.down), self.color_disabled, self.disabled)
                let line = mix(mix(mix(mix(self.border_color, self.border_color_focus, self.focus),
                    self.border_color_hover, self.hover), self.border_color_down, self.down),
                    self.border_color_disabled, self.disabled)
                let on_line = clamp((self.border_size - abs(far)) * smooth, 0.0, 1.0)
                let below = vec4(face.rgb * face.a, face.a) * clamp(-far * smooth, 0.0, 1.0)
                return vec4(line.rgb * line.a, line.a) * on_line + below * (1.0 - line.a * on_line)
            }
        }
    }

    let SlateTile = PlainButton{
        grab_key_focus: false
        reset_hover_on_click: true
        width: Fill
        height: Fill
        padding: Inset{left: 14 right: 14 top: 14 bottom: 14}
        align: Align{x: 0.0 y: 0.0}
        draw_text +: {
            color: ShellText
            color_hover: ShellText
            color_down: ShellText
            color_focus: ShellText
            text_style: theme.font_bold{font_size: 15}
        }
        draw_bg +: {
            color: uniform(ShellToolbar)
            color_hover: uniform(ShellToolbar)
            color_down: uniform(ShellToolbar)
            color_focus: uniform(ShellToolbar)
            border_color: uniform(ShellLine)
            border_color_hover: uniform(ShellText)
            border_color_down: uniform(ShellText)
            border_color_focus: uniform(ShellText)
            border_color_2: uniform(vec4(-1.0, -1.0, -1.0, -1.0))
            border_radius: uniform(0.0)
            border_size: uniform(1.0)
        }
        animator +: {
            hover: {
                off: AnimatorState{
                    from: {all: Forward{duration: 0.08}}
                    apply: {draw_bg: {down: 0.0, hover: 0.0} draw_text: {down: 0.0, hover: 0.0}}
                }
                on: AnimatorState{
                    from: {all: Forward{duration: 0.08}}
                    apply: {draw_bg: {down: 0.0, hover: 1.0} draw_text: {down: 0.0, hover: 1.0}}
                }
                down: AnimatorState{
                    from: {all: Forward{duration: 0.08}}
                    apply: {draw_bg: {down: 1.0, hover: 1.0} draw_text: {down: 1.0, hover: 1.0}}
                }
            }
        }
    }

    let SlateCommunication = SlateTile{
        draw_bg +: {
            slate_graphite: uniform(SlateGraphite)
            slate_amber: uniform(SlateAmber)
            slate_line: uniform(ShellLine)
            slate_ink: uniform(ShellText)
            pixel: fn() {
                if self.pos.x * self.rect_size.x < 2.0 {
                    return self.slate_amber
                }
                let sdf = Sdf2d.viewport(self.pos * self.rect_size)
                sdf.rect(0.0, 0.0, self.rect_size.x, self.rect_size.y)
                sdf.fill(self.slate_graphite)
                sdf.rect(0.5, 0.5, self.rect_size.x - 1.0, self.rect_size.y - 1.0)
                sdf.stroke(mix(self.slate_line, self.slate_ink, max(max(self.hover, self.focus), self.down)), 1.0)
                return sdf.result
            }
        }
    }

    let PassiveSlate = SlateTile{
        draw_bg +: {
            color: uniform(SlatePassive)
            color_hover: uniform(SlatePassive)
            color_down: uniform(SlatePassive)
            color_focus: uniform(SlatePassive)
            border_color: uniform(SlatePassiveLine)
        }
    }

    // An app's own picture on its slate: golden lines, with the slate between them.
    let SlateIcon = Image{
        width: 150 height: 150
        draw_bg +: {
            ink: uniform(SlateGold)
            strength: uniform(1.0)
            pixel: fn() {
                let line = self.image_texture.sample_as_bgra(self.pos).x
                return Pal.premul(vec4(self.ink.xyz, line * self.strength))
            }
        }
    }

    // Over the button of the slate, which still gets every tap.
    let IconPlace = View{
        width: Fill height: Fill
        align: Align{x: 1.0 y: 0.5}
        padding: Inset{right: 14}
    }

    // Settings answers right below the buttons that were pressed.
    let SettingsAnswer = Label{visible: false width: Fill height: Fit max_lines: 80 text: ""}

    // One of the states in the Settings slate.
    let RadioState = View{
        width: Fill height: Fit flow: Down spacing: 2
        name := Label{
            width: Fill height: Fit padding: 0 max_lines: 1 text_overflow: Ellipsis
            draw_text +: {color: RemusSecondary text_style: theme.font_regular{font_size: 10}}
        }
        state := Label{
            width: Fill height: Fit padding: 0 max_lines: 1 text_overflow: Ellipsis text: "Unknown"
            draw_text +: {color: RemusSecondary text_style: theme.font_bold{font_size: 11}}
        }
    }

    let PhoneActionButton = UtilityTile{
        grab_key_focus: true // takes the keyboard away from the page's text fields
        width: Fill
        height: 48
        padding: Inset{left: 6 right: 6 top: 4 bottom: 8}
        align: Align{x: 0.5 y: 0.5}
        draw_text +: {
            color: ShellText
            color_hover: ShellText
            color_down: ShellText
            text_style: theme.font_bold{font_size: 14}
        }
    }

    let AppTextInput = TextInput{
        height: 48
        draw_text +: {
            color: ShellText
            color_hover: ShellText
            color_focus: ShellText
            color_down: ShellText
            color_empty: ShellText
            color_empty_hover: ShellText
            color_empty_focus: ShellText
        }
        draw_bg +: {
            border_radius: uniform(0.0)
            shell_bg: uniform(ShellBg)
            shell_hover: uniform(ShellHover)
            shell_line: uniform(ShellLine)
            shell_text: uniform(ShellText)
            pixel: fn() {
                let sdf = Sdf2d.viewport(self.pos * self.rect_size)
                sdf.rect(0.0, 0.0, self.rect_size.x, self.rect_size.y)
                sdf.fill(mix(self.shell_bg, self.shell_hover, self.focus))
                sdf.rect(0.0, self.rect_size.y - 8.0, self.rect_size.x, 1.0)
                sdf.fill(mix(self.shell_line, self.shell_text, self.focus))
                return sdf.result
            }
        }
    }

    let ClockLink = PlainButton{
        // With the keyboard's attention it would lie on a grey field with grey digits until something else is touched.
        grab_key_focus: false
        width: Fill
        height: 96
        padding: 0
        align: Align{x: 0.0 y: 0.5}
        draw_text +: {
            color: ShellText
            color_hover: ShellText
            color_down: ShellText
            text_style: theme.font_regular{font_size: 64}
        }
        draw_bg +: {
            color: uniform(ShellBg)
            color_hover: uniform(ShellBg)
            color_down: uniform(ShellBg)
            border_size: uniform(0.0)
            border_radius: uniform(0.0)
        }
    }

    let SlateTab = Button{
        grab_key_focus: false
        reset_hover_on_click: true
        width: Fill
        height: 48
        margin: 0
        padding: 0
        align: Align{x: 0.5 y: 0.5}
        draw_text +: {
            color: ShellText
            color_hover: ShellText
            color_down: ShellText
            color_focus: ShellText
            text_style: theme.font_bold{font_size: 11}
        }
        draw_bg +: {
            chosen: uniform(0.0)
            surface: uniform(ShellBg)
            pressed: uniform(ShellHover)
            line: uniform(ShellLine)
            accent: uniform(SlateAmber)
            pixel: fn() {
                let sdf = Sdf2d.viewport(self.pos * self.rect_size)
                sdf.rect(0.0, 0.0, self.rect_size.x, self.rect_size.y)
                sdf.fill(mix(self.surface, self.pressed, self.down))
                sdf.rect(0.0, self.rect_size.y - 2.0, self.rect_size.x, 2.0)
                sdf.fill(mix(self.line, self.accent, self.chosen))
                return sdf.result
            }
        }
    }

    let SlateBack = SlateTab{
        align: Align{x: 0.0 y: 0.5}
        padding: Inset{left: 12 right: 12}
        draw_text +: {text_style: theme.font_bold{font_size: 13}}
    }

    // Not a button: one would keep the list from scrolling under a finger.
    let SlateRow = View{
        width: Fill height: 64 flow: Overlay
        surface := View{
            width: Fill height: Fill
            show_bg: true
            draw_bg +: {
                current: uniform(0.0)
                surface: uniform(ShellBg)
                accent: uniform(SlateAmber)
                line: uniform(SlatePassiveLine)
                pixel: fn() {
                    if self.current > 0.5 && self.pos.x * self.rect_size.x < 3.0 {
                        return self.accent
                    }
                    let sdf = Sdf2d.viewport(self.pos * self.rect_size)
                    sdf.rect(0.0, 0.0, self.rect_size.x, self.rect_size.y)
                    sdf.fill(self.surface)
                    sdf.rect(0.0, self.rect_size.y - 1.0, self.rect_size.x, 1.0)
                    sdf.fill(self.line)
                    return sdf.result
                }
            }
        }
        View{
            width: Fill height: Fill flow: Right spacing: 12
            padding: Inset{left: 12 right: 12} align: Align{y: 0.5}
            View{
                width: Fill height: Fit flow: Down spacing: 0
                row_title := Label{
                    width: Fill height: Fit max_lines: 1 text_overflow: Ellipsis
                    draw_text +: {color: ShellText text_style: theme.font_bold{font_size: 13}}
                }
                row_detail := Label{
                    width: Fill height: Fit max_lines: 1 text_overflow: Ellipsis
                    draw_text +: {color: RemusSecondary text_style: theme.font_regular{font_size: 11}}
                }
            }
            row_side := Label{
                width: Fit height: Fit
                draw_text +: {color: RemusSecondary text_style: theme.font_regular{font_size: 11}}
            }
        }
    }

    let SlateControl = Button{
        grab_key_focus: false
        reset_hover_on_click: true
        width: Fill height: 56 margin: 0 padding: 0 text: ""
        align: Align{x: 0.5 y: 0.5}
        draw_text +: {
            color: ShellText
            color_hover: ShellText
            color_down: ShellText
            color_focus: ShellText
            text_style: theme.font_bold{font_size: 9}
        }
        draw_bg +: {
            surface: uniform(RemusPanel)
            pressed: uniform(ShellHover)
            ink: uniform(ShellText)
            pixel: fn() {
                return mix(self.surface, self.pressed, self.down)
            }
        }
    }

    let SlatePrimary = SlateControl{
        height: 48
        draw_text +: {
            color: ShellBg
            color_hover: ShellBg
            color_down: ShellText
            color_focus: ShellBg
            text_style: theme.font_bold{font_size: 12}
        }
        draw_bg +: {
            surface: uniform(SlateAmber)
            pressed: uniform(ShellHover)
        }
    }

    let SlateProgress = View{
        width: Fill height: 40
        show_bg: true
        draw_bg +: {
            progress: uniform(0.0)
            surface: uniform(RemusPanel)
            track: uniform(ShellLine)
            ink: uniform(SlateAmber)
            pixel: fn() {
                let sdf = Sdf2d.viewport(self.pos * self.rect_size)
                sdf.rect(0.0, 0.0, self.rect_size.x, self.rect_size.y)
                sdf.fill(self.surface)
                let middle = self.rect_size.y * 0.5
                sdf.rect(0.0, middle - 1.0, self.rect_size.x, 2.0)
                sdf.fill(self.track)
                sdf.rect(0.0, middle - 1.0, self.rect_size.x * self.progress, 2.0)
                sdf.fill(self.ink)
                sdf.rect((self.rect_size.x - 10.0) * self.progress, middle - 5.0, 10.0, 10.0)
                sdf.fill(self.ink)
                return sdf.result
            }
        }
    }

    let SlatePlay = SlateControl{
        draw_bg +: {
            playing: uniform(0.0)
            surface: uniform(SlateAmber)
            pressed: uniform(ShellHover)
            ink: uniform(ShellBg)
            pixel: fn() {
                let sdf = Sdf2d.viewport(self.pos * self.rect_size)
                sdf.rect(0.0, 0.0, self.rect_size.x, self.rect_size.y)
                sdf.fill(mix(self.surface, self.pressed, self.down))
                let x = self.rect_size.x * 0.5
                let y = self.rect_size.y * 0.5
                if self.playing > 0.5 {
                    sdf.rect(x - 10.0, y - 13.0, 7.0, 26.0)
                    sdf.fill(self.ink)
                    sdf.rect(x + 3.0, y - 13.0, 7.0, 26.0)
                    sdf.fill(self.ink)
                } else {
                    sdf.move_to(x - 9.0, y - 13.0)
                    sdf.line_to(x + 12.0, y)
                    sdf.line_to(x - 9.0, y + 13.0)
                    sdf.close_path()
                    sdf.fill(self.ink)
                }
                return sdf.result
            }
        }
    }

    let SlateNote = Label{
        visible: false
        width: Fill height: Fit
        draw_text +: {color: SlateAmber text_style: theme.font_regular{font_size: 11}}
    }

    // The page shows through where a picture is transparent.
    set_type_default() do #(vision::grid::DrawPicture::script_shader(vm)){
        ..mod.draw.DrawQuad
        picture: texture_2d(float)
        shown: 0.0
        turn: 0.0
        mirror: 0.0
        pressed: 0.0
        from: vec2(0.0, 0.0)
        span: vec2(1.0, 1.0)
        empty: uniform(RemusPanel)
        line: uniform(SlateAmber)
        // Where in the picture a point lies: worked out for the corners, not again for each of a million points.
        at: varying(vec2f)
        vertex: fn() {
            self.vertex_pos = self.clip_and_transform_vertex(self.rect_pos, self.rect_size)
            let mut at = self.pos
            if self.mirror > 0.5 {
                at = vec2(1.0 - at.x, at.y)
            }
            if self.turn > 2.5 {
                at = vec2(1.0 - at.y, at.x)
            } else if self.turn > 1.5 {
                at = vec2(1.0 - at.x, 1.0 - at.y)
            } else if self.turn > 0.5 {
                at = vec2(at.y, 1.0 - at.x)
            }
            self.at = self.from + at * self.span
        }
        pixel: fn() {
            if self.shown < 0.5 {
                return self.empty
            }
            let color = self.picture.sample_as_bgra(self.at)
            let edge = min(self.pos, vec2(1.0, 1.0) - self.pos) * self.rect_size
            if self.pressed > 0.5 && min(edge.x, edge.y) < 3.0 {
                return self.line
            }
            return Pal.premul(color)
        }
    }

    set_type_default() do #(compass::view::DrawMarker::script_shader(vm)){
        ..mod.draw.DrawQuad
        turn: 0.0
        arrow: 0.0
        stale: 0.0
        ink: uniform(SlateAmber)
        old: uniform(RemusSecondary)
        rim: uniform(ShellText)
        pixel: fn() {
            let sdf = Sdf2d.viewport(self.pos * self.rect_size)
            let c = self.rect_size.x * 0.5
            let fill = mix(self.ink, self.old, self.stale)
            if self.arrow > 0.5 {
                // The ends of the arrow, turned around the middle.
                let s = sin(self.turn)
                let k = cos(self.turn)
                // In two halves: only a shape without a notch is filled.
                sdf.move_to(c + 17.0 * s, c - 17.0 * k)
                sdf.line_to(c + 12.0 * k - 13.0 * s, c + 12.0 * s + 13.0 * k)
                sdf.line_to(c - 7.0 * s, c + 7.0 * k)
                sdf.close_path()
                sdf.fill(fill)
                sdf.move_to(c + 17.0 * s, c - 17.0 * k)
                sdf.line_to(c - 7.0 * s, c + 7.0 * k)
                sdf.line_to(c - 12.0 * k - 13.0 * s, c - 12.0 * s + 13.0 * k)
                sdf.close_path()
                sdf.fill(fill)
                sdf.move_to(c + 17.0 * s, c - 17.0 * k)
                sdf.line_to(c + 12.0 * k - 13.0 * s, c + 12.0 * s + 13.0 * k)
                sdf.line_to(c - 7.0 * s, c + 7.0 * k)
                sdf.line_to(c - 12.0 * k - 13.0 * s, c - 12.0 * s + 13.0 * k)
                sdf.close_path()
                sdf.stroke(self.rim, 2.5)
            } else {
                sdf.circle(c, c, 9.0)
                sdf.fill_keep(fill)
                sdf.stroke(self.rim, 2.5)
            }
            return sdf.result
        }
    }

    mod.widgets.CompassMapBase = #(compass::view::CompassMap::register_widget(vm))
    mod.widgets.CompassMap = set_type_default() do mod.widgets.CompassMapBase{
        width: Fill
        height: Fill
        draw_reach +: {
            ink: uniform(SlateAmber)
            pixel: fn() {
                let at = (self.pos - vec2(0.5, 0.5)) * self.rect_size
                let far = self.rect_size.x * 0.5 - length(at)
                let line = clamp(far, 0.0, 1.0) * clamp(2.5 - far, 0.0, 1.0)
                return Pal.premul(vec4(self.ink.xyz, max(line * 0.7, clamp(far, 0.0, 1.0) * 0.1)))
            }
        }
        draw_pin +: {
            ink: uniform(SlateAmber)
            rim: uniform(ShellBg)
            pixel: fn() {
                let sdf = Sdf2d.viewport(self.pos * self.rect_size)
                let w = self.rect_size.x
                sdf.move_to(4.0, 2.0)
                sdf.line_to(w - 4.0, 2.0)
                sdf.line_to(w - 4.0, 18.0)
                sdf.line_to(w * 0.5, w - 1.0)
                sdf.line_to(4.0, 18.0)
                sdf.close_path()
                sdf.fill_keep(self.ink)
                sdf.stroke(self.rim, 2.0)
                sdf.rect(w * 0.5 - 3.0, 7.0, 6.0, 6.0)
                sdf.fill(self.rim)
                return sdf.result
            }
        }
    }

    // What to do next on the way: an arrow that bends by eighths of a turn.
    let CompassArrow = View{
        width: 52 height: 52
        show_bg: true
        draw_bg +: {
            bend: uniform(0.0)
            ink: uniform(SlateAmber)
            quiet: uniform(ShellLine)
            pixel: fn() {
                let sdf = Sdf2d.viewport(self.pos * self.rect_size)
                if self.bend > 8.5 {
                    sdf.rect(16.0, 16.0, 20.0, 20.0)
                    sdf.fill(self.ink)
                    return sdf.result
                }
                let mut angle = self.bend * 0.7854
                let mut y = 27.0
                let mut far = 17.0
                let mut x = 26.0
                if self.bend > 7.5 {
                    sdf.circle(26.0, 22.0, 11.0)
                    sdf.stroke(self.ink, 5.0)
                    sdf.move_to(26.0, 50.0)
                    sdf.line_to(26.0, 34.0)
                    sdf.stroke(self.ink, 5.0)
                    return sdf.result
                }
                if self.bend < -3.5 {
                    // Back where it came from.
                    sdf.move_to(36.0, 48.0)
                    sdf.line_to(36.0, 10.0)
                    sdf.line_to(17.0, 10.0)
                    sdf.line_to(17.0, 32.0)
                    sdf.stroke(self.ink, 5.0)
                    sdf.move_to(7.0, 30.0)
                    sdf.line_to(27.0, 30.0)
                    sdf.line_to(17.0, 44.0)
                    sdf.close_path()
                    sdf.fill(self.ink)
                    return sdf.result
                }
                let s = sin(angle)
                let k = cos(angle)
                sdf.move_to(x, 50.0)
                sdf.line_to(x, y)
                sdf.line_to(x + s * (far - 6.0), y - k * (far - 6.0))
                sdf.stroke(self.ink, 5.0)
                sdf.move_to(x + s * (far + 6.0), y - k * (far + 6.0))
                sdf.line_to(x + s * (far - 8.0) + k * 10.0, y - k * (far - 8.0) + s * 10.0)
                sdf.line_to(x + s * (far - 8.0) - k * 10.0, y - k * (far - 8.0) - s * 10.0)
                sdf.close_path()
                sdf.fill(self.ink)
                return sdf.result
            }
        }
    }

    let CompassLane = Label{
        visible: false
        width: Fit height: Fit max_lines: 1
        draw_text +: {color: ShellText text_style: theme.font_bold{font_size: 17}}
    }

    mod.widgets.AbacusKeysBase = #(abacus::view::AbacusKeys::register_widget(vm))
    mod.widgets.AbacusKeys = set_type_default() do mod.widgets.AbacusKeysBase{
        width: Fill
        height: Fill
        draw_label +: {text_style: theme.font_regular{font_size: 20}}
    }

    mod.widgets.AbacusEntryBase = #(abacus::view::AbacusEntry::register_widget(vm))
    mod.widgets.AbacusEntry = set_type_default() do mod.widgets.AbacusEntryBase{
        width: Fill
        height: Fill
        draw_text +: {text_style: theme.font_regular{font_size: 17}}
    }

    mod.widgets.AbacusTapeBase = #(abacus::view::AbacusTape::register_widget(vm))
    mod.widgets.AbacusTape = set_type_default() do mod.widgets.AbacusTapeBase{
        width: Fill
        height: Fill
        draw_text +: {text_style: theme.font_regular{font_size: 17}}
    }

    mod.widgets.AbacusGraphBase = #(abacus::view::AbacusGraph::register_widget(vm))
    mod.widgets.AbacusGraph = set_type_default() do mod.widgets.AbacusGraphBase{
        width: Fill
        height: Fill
        draw_text +: {text_style: theme.font_regular{font_size: 9}}
    }

    mod.widgets.AbacusTableBase = #(abacus::view::AbacusTable::register_widget(vm))
    mod.widgets.AbacusTable = set_type_default() do mod.widgets.AbacusTableBase{
        width: Fill
        height: Fill
        draw_text +: {text_style: theme.font_regular{font_size: 14}}
    }

    mod.widgets.ChronosMonthBase = #(chronos::view::ChronosMonth::register_widget(vm))
    mod.widgets.ChronosMonth = set_type_default() do mod.widgets.ChronosMonthBase{
        width: Fill
        height: Fit
        draw_number +: {text_style: theme.font_bold{font_size: 12}}
        draw_name +: {text_style: theme.font_bold{font_size: 10}}
    }

    mod.widgets.ChronosDialBase = #(chronos::view::ChronosDial::register_widget(vm))
    mod.widgets.ChronosDial = set_type_default() do mod.widgets.ChronosDialBase{
        width: Fill
        height: Fit
        draw_number +: {text_style: theme.font_regular{font_size: 20}}
        draw_name +: {text_style: theme.font_regular{font_size: 11}}
    }

    mod.widgets.ChronosZoneBase = #(chronos::view::ChronosZone::register_widget(vm))
    mod.widgets.ChronosZone = set_type_default() do mod.widgets.ChronosZoneBase{
        width: Fill
        height: Fit
        draw_title +: {text_style: theme.font_bold{font_size: 11}}
        draw_number +: {text_style: theme.font_bold{font_size: 13}}
        draw_name +: {text_style: theme.font_bold{font_size: 9}}
    }

    mod.widgets.VisionTilesBase = #(vision::grid::VisionTiles::register_widget(vm))
    let VisionTiles = mod.widgets.VisionTilesBase{
        width: Fill
        height: Fit
        margin: Inset{bottom: 4}
        draw_shade +: {color: #x101114cc}
        draw_mark +: {color: ShellText text_style: theme.font_bold{font_size: 9}}
        draw_name +: {color: ShellText text_style: theme.font_bold{font_size: 12}}
        draw_detail +: {color: RemusSecondary text_style: theme.font_regular{font_size: 10}}
    }

    mod.widgets.VisionGridBase = #(vision::grid::VisionGrid::register_widget(vm))
    mod.widgets.VisionGrid = set_type_default() do mod.widgets.VisionGridBase{
        width: Fill
        height: Fill
        rows := PortalList{
            width: Fill
            height: Fill
            HeadingRow := View{
                width: Fill height: 40 align: Align{y: 0.5}
                heading := Label{
                    width: Fill height: Fit
                    draw_text +: {color: RemusSecondary text_style: theme.font_bold{font_size: 11}}
                }
            }
            TilesRow := VisionTiles{}
        }
    }

    mod.widgets.VisionStageBase = #(vision::stage::VisionStage::register_widget(vm))
    mod.widgets.VisionStage = set_type_default() do mod.widgets.VisionStageBase{
        width: Fill
        height: Fill
        draw_play +: {
            surface: uniform(SlateAmber)
            ink: uniform(ShellBg)
            pixel: fn() {
                let sdf = Sdf2d.viewport(self.pos * self.rect_size)
                sdf.rect(0.0, 0.0, self.rect_size.x, self.rect_size.y)
                sdf.fill(self.surface)
                let x = self.rect_size.x * 0.5
                let y = self.rect_size.y * 0.5
                sdf.move_to(x - 9.0, y - 13.0)
                sdf.line_to(x + 12.0, y)
                sdf.line_to(x - 9.0, y + 13.0)
                sdf.close_path()
                sdf.fill(self.ink)
                return sdf.result
            }
        }
        movie: mod.widgets.Video{
            show_controls: false
            draw_error_bg +: {pixel: fn() {return #0000}}
            draw_error_text +: {color: #0000}
            draw_bg +: {
                turn: uniform(0.0)
                pixel: fn() {
                    let mut at = self.pos
                    if self.turn > 2.5 {
                        at = vec2(1.0 - at.y, at.x)
                    } else if self.turn > 1.5 {
                        at = vec2(1.0 - at.x, 1.0 - at.y)
                    } else if self.turn > 0.5 {
                        at = vec2(at.y, 1.0 - at.x)
                    }
                    if self.yuv_enabled > 0.5 {
                        return self.sample_yuv(at)
                    } else if self.video_rgba_2d > 0.5 {
                        return self.video_texture_2d.sample(at)
                    }
                    return self.sample_oes(at)
                }
            }
        }
    }

    // The parts of an email.
    let SlateLines = View{
        width: Fill height: Fit
        row_title := Label{
            width: Fill height: Fit
            draw_text +: {color: ShellText text_style: theme.font_regular{font_size: 13}}
        }
    }

    let HourRow = View{width: Fill height: 48 flow: Right spacing: 4 align: Align{x: 0.5 y: 0.5}}
    let HourButton = SlateControl{width: 96 height: Fill draw_text +: {text_style: theme.font_bold{font_size: 14}}}
    let HourPlace = View{width: Fill height: Fill align: Align{x: 0.5 y: 0.5}}
    let HourLabel = Label{
        width: Fit height: Fit text: ""
        draw_text +: {color: ShellText text_style: theme.font_regular{font_size: 14}}
    }

    mod.widgets.AlmanacLinkBase = #(almanac::view::AlmanacLink::register_widget(vm))

    let AlmanacText = mod.widgets.Html{
        width: Fill height: Fit
        padding: 0
        font_color: ShellText
        draw_text +: {color: ShellText}
        text_style_normal: theme.font_regular{font_size: 13 line_spacing: 1.35}
        text_style_italic: theme.font_italic{font_size: 13 line_spacing: 1.35}
        text_style_bold: theme.font_bold{font_size: 13 line_spacing: 1.35}
        text_style_bold_italic: theme.font_bold_italic{font_size: 13 line_spacing: 1.35}
        text_style_fixed: theme.font_code{font_size: 13 line_spacing: 1.35}
        table_cell_layout: Layout{
            flow: Flow.Right{wrap: true}
            padding: Inset{left: 0 right: 8 top: 5 bottom: 5}
        }
        draw_block +: {
            line_color: ShellText
            code_color: RemusPanel
            table_header_bg_color: ShellBg
            table_border_color: ShellLine
        }
        a := mod.widgets.AlmanacLinkBase{width: Fit height: Fit color: SlateAmber pressed_color: ShellText}
    }

    let AlmanacItem = View{
        width: Fill height: Fit flow: Right
        padding: Inset{top: 2 bottom: 4}
        marker := AlmanacText{width: 28 font_color: RemusSecondary}
        body := AlmanacText{}
    }

    mod.widgets.AlmanacPageBase = #(almanac::view::AlmanacPage::register_widget(vm))
    mod.widgets.AlmanacPage = set_type_default() do mod.widgets.AlmanacPageBase{
        width: Fill
        height: Fill
        blocks := PortalList{
            width: Fill
            height: Fill
            LargeHeading := View{
                width: Fill height: Fit flow: Down spacing: 6
                padding: Inset{top: 18 bottom: 6}
                body := AlmanacText{text_style_normal: theme.font_bold{font_size: 18}}
                RoundedView{width: Fill height: 1 draw_bg +: {color: ShellLine border_radius: 0}}
            }
            Heading := View{
                width: Fill height: Fit
                padding: Inset{top: 12 bottom: 4}
                body := AlmanacText{text_style_normal: theme.font_bold{font_size: 14}}
            }
            TextBlock := View{
                width: Fill height: Fit
                padding: Inset{top: 4 bottom: 8}
                body := AlmanacText{}
            }
            Item := AlmanacItem{}
            InnerItem := AlmanacItem{padding: Inset{left: 24 top: 2 bottom: 4}}
            InmostItem := AlmanacItem{padding: Inset{left: 48 top: 2 bottom: 4}}
            Quote := View{
                width: Fill height: Fit
                padding: Inset{left: 14 top: 4 bottom: 8}
                show_bg: true
                draw_bg +: {
                    line: uniform(ShellLine)
                    pixel: fn() {
                        if self.pos.x * self.rect_size.x < 2.0 {
                            return self.line
                        }
                        return #0000
                    }
                }
                body := AlmanacText{font_color: RemusSecondary}
            }
            CodeBlock := RoundedView{
                width: Fill height: Fit
                margin: Inset{top: 4 bottom: 8}
                padding: 10
                draw_bg +: {color: RemusPanel border_radius: 0}
                body := AlmanacText{text_style_normal: theme.font_code{font_size: 12 line_spacing: 1.35}}
            }
            Pair := View{
                width: Fill height: Fit
                body := AlmanacText{}
            }
            Record := RoundedView{
                width: Fill height: Fit
                margin: Inset{top: 3 bottom: 3}
                padding: 10
                draw_bg +: {color: RemusPanel border_radius: 0}
                body := AlmanacText{}
            }
        }
    }

    let SlateBubble = View{
        width: Fill height: Fit
        RoundedView{
            width: Fill height: Fit flow: Down spacing: 4 padding: 12
            draw_bg +: {color: RemusPanel border_radius: 0 border_size: 1 border_color: ShellLine}
            row_title := Label{
                width: Fill height: Fit
                draw_text +: {color: ShellText text_style: theme.font_regular{font_size: 13}}
            }
            row_detail := Label{
                width: Fill height: Fit
                draw_text +: {color: RemusSecondary text_style: theme.font_regular{font_size: 10}}
            }
        }
    }

    let CourierInput = AppTextInput{
        draw_text +: {text_style: theme.font_regular{font_size: 13}}
    }

    let CourierKey = SlateControl{
        height: Fill
        draw_text +: {text_style: theme.font_regular{font_size: 22}}
    }

    mod.widgets.SlateListBase = #(list::SlateList::register_widget(vm))
    mod.widgets.SlateList = set_type_default() do mod.widgets.SlateListBase{
        width: Fill
        height: Fill
        rows := PortalList{
            width: Fill
            height: Fill
            PlainRow := SlateRow{}
            MarkedRow := SlateRow{surface +: {draw_bg +: {current: uniform(1.0) surface: uniform(RemusPanel)}}}
            PressedRow := SlateRow{surface +: {draw_bg +: {surface: uniform(ShellHover)}}}
            ReceivedRow := SlateBubble{padding: Inset{right: 48 bottom: 8}}
            SentRow := SlateBubble{padding: Inset{left: 48 bottom: 8}}
            SubjectRow := SlateLines{
                padding: 12
                row_title +: {draw_text +: {text_style: theme.font_bold{font_size: 17}}}
            }
            SenderRow := SlateLines{
                padding: Inset{left: 12 right: 12 bottom: 15}
                row_title +: {draw_text +: {color: RemusSecondary text_style: theme.font_regular{font_size: 11}}}
            }
            // One row follows the next like the lines within them.
            LinesRow := SlateLines{
                padding: Inset{left: 12 right: 12}
                row_title +: {padding: theme.mspace_1{top: 0 bottom: 2}}
            }
        }
    }

    startup() do #(App::script_component(vm)){
        ui: Root{
            main_window := Window{
                window.title: "Mobile OS"
                window.inner_size: vec2(430, 900)
                pass.clear_color: ShellBg
                body +: {
                    padding: 0
                    spacing: 0
                    flow: Down
                    battery_bar := View{
                        width: Fill height: 3
                        show_bg: true
                        draw_bg +: {
                            charge: uniform(0.0)
                            color: #x22c55e
                            pixel: fn() {
                                if self.pos.x < self.charge {
                                    return self.color
                                }
                                return #x202124
                            }
                        }
                    }
                    system_status := View{
                        visible: false
                        width: Fill height: 28 flow: Right
                        padding: Inset{left: 12 right: 12}
                        View{width: Fill height: Fill}
                        status_battery := Label{
                            width: Fit height: Fill align: Align{y: 0.5}
                            text: "Battery unavailable" draw_text +: {color: ShellText}
                        }
                    }
                    shell_content_scroll := ScrollYView{
                        width: Fill
                        height: Fill
                        scroll_bars.ignore_scroll_input: true
                        scroll_bars.scroll_bar_y.show_handle: false
                        main_content := View{
                        width: Fill
                        height: Fill
                        flow: Down
                        spacing: 8
                        padding: 16

                        // Zone A stays outside the independently scrolling app area.
                        header := View{
                            width: Fill
                            height: Fit
                            flow: Right
                            spacing: 8

                            View{
                                width: Fill
                                height: Fit
                                flow: Down
                                spacing: 2

                                // Glyphs of this size are worked out from their curves for every pixel. Without a
                                // graphics processor that costs more than the tiles below together, so the clock
                                // is kept as a picture and drawn anew only when it changes.
                                CachedView{
                                    width: Fill height: Fit
                                    time_label := ClockLink{
                                        text: "9:41 AM"
                                        draw_text +: {
                                            color: ShellText
                                            text_style: theme.font_regular{font_size: 64}
                                        }
                                    }
                                }
                                home_date := Label{
                                    width: Fill height: 24 text: ""
                                    draw_text +: {color: ShellText text_style: theme.font_regular{font_size: 15}}
                                }
                            }
                        }

                        app_workspace := View{
                            width: Fill
                            height: Fill
                            flow: Down
                            spacing: 8
                            padding: 16
                            visible: false

                            weather_app_panel := View{
                                width: Fill
                                height: Fill
                                flow: Down
                                spacing: 12
                                visible: false
                                Label{
                                    height: 38
                                    text: "WEATHER"
                                    draw_text +: {color: ShellText text_style: theme.font_bold{font_size: 22}}
                                }
                                Label{
                                    width: Fill
                                    height: Fit
                                    text: "Conditions are the latest observation from the nearest National Weather Service station (US ZIP codes). Enter a US ZIP code, or use your approximate location."
                                    draw_text +: {color: ShellText text_style: theme.font_regular{font_size: 13}}
                                }
                                weather_input := AppTextInput{
                                    width: Fill
                                    height: 50
                                    empty_text: "ZIP code, e.g. 97216"
                                    autocorrect: Disabled
                                    return_key_type: Done
                                }
                                weather_save_button := PhoneActionButton{text: "Save ZIP and refresh"}
                                weather_locate_button := PhoneActionButton{text: "Use my location"}
                                weather_app_status := Label{
                                    width: Fill
                                    height: Fill
                                    max_lines: 8
                                    text: "Loading weather..."
                                    draw_text +: {color: ShellText text_style: theme.font_regular{font_size: 14}}
                                }
                            }

                        }

                        courier_panel := View{
                            visible: false
                            width: Fill
                            height: Fill
                            flow: Down
                            spacing: 8
                            View{
                                width: Fill height: 32 flow: Right align: Align{y: 0.5}
                                Label{
                                    width: Fill height: Fit
                                    text: "TABULA COURIER"
                                    draw_text +: {color: RemusSecondary text_style: theme.font_bold{font_size: 16}}
                                }
                                courier_summary := Label{
                                    width: Fit height: Fit text: ""
                                    draw_text +: {color: RemusSecondary text_style: theme.font_regular{font_size: 10}}
                                }
                            }
                            courier_tabs := View{
                                width: Fill height: 48 flow: Right
                                courier_tab_inbox := SlateTab{text: "INBOX"}
                                courier_tab_calls := SlateTab{text: "CALLS"}
                                courier_tab_texts := SlateTab{text: "TEXTS"}
                                courier_tab_email := SlateTab{text: "EMAIL"}
                                courier_tab_people := SlateTab{text: "CONTACTS"}
                            }
                            View{
                                width: Fill height: Fit flow: Right
                                courier_back := SlateBack{visible: false}
                                courier_delete_thread := SlateTab{visible: false width: 80 text: "DELETE"}
                                courier_edit_person := SlateTab{visible: false width: 64 text: "EDIT"}
                                courier_call_person := SlateTab{visible: false width: 72 text: "CALL"}
                            }
                            courier_search_box := View{
                                width: Fill height: Fit
                                courier_search := CourierInput{
                                    width: Fill empty_text: "Search"
                                    autocorrect: Disabled
                                    return_key_type: Search
                                }
                            }
                            courier_notice := Label{
                                visible: false
                                width: Fill height: Fit max_lines: 5 text_overflow: Ellipsis
                                draw_text +: {color: SlateAmber text_style: theme.font_regular{font_size: 11}}
                            }
                            courier_unlock_box := View{
                                visible: false
                                width: Fill height: 48
                                courier_unlock := SlatePrimary{text: "UNLOCK EMAIL"}
                            }
                            courier_number_box := View{
                                visible: false
                                width: Fill height: Fit
                                courier_number := CourierInput{
                                    width: Fill empty_text: "Name or number"
                                    autocorrect: Disabled
                                    return_key_type: Next
                                }
                            }
                            courier_dialed := Label{
                                visible: false
                                width: Fill height: 96 padding: 12 max_lines: 2 text_overflow: Ellipsis
                                draw_text +: {color: ShellText text_style: theme.font_regular{font_size: 22}}
                            }
                            courier_call := View{
                                visible: false
                                width: Fill height: Fill flow: Down spacing: 8
                                View{
                                    width: Fill height: Fill flow: Down spacing: 4 padding: 12
                                    courier_call_state := Label{
                                        width: Fill height: Fit text: ""
                                        draw_text +: {color: SlateAmber text_style: theme.font_bold{font_size: 14}}
                                    }
                                    courier_call_name := Label{
                                        width: Fill height: Fit max_lines: 2 text_overflow: Ellipsis
                                        draw_text +: {color: ShellText text_style: theme.font_regular{font_size: 30}}
                                    }
                                    courier_call_number := Label{
                                        width: Fill height: Fit text: ""
                                        draw_text +: {color: RemusSecondary text_style: theme.font_regular{font_size: 14}}
                                    }
                                }
                                courier_call_tools := View{
                                    width: Fill height: 64 flow: Right spacing: 8
                                    courier_mute := SlateControl{height: Fill}
                                    courier_keypad_toggle := SlateControl{height: Fill}
                                    courier_speaker := SlateControl{height: Fill}
                                }
                            }
                            courier_keys := View{
                                visible: false
                                width: Fill height: Fill flow: Down spacing: 8
                                View{width: Fill height: Fill flow: Right spacing: 8
                                    key_1 := CourierKey{text: "1"} key_2 := CourierKey{text: "2"} key_3 := CourierKey{text: "3"}
                                }
                                View{width: Fill height: Fill flow: Right spacing: 8
                                    key_4 := CourierKey{text: "4"} key_5 := CourierKey{text: "5"} key_6 := CourierKey{text: "6"}
                                }
                                View{width: Fill height: Fill flow: Right spacing: 8
                                    key_7 := CourierKey{text: "7"} key_8 := CourierKey{text: "8"} key_9 := CourierKey{text: "9"}
                                }
                                View{width: Fill height: Fill flow: Right spacing: 8
                                    key_star := CourierKey{text: "*"} key_0 := CourierKey{text: "0"} key_hash := CourierKey{text: "#"}
                                }
                            }
                            courier_call_end := View{
                                visible: false
                                width: Fill height: 72 flow: Right spacing: 8
                                courier_hang_up := SlateControl{
                                    height: Fill text: "END CALL"
                                    draw_text +: {text_style: theme.font_bold{font_size: 14}}
                                    draw_bg +: {surface: uniform(#x7a2626) pressed: uniform(ShellHover)}
                                }
                                courier_answer := SlatePrimary{height: Fill text: "ANSWER"}
                            }
                            courier_dial_row := View{
                                visible: false
                                width: Fill height: 64 flow: Right spacing: 8
                                courier_plus := CourierKey{text: "+"}
                                courier_dial := SlatePrimary{height: Fill text: "CALL"}
                                courier_erase := CourierKey{text: "ERASE" draw_text +: {text_style: theme.font_bold{font_size: 11}}}
                            }
                            courier_write := View{
                                visible: false
                                width: Fill height: Fit flow: Down spacing: 0
                                courier_from := SlateTab{
                                    align: Align{x: 0.0 y: 0.5}
                                    padding: Inset{left: 6 right: 6}
                                    draw_text +: {text_style: theme.font_regular{font_size: 12}}
                                }
                                courier_to := CourierInput{
                                    width: Fill empty_text: "To"
                                    autocorrect: Disabled
                                    autocapitalize: None
                                    return_key_type: Next
                                }
                                courier_subject := CourierInput{width: Fill empty_text: "Subject" return_key_type: Next}
                            }
                            courier_person := View{
                                visible: false
                                width: Fill height: Fill flow: Down spacing: 0
                                person_name := CourierInput{width: Fill empty_text: "Name" autocorrect: Disabled return_key_type: Next}
                                person_phone := CourierInput{width: Fill empty_text: "Phone" autocorrect: Disabled return_key_type: Next}
                                person_other_phone := CourierInput{width: Fill empty_text: "Another phone" autocorrect: Disabled return_key_type: Next}
                                person_email := CourierInput{width: Fill empty_text: "Email" autocorrect: Disabled autocapitalize: None return_key_type: Next}
                                person_other_email := CourierInput{width: Fill empty_text: "Another email" autocorrect: Disabled autocapitalize: None return_key_type: Next}
                                person_note := CourierInput{width: Fill height: 96 is_multiline: true empty_text: "Note"}
                            }
                            courier_list := mod.widgets.SlateList{}
                            courier_body_box := View{
                                visible: false
                                width: Fill height: Fill
                                courier_body := CourierInput{
                                    width: Fill height: Fill
                                    is_multiline: true
                                    empty_text: "Write your email"
                                }
                            }
                            courier_empty := View{
                                visible: false
                                width: Fill height: Fill padding: 12 flow: Down spacing: 16
                                courier_empty_text := Label{
                                    width: Fill height: Fit
                                    draw_text +: {color: ShellText text_style: theme.font_regular{font_size: 13}}
                                }
                                courier_accounts := SlatePrimary{visible: false text: "OPEN ONLINE ACCOUNTS"}
                            }
                            courier_files_box := View{
                                visible: false
                                width: Fill height: 64
                                courier_files := mod.widgets.SlateList{}
                            }
                            courier_text_row := View{
                                visible: false
                                width: Fill height: 64 flow: Right spacing: 8
                                courier_text := CourierInput{
                                    width: Fill height: Fill
                                    is_multiline: true
                                    empty_text: "Text message (SMS)"
                                }
                                courier_send_text := SlatePrimary{width: 88 height: Fill text: "SEND"}
                            }
                            courier_mail_actions := View{
                                visible: false
                                width: Fill height: 48 flow: Right spacing: 8
                                courier_delete := SlateControl{height: Fill text: "DELETE" draw_text +: {text_style: theme.font_bold{font_size: 12}}}
                                courier_reply := SlatePrimary{text: "REPLY"}
                            }
                            courier_write_actions := View{
                                visible: false
                                width: Fill height: 48 flow: Right spacing: 8
                                courier_discard := SlateControl{height: Fill text: "DISCARD" draw_text +: {text_style: theme.font_bold{font_size: 12}}}
                                courier_attach := SlateControl{height: Fill text: "ATTACH" draw_text +: {text_style: theme.font_bold{font_size: 12}}}
                                courier_send_mail := SlatePrimary{text: "SEND"}
                            }
                            courier_person_actions := View{
                                visible: false
                                width: Fill height: 48 flow: Right spacing: 8
                                courier_cancel_person := SlateControl{height: Fill text: "CANCEL" draw_text +: {text_style: theme.font_bold{font_size: 12}}}
                                courier_save_person := SlatePrimary{text: "SAVE"}
                            }
                            courier_actions := View{
                                width: Fill height: 48 flow: Right spacing: 8
                                courier_clear_calls := SlateControl{visible: false height: Fill text: "CLEAR LIST" draw_text +: {text_style: theme.font_bold{font_size: 12}}}
                                courier_new_call := SlatePrimary{text: "+ CALL"}
                                courier_new_text := SlatePrimary{text: "+ TEXT"}
                                courier_new_mail := SlatePrimary{text: "+ EMAIL"}
                                courier_add_people := SlateControl{visible: false height: Fill text: "IMPORT" draw_text +: {text_style: theme.font_bold{font_size: 12}}}
                                courier_new_person := SlatePrimary{visible: false text: "+ CONTACT"}
                            }
                        }

                        zephyr_panel := View{
                            visible: false
                            width: Fill
                            height: Fill
                            flow: Down
                            spacing: 8
                            View{
                                width: Fill height: 32 flow: Right align: Align{y: 0.5}
                                Label{
                                    width: Fill height: Fit
                                    text: "TABULA ZEPHYR"
                                    draw_text +: {color: RemusSecondary text_style: theme.font_bold{font_size: 16}}
                                }
                                zephyr_summary := Label{
                                    width: Fit height: Fit text: ""
                                    draw_text +: {color: RemusSecondary text_style: theme.font_regular{font_size: 10}}
                                }
                            }
                            View{
                                width: Fill height: 48 flow: Right
                                zephyr_tab_tracks := SlateTab{text: "TRACKS"}
                                zephyr_tab_albums := SlateTab{text: "ALBUMS"}
                                zephyr_tab_artists := SlateTab{text: "ARTISTS"}
                            }
                            zephyr_group_back := SlateBack{visible: false}
                            zephyr_list := mod.widgets.SlateList{}
                            zephyr_empty := View{
                                visible: false
                                width: Fill height: Fill padding: 12
                                zephyr_empty_text := Label{
                                    width: Fill height: Fit
                                    text: "Looking for music…"
                                    draw_text +: {color: ShellText text_style: theme.font_regular{font_size: 13}}
                                }
                            }
                            zephyr_now := RoundedView{
                                visible: false
                                width: Fill height: Fit flow: Down spacing: 4
                                padding: Inset{left: 14 right: 14 top: 14 bottom: 6}
                                draw_bg +: {
                                    color: RemusPanel
                                    border_radius: 0
                                    border_size: 1
                                    border_color: ShellLine
                                }
                                zephyr_now_title := Label{
                                    width: Fill height: Fit max_lines: 1 text_overflow: Ellipsis
                                    draw_text +: {color: ShellText text_style: theme.font_bold{font_size: 15}}
                                }
                                zephyr_now_artist := Label{
                                    width: Fill height: Fit max_lines: 1 text_overflow: Ellipsis
                                    draw_text +: {color: RemusSecondary text_style: theme.font_regular{font_size: 12}}
                                }
                                zephyr_message := Label{
                                    visible: false
                                    width: Fill height: Fit max_lines: 2 text_overflow: Ellipsis
                                    draw_text +: {color: SlateAmber text_style: theme.font_regular{font_size: 11}}
                                }
                                zephyr_progress := SlateProgress{}
                                View{
                                    width: Fill height: Fit flow: Right
                                    zephyr_elapsed := Label{
                                        width: Fit height: Fit text: "0:00"
                                        draw_text +: {color: RemusSecondary text_style: theme.font_regular{font_size: 11}}
                                    }
                                    View{width: Fill height: 1}
                                    zephyr_length := Label{
                                        width: Fit height: Fit text: ""
                                        draw_text +: {color: RemusSecondary text_style: theme.font_regular{font_size: 11}}
                                    }
                                }
                                View{
                                    width: Fill height: 56 flow: Right
                                    zephyr_shuffle := SlateControl{text: "SHUFFLE\nOFF"}
                                    zephyr_previous := SlateControl{
                                        draw_bg +: {
                                            pixel: fn() {
                                                let sdf = Sdf2d.viewport(self.pos * self.rect_size)
                                                sdf.rect(0.0, 0.0, self.rect_size.x, self.rect_size.y)
                                                sdf.fill(mix(self.surface, self.pressed, self.down))
                                                let x = self.rect_size.x * 0.5
                                                let y = self.rect_size.y * 0.5
                                                sdf.move_to(x + 8.0, y + 9.0)
                                                sdf.line_to(x - 6.0, y)
                                                sdf.line_to(x + 8.0, y - 9.0)
                                                sdf.close_path()
                                                sdf.fill(self.ink)
                                                sdf.rect(x - 9.0, y - 9.0, 3.0, 18.0)
                                                sdf.fill(self.ink)
                                                return sdf.result
                                            }
                                        }
                                    }
                                    zephyr_play := SlatePlay{}
                                    zephyr_next := SlateControl{
                                        draw_bg +: {
                                            pixel: fn() {
                                                let sdf = Sdf2d.viewport(self.pos * self.rect_size)
                                                sdf.rect(0.0, 0.0, self.rect_size.x, self.rect_size.y)
                                                sdf.fill(mix(self.surface, self.pressed, self.down))
                                                let x = self.rect_size.x * 0.5
                                                let y = self.rect_size.y * 0.5
                                                sdf.move_to(x - 8.0, y - 9.0)
                                                sdf.line_to(x + 6.0, y)
                                                sdf.line_to(x - 8.0, y + 9.0)
                                                sdf.close_path()
                                                sdf.fill(self.ink)
                                                sdf.rect(x + 6.0, y - 9.0, 3.0, 18.0)
                                                sdf.fill(self.ink)
                                                return sdf.result
                                            }
                                        }
                                    }
                                    zephyr_repeat := SlateControl{text: "REPEAT\nOFF"}
                                }
                            }
                        }

                        almanac_panel := View{
                            visible: false
                            width: Fill
                            height: Fill
                            flow: Down
                            spacing: 8
                            almanac_header := View{
                                width: Fill height: 32 flow: Right align: Align{y: 0.5}
                                Label{
                                    width: Fill height: Fit
                                    text: "TABULA ALMANAC"
                                    draw_text +: {color: RemusSecondary text_style: theme.font_bold{font_size: 16}}
                                }
                                almanac_used := Label{
                                    width: Fit height: Fit text: ""
                                    draw_text +: {color: RemusSecondary text_style: theme.font_regular{font_size: 10}}
                                }
                            }
                            almanac_tabs := View{
                                width: Fill height: 48 flow: Right
                                almanac_tab_search := SlateTab{text: "SEARCH"}
                                almanac_tab_saved := SlateTab{text: "SAVED"}
                                almanac_tab_packs := SlateTab{text: "PACKS"}
                            }
                            almanac_back := SlateTab{
                                visible: false
                                align: Align{x: 0.0 y: 0.5}
                                padding: Inset{left: 12 right: 12}
                                draw_text +: {text_style: theme.font_bold{font_size: 13} text_overflow: Ellipsis}
                            }
                            almanac_search_box := View{
                                visible: false
                                width: Fill height: Fit flow: Right align: Align{y: 0.5}
                                almanac_words := CourierInput{
                                    width: Fill empty_text: "Search"
                                    autocorrect: Disabled
                                    return_key_type: Search
                                }
                                almanac_clear := SlateTab{visible: false width: 64 text: "CLEAR"}
                            }
                            almanac_note := SlateNote{max_lines: 5 text_overflow: Ellipsis}
                            almanac_list := mod.widgets.SlateList{visible: false}
                            almanac_page := mod.widgets.AlmanacPage{visible: false}
                            almanac_empty := ScrollYView{
                                width: Fill height: Fill padding: 12
                                almanac_empty_text := Label{
                                    width: Fill height: Fit max_lines: 60
                                    draw_text +: {color: ShellText text_style: theme.font_regular{font_size: 13}}
                                }
                            }
                            almanac_plan := ScrollYView{
                                visible: false
                                width: Fill height: Fill flow: Down spacing: 4
                                padding: Inset{top: 8 bottom: 8}
                                almanac_automatic := SlateControl{height: 48 text: "AUTOMATIC UPDATES: ON"}
                                almanac_planned := View{
                                    width: Fill height: Fit flow: Down spacing: 4
                                    almanac_every := SlateControl{height: 48 text: "CHECK EVERY WEEK"}
                                    almanac_weekday := SlateControl{height: 48 text: "ON SUNDAYS"}
                                    HourRow{
                                        almanac_earlier := HourButton{text: "−"}
                                        HourPlace{almanac_hour := HourLabel{}}
                                        almanac_later := HourButton{text: "+"}
                                    }
                                    almanac_fetch := SlateControl{height: 48 margin: Inset{top: 12} text: "DOWNLOAD: RIGHT AFTER THE CHECK"}
                                    almanac_fetch_time := HourRow{
                                        almanac_fetch_earlier := HourButton{text: "−"}
                                        HourPlace{almanac_fetch_hour := HourLabel{}}
                                        almanac_fetch_later := HourButton{text: "+"}
                                    }
                                }
                                almanac_plan_text := Label{
                                    width: Fill height: Fit padding: Inset{top: 14} max_lines: 16
                                    draw_text +: {color: RemusSecondary text_style: theme.font_regular{font_size: 12}}
                                }
                            }
                            almanac_updates := SlateTab{visible: false text: "UPDATES"}
                            almanac_delete := SlateControl{visible: false height: 48 text: "DELETE"}
                            almanac_main := SlatePrimary{visible: false}
                            almanac_reading_actions := View{
                                visible: false
                                width: Fill height: 48 flow: Right spacing: 4
                                almanac_contents := SlateControl{height: Fill text: "CONTENTS"}
                                almanac_save := SlateControl{height: Fill text: "SAVE"}
                                almanac_smaller := SlateControl{height: Fill text: "A −"}
                                almanac_larger := SlateControl{height: Fill text: "A +"}
                            }
                        }

                        abacus_panel := View{
                            visible: false
                            width: Fill
                            height: Fill
                            flow: Down
                            spacing: 6
                            View{
                                width: Fill height: 32 flow: Right align: Align{y: 0.5}
                                Label{
                                    width: Fill height: Fit
                                    text: "TABULA ABACUS"
                                    draw_text +: {color: RemusSecondary text_style: theme.font_bold{font_size: 16}}
                                }
                                abacus_mode := SlateControl{width: 112 height: 32 text: "GRAPHING"}
                            }
                            abacus_tabs := View{
                                visible: false
                                width: Fill height: 44 flow: Right
                                abacus_tab_home := SlateTab{height: Fill text: "HOME"}
                                abacus_tab_plots := SlateTab{height: Fill text: "Y ="}
                                abacus_tab_graph := SlateTab{height: Fill text: "GRAPH"}
                                abacus_tab_table := SlateTab{height: Fill text: "TABLE"}
                                abacus_tab_data := SlateTab{height: Fill text: "DATA"}
                            }
                            abacus_back := SlateBack{visible: false}
                            abacus_first := View{
                                visible: false
                                width: Fill height: 36 flow: Right
                                abacus_do_0 := SlateTab{height: Fill draw_text +: {text_style: theme.font_bold{font_size: 9}}}
                                abacus_do_1 := SlateTab{height: Fill draw_text +: {text_style: theme.font_bold{font_size: 9}}}
                                abacus_do_2 := SlateTab{height: Fill draw_text +: {text_style: theme.font_bold{font_size: 9}}}
                                abacus_do_3 := SlateTab{height: Fill draw_text +: {text_style: theme.font_bold{font_size: 9}}}
                                abacus_do_4 := SlateTab{height: Fill draw_text +: {text_style: theme.font_bold{font_size: 9}}}
                            }
                            abacus_note := SlateNote{max_lines: 4 text_overflow: Ellipsis}
                            abacus_readout := View{
                                visible: false
                                width: Fill height: 44 padding: Inset{left: 12 right: 12}
                                abacus_readout_text := Label{
                                    width: Fill height: Fit max_lines: 2
                                    draw_text +: {color: ShellText text_style: theme.font_regular{font_size: 11}}
                                }
                            }
                            abacus_tape_box := View{width: Fill height: Fill abacus_tape := mod.widgets.AbacusTape{}}
                            abacus_graph_box := View{visible: false width: Fill height: Fill abacus_graph := mod.widgets.AbacusGraph{}}
                            abacus_table_box := View{visible: false width: Fill height: Fill abacus_table := mod.widgets.AbacusTable{}}
                            abacus_list := mod.widgets.SlateList{visible: false}
                            abacus_empty := View{
                                visible: false
                                width: Fill height: Fill padding: 12
                                abacus_empty_text := Label{
                                    width: Fill height: Fit
                                    draw_text +: {color: RemusSecondary text_style: theme.font_regular{font_size: 13}}
                                }
                            }
                            abacus_second := View{
                                visible: false
                                width: Fill height: 44 flow: Right
                                abacus_do_5 := SlateTab{height: Fill draw_text +: {text_style: theme.font_bold{font_size: 9}}}
                                abacus_do_6 := SlateTab{height: Fill draw_text +: {text_style: theme.font_bold{font_size: 9}}}
                                abacus_do_7 := SlateTab{height: Fill draw_text +: {text_style: theme.font_bold{font_size: 9}}}
                                abacus_do_8 := SlateTab{height: Fill draw_text +: {text_style: theme.font_bold{font_size: 9}}}
                                abacus_do_9 := SlateTab{height: Fill draw_text +: {text_style: theme.font_bold{font_size: 9}}}
                            }
                            abacus_shown := View{
                                width: Fill height: 92 flow: Down padding: Inset{left: 12 right: 12}
                                View{
                                    width: Fill height: 24 flow: Right
                                    abacus_memory := Label{
                                        visible: false
                                        width: Fit height: Fit text: "M"
                                        draw_text +: {color: SlateAmber text_style: theme.font_bold{font_size: 13}}
                                    }
                                    View{width: Fill height: Fit align: Align{x: 1.0}
                                        abacus_running := Label{
                                            width: Fit height: Fit max_lines: 1
                                            draw_text +: {color: RemusSecondary text_style: theme.font_regular{font_size: 13}}
                                        }
                                    }
                                }
                                View{width: Fill height: 64 align: Align{x: 1.0 y: 0.5}
                                    abacus_display := Label{
                                        width: Fit height: Fit max_lines: 1
                                        draw_text +: {color: ShellText text_style: theme.font_regular{font_size: 34}}
                                    }
                                }
                            }
                            abacus_entry_box := View{
                                visible: false
                                width: Fill height: 66 flow: Down spacing: 4
                                View{width: Fill height: 46 abacus_entry := mod.widgets.AbacusEntry{}}
                                abacus_hint := Label{
                                    width: Fill height: 16 max_lines: 1 text_overflow: Ellipsis
                                    padding: Inset{left: 12 right: 12}
                                    draw_text +: {color: RemusSecondary text_style: theme.font_regular{font_size: 9}}
                                }
                            }
                            abacus_keys_box := View{width: Fill height: Fit abacus_keys := mod.widgets.AbacusKeys{}}
                        }

                        chronos_panel := View{
                            visible: false
                            width: Fill
                            height: Fill
                            flow: Down
                            spacing: 8
                            View{
                                width: Fill height: 32 flow: Right align: Align{y: 0.5}
                                Label{
                                    width: Fill height: Fit
                                    text: "TABULA CHRONOS"
                                    draw_text +: {color: RemusSecondary text_style: theme.font_bold{font_size: 16}}
                                }
                            }
                            chronos_tabs := View{
                                width: Fill height: 48 flow: Right
                                chronos_tab_calendar := SlateTab{text: "CALENDAR"}
                                chronos_tab_clocks := SlateTab{text: "CLOCKS"}
                                chronos_tab_alarms := SlateTab{text: "ALARMS"}
                                chronos_tab_timers := SlateTab{text: "TIMERS"}
                            }
                            chronos_back := SlateBack{visible: false draw_text +: {text_overflow: Ellipsis}}
                            chronos_note := SlateNote{max_lines: 5 text_overflow: Ellipsis}
                            chronos_month_bar := View{
                                visible: false
                                width: Fill height: 44 flow: Right spacing: 4
                                chronos_earlier := SlateControl{width: 56 height: Fill text: "‹" draw_text +: {text_style: theme.font_bold{font_size: 16}}}
                                chronos_month_name := SlateControl{height: Fill draw_text +: {text_style: theme.font_bold{font_size: 12}}}
                                chronos_later := SlateControl{width: 56 height: Fill text: "›" draw_text +: {text_style: theme.font_bold{font_size: 16}}}
                            }
                            chronos_month_box := View{visible: false width: Fill height: Fit chronos_month := mod.widgets.ChronosMonth{}}
                            chronos_modes := View{
                                visible: false
                                width: Fill height: 40 flow: Right spacing: 4
                                chronos_timer_mode := SlateTab{height: Fill text: "TIMER"}
                                chronos_watch_mode := SlateTab{height: Fill text: "STOPWATCH"}
                            }
                            chronos_here := View{
                                visible: false
                                width: Fill height: Fit flow: Down padding: Inset{top: 8 bottom: 8 left: 12}
                                chronos_here_time := Label{
                                    width: Fill height: Fit
                                    draw_text +: {color: ShellText text_style: theme.font_regular{font_size: 40}}
                                }
                                chronos_here_day := Label{
                                    width: Fill height: Fit
                                    draw_text +: {color: RemusSecondary text_style: theme.font_regular{font_size: 13}}
                                }
                            }
                            // The tenths repaint only this.
                            chronos_digits_box := View{
                                visible: false new_batch: true
                                width: Fill height: 150 align: Align{x: 0.5 y: 0.5}
                                show_bg: true draw_bg +: {color: RemusPanel}
                                chronos_digits := Label{
                                    width: Fit height: Fit
                                    draw_text +: {color: SlateAmber text_style: theme.font_regular{font_size: 46}}
                                }
                            }
                            chronos_dial_box := View{visible: false width: Fill height: Fit chronos_dial := mod.widgets.ChronosDial{}}
                            chronos_presets := View{
                                visible: false
                                width: Fill height: 44 flow: Right spacing: 4
                                chronos_preset_0 := SlateControl{height: Fill text: "1 MIN"}
                                chronos_preset_1 := SlateControl{height: Fill text: "3 MIN"}
                                chronos_preset_2 := SlateControl{height: Fill text: "5 MIN"}
                                chronos_preset_3 := SlateControl{height: Fill text: "10 MIN"}
                                chronos_preset_4 := SlateControl{height: Fill text: "30 MIN"}
                            }
                            chronos_timer_box := View{
                                visible: false width: Fill height: Fit
                                chronos_timer_name := CourierInput{width: Fill empty_text: "What the timer is for (optional)" return_key_type: Done}
                            }
                            chronos_city_box := View{
                                visible: false width: Fill height: Fit
                                chronos_city := CourierInput{width: Fill empty_text: "City" autocorrect: Disabled return_key_type: Search}
                            }
                            chronos_name_box := View{
                                visible: false width: Fill height: Fit
                                chronos_name := CourierInput{width: Fill empty_text: "Name, such as Work" return_key_type: Done}
                            }
                            chronos_link_box := View{
                                visible: false width: Fill height: Fit
                                chronos_link := CourierInput{width: Fill empty_text: "https:// or webcal:// link" autocorrect: Disabled autocapitalize: None return_key_type: Done}
                            }
                            chronos_event := ScrollYView{
                                visible: false
                                width: Fill height: Fill flow: Down spacing: 12 padding: 12
                                chronos_event_title := Label{
                                    width: Fill height: Fit
                                    draw_text +: {color: ShellText text_style: theme.font_bold{font_size: 20}}
                                }
                                chronos_event_text := Label{
                                    width: Fill height: Fit
                                    draw_text +: {color: ShellText text_style: theme.font_regular{font_size: 13 line_spacing: 1.35}}
                                }
                                chronos_event_map := SlateControl{height: 48 text: "SHOW IN COMPASS"}
                                chronos_event_link := SlateControl{height: 48 text: "OPEN LINK"}
                            }
                            chronos_edit := ScrollYView{
                                visible: false
                                width: Fill height: Fill flow: Down spacing: 4
                                chronos_title := CourierInput{width: Fill empty_text: "Title" return_key_type: Next}
                                chronos_place := CourierInput{width: Fill empty_text: "Place" return_key_type: Next}
                                chronos_about := CourierInput{width: Fill empty_text: "Notes" is_multiline: true}
                                chronos_all_day := SlateControl{height: 48 margin: Inset{top: 8}}
                                View{width: Fill height: 48 flow: Right spacing: 4
                                    chronos_from_day := SlateControl{height: Fill}
                                    chronos_from_time := SlateControl{width: 120 height: Fill}
                                }
                                View{width: Fill height: 48 flow: Right spacing: 4
                                    chronos_to_day := SlateControl{height: Fill}
                                    chronos_to_time := SlateControl{width: 120 height: Fill}
                                }
                                chronos_repeat := SlateControl{height: 48 margin: Inset{top: 8}}
                                chronos_until := SlateControl{height: 48}
                                chronos_remind := SlateControl{height: 48}
                                chronos_event_calendar := SlateControl{height: 48}
                            }
                            chronos_alarm := ScrollYView{
                                visible: false
                                width: Fill height: Fill flow: Down spacing: 4
                                View{width: Fill height: 48 flow: Right
                                    chronos_day_0 := SlateTab{}
                                    chronos_day_1 := SlateTab{}
                                    chronos_day_2 := SlateTab{}
                                    chronos_day_3 := SlateTab{}
                                    chronos_day_4 := SlateTab{}
                                    chronos_day_5 := SlateTab{}
                                    chronos_day_6 := SlateTab{}
                                }
                                chronos_alarm_days := Label{
                                    width: Fill height: Fit padding: Inset{left: 12 top: 6 bottom: 10}
                                    draw_text +: {color: RemusSecondary text_style: theme.font_regular{font_size: 12}}
                                }
                                chronos_alarm_name := CourierInput{width: Fill empty_text: "What the alarm is for (optional)" return_key_type: Done}
                                chronos_snooze := SlateControl{height: 48 margin: Inset{top: 8}}
                                chronos_skip := SlateControl{height: 48}
                                chronos_alarm_delete := SlateControl{height: 48}
                            }
                            chronos_list := mod.widgets.SlateList{visible: false}
                            chronos_empty := View{
                                width: Fill height: Fill padding: 12
                                chronos_empty_text := Label{
                                    width: Fill height: Fit
                                    draw_text +: {color: RemusSecondary text_style: theme.font_regular{font_size: 13}}
                                }
                            }
                            chronos_day_actions := View{
                                visible: false
                                width: Fill height: 48 flow: Right spacing: 4
                                chronos_calendars := SlateControl{width: 120 height: Fill text: "CALENDARS"}
                                chronos_new_event := SlatePrimary{height: Fill text: "NEW EVENT"}
                            }
                            chronos_event_actions := View{
                                visible: false
                                width: Fill height: 48 flow: Right spacing: 4
                                chronos_event_delete := SlateControl{height: Fill text: "DELETE"}
                                chronos_event_edit := SlateControl{height: Fill text: "CHANGE"}
                            }
                            chronos_shift := View{
                                visible: false
                                width: Fill height: 48 flow: Right spacing: 4
                                chronos_shift_back := SlateControl{height: Fill text: "− 1 HOUR"}
                                chronos_shift_now := SlateControl{height: Fill text: "NOW"}
                                chronos_shift_on := SlateControl{height: Fill text: "+ 1 HOUR"}
                            }
                            chronos_clock_actions := View{
                                visible: false
                                width: Fill height: 48 flow: Right spacing: 4
                                chronos_clock_up := SlateControl{height: Fill text: "MOVE UP"}
                                chronos_clock_remove := SlateControl{height: Fill text: "REMOVE"}
                            }
                            chronos_calendar_actions := View{
                                visible: false
                                width: Fill height: Fit flow: Down spacing: 4
                                View{width: Fill height: 48 flow: Right spacing: 4
                                    chronos_new_calendar := SlateControl{height: Fill text: "NEW CALENDAR"}
                                    chronos_subscribe := SlateControl{height: Fill text: "FOLLOW A LINK"}
                                }
                                View{width: Fill height: 48 flow: Right spacing: 4
                                    chronos_accounts := SlateControl{height: Fill text: "ONLINE ACCOUNTS"}
                                    chronos_synchronize := SlateControl{height: Fill text: "SYNCHRONIZE NOW"}
                                }
                                chronos_week := SlateControl{height: 48}
                            }
                            chronos_found_to := SlateControl{visible: false height: 48}
                            chronos_forever := SlateControl{visible: false height: 48 text: "WITHOUT END"}
                            chronos_three := View{
                                visible: false
                                width: Fill height: 56 flow: Right spacing: 4
                                chronos_left := SlateControl{height: Fill}
                                chronos_middle := SlateControl{height: Fill}
                                chronos_right := SlateControl{height: Fill}
                            }
                            chronos_main := SlatePrimary{visible: false}
                        }

                        compass_panel := View{
                            visible: false
                            width: Fill
                            height: Fill
                            flow: Down
                            compass_back := SlateBack{visible: false}
                            compass_field := View{
                                width: Fill height: 48 flow: Right align: Align{y: 0.5} spacing: 8
                                compass_words := CourierInput{
                                    width: Fill empty_text: "Where to?"
                                    autocorrect: Disabled
                                    return_key_type: Search
                                }
                                compass_more := SlateTab{width: 64 text: "MORE"}
                            }
                            compass_kinds := View{
                                visible: false
                                width: Fill height: 48 flow: Right
                                compass_kind_fuel := SlateTab{text: "FUEL"}
                                compass_kind_charge := SlateTab{text: "CHARGE"}
                                compass_kind_food := SlateTab{text: "FOOD"}
                                compass_kind_parking := SlateTab{text: "PARKING"}
                            }
                            compass_kinds_more := View{
                                visible: false
                                width: Fill height: 48 flow: Right
                                compass_kind_shop := SlateTab{text: "SHOPS"}
                                compass_kind_cash := SlateTab{text: "CASH"}
                                compass_kind_pharmacy := SlateTab{text: "PHARMACY"}
                                compass_kind_toilet := SlateTab{text: "TOILETS"}
                            }
                            compass_time := View{
                                visible: false
                                width: Fill height: 48 flow: Right spacing: 4
                                margin: Inset{top: 8}
                                compass_earlier := SlateControl{width: 64 height: Fill text: "−" draw_text +: {text_style: theme.font_regular{font_size: 18}}}
                                compass_when := SlateControl{height: Fill text: "LEAVE NOW"}
                                compass_later := SlateControl{width: 64 height: Fill text: "+" draw_text +: {text_style: theme.font_regular{font_size: 18}}}
                            }
                            compass_note := SlateNote{margin: Inset{top: 6 bottom: 6} max_lines: 5 text_overflow: Ellipsis}
                            compass_banner := View{
                                visible: false
                                width: Fill height: Fit flow: Right align: Align{y: 0.5} spacing: 12
                                padding: Inset{top: 4 bottom: 8}
                                compass_arrow := CompassArrow{}
                                View{
                                    width: Fill height: Fit flow: Down
                                    compass_far := Label{
                                        width: Fill height: Fit max_lines: 1
                                        draw_text +: {color: SlateAmber text_style: theme.font_bold{font_size: 20}}
                                    }
                                    compass_what := Label{
                                        width: Fill height: Fit max_lines: 2 text_overflow: Ellipsis
                                        draw_text +: {color: ShellText text_style: theme.font_bold{font_size: 14}}
                                    }
                                    compass_after := Label{
                                        width: Fill height: Fit max_lines: 1 text_overflow: Ellipsis
                                        draw_text +: {color: RemusSecondary text_style: theme.font_regular{font_size: 11}}
                                    }
                                    compass_lanes := View{
                                        visible: false
                                        width: Fill height: Fit flow: Right spacing: 14
                                        margin: Inset{top: 4}
                                        compass_lane_0 := CompassLane{}
                                        compass_lane_1 := CompassLane{}
                                        compass_lane_2 := CompassLane{}
                                        compass_lane_3 := CompassLane{}
                                        compass_lane_4 := CompassLane{}
                                        compass_lane_5 := CompassLane{}
                                        compass_lane_6 := CompassLane{}
                                        compass_lane_7 := CompassLane{}
                                    }
                                }
                            }
                            compass_stage := View{
                                visible: false
                                width: Fill height: Fill flow: Overlay
                                compass_map := mod.widgets.CompassMap{}
                                View{
                                    width: Fill height: Fill align: Align{x: 1.0 y: 1.0}
                                    padding: Inset{right: 12 bottom: 28}
                                    View{
                                        width: 52 height: Fit flow: Down spacing: 4
                                        compass_closer := SlateControl{height: 52 text: "+" draw_text +: {text_style: theme.font_regular{font_size: 20}}}
                                        compass_farther := SlateControl{height: 52 text: "−" draw_text +: {text_style: theme.font_regular{font_size: 20}}}
                                        compass_locate := SlateControl{height: 52 text: "ME" draw_text +: {text_style: theme.font_bold{font_size: 11}}}
                                    }
                                }
                                View{
                                    width: Fill height: Fill align: Align{x: 0.0 y: 1.0}
                                    padding: Inset{left: 12 bottom: 44}
                                    compass_speed := View{
                                        visible: false
                                        width: 64 height: Fit flow: Down align: Align{x: 0.5} padding: Inset{top: 6 bottom: 6}
                                        show_bg: true
                                        draw_bg +: {surface: uniform(RemusPanel) pixel: fn() {return self.surface}}
                                        compass_speed_now := Label{
                                            width: Fit height: Fit text: "0"
                                            draw_text +: {color: ShellText text_style: theme.font_bold{font_size: 19}}
                                        }
                                        compass_speed_limit := Label{
                                            width: Fit height: Fit text: ""
                                            draw_text +: {color: RemusSecondary text_style: theme.font_bold{font_size: 9}}
                                        }
                                    }
                                }
                                View{
                                    width: Fill height: Fill align: Align{x: 0.0 y: 1.0}
                                    View{
                                        width: Fit height: Fit padding: Inset{left: 8 right: 8 top: 4 bottom: 4}
                                        show_bg: true
                                        draw_bg +: {surface: uniform(ShellBg) pixel: fn() {return self.surface}}
                                        Label{
                                            width: Fit height: Fit text: "© OpenMapTiles  © OpenStreetMap contributors"
                                            draw_text +: {color: RemusSecondary text_style: theme.font_regular{font_size: 8}}
                                        }
                                    }
                                }
                            }
                            compass_card := View{
                                visible: false
                                width: Fill height: Fit flow: Down spacing: 4
                                padding: Inset{top: 10 bottom: 8}
                                compass_title := Label{
                                    width: Fill height: Fit max_lines: 2 text_overflow: Ellipsis
                                    draw_text +: {color: ShellText text_style: theme.font_bold{font_size: 15}}
                                }
                                compass_detail := Label{
                                    width: Fill height: Fit max_lines: 2 text_overflow: Ellipsis
                                    margin: Inset{bottom: 4}
                                    draw_text +: {color: RemusSecondary text_style: theme.font_regular{font_size: 11}}
                                }
                                compass_offer := View{
                                    visible: false
                                    width: Fill height: 48 flow: Right align: Align{y: 0.5} spacing: 4
                                    compass_offer_text := Label{
                                        width: Fill height: Fit max_lines: 2 text_overflow: Ellipsis
                                        draw_text +: {color: SlateAmber text_style: theme.font_bold{font_size: 12}}
                                    }
                                    compass_take := SlatePrimary{width: 104 height: Fill text: "TAKE IT"}
                                    compass_refuse := SlateControl{width: 64 height: Fill text: "NO"}
                                }
                                compass_ways := View{
                                    visible: false
                                    width: Fill height: 44 flow: Right
                                    compass_way_0 := SlateTab{height: Fill}
                                    compass_way_1 := SlateTab{height: Fill}
                                    compass_way_2 := SlateTab{height: Fill}
                                }
                                compass_modes := View{
                                    width: Fill height: 48 flow: Right
                                    compass_car := SlateTab{text: "DRIVE"}
                                    compass_bike := SlateTab{text: "CYCLE"}
                                    compass_foot := SlateTab{text: "WALK"}
                                    compass_ride := SlateTab{text: "TRANSIT"}
                                }
                                compass_add := SlatePrimary{visible: false text: "ADD AS A STOP"}
                                compass_reach := View{
                                    visible: false
                                    width: Fill height: 48 flow: Right spacing: 4
                                    compass_board := SlateControl{height: Fill text: "DEPARTURES"}
                                    compass_call := SlateControl{height: Fill text: "CALL"}
                                    compass_web := SlateControl{height: Fill text: "WEBSITE"}
                                }
                                compass_place_actions := View{
                                    width: Fill height: 48 flow: Right spacing: 4
                                    compass_save := SlateControl{height: Fill text: "SAVE"}
                                    compass_share := SlateControl{height: Fill text: "SHARE"}
                                    compass_from := SlateControl{height: Fill text: "START HERE"}
                                }
                                compass_journey_actions := View{
                                    visible: false
                                    width: Fill height: 48 flow: Right spacing: 4
                                    compass_legs := SlatePrimary{height: Fill text: "DETAILS"}
                                }
                                compass_way_actions := View{
                                    visible: false
                                    width: Fill height: 48 flow: Right spacing: 4
                                    compass_steps := SlateControl{height: Fill text: "STEPS"}
                                    compass_stops := SlateControl{height: Fill text: "STOPS"}
                                    compass_options_button := SlateControl{height: Fill text: "OPTIONS"}
                                    compass_go := SlatePrimary{height: Fill text: "START"}
                                }
                                compass_drive_actions := View{
                                    visible: false
                                    width: Fill height: 48 flow: Right spacing: 4
                                    compass_mute := SlateControl{height: Fill text: "MUTE"}
                                    compass_overview := SlateControl{height: Fill text: "OVERVIEW"}
                                    compass_stop_add := SlateControl{height: Fill text: "ADD STOP"}
                                    compass_eta := SlateControl{height: Fill text: "SHARE"}
                                    compass_end := SlateControl{height: Fill text: "END"}
                                }
                            }
                            compass_list := mod.widgets.SlateList{visible: false}
                            compass_empty := ScrollYView{
                                visible: false
                                width: Fill height: Fill padding: 12
                                compass_empty_text := Label{
                                    width: Fill height: Fit max_lines: 60
                                    draw_text +: {color: ShellText text_style: theme.font_regular{font_size: 13}}
                                }
                            }
                            compass_key_box := View{
                                visible: false
                                width: Fill height: Fit
                                margin: Inset{bottom: 8}
                                compass_key := CourierInput{
                                    width: Fill empty_text: "TomTom key"
                                    autocapitalize: None
                                    autocorrect: Disabled
                                }
                            }
                            compass_options := View{
                                visible: false
                                width: Fill height: Fill flow: Down spacing: 4
                                padding: Inset{top: 8 bottom: 8}
                                compass_tolls := SlateControl{height: 48 text: "AVOID TOLLS: OFF"}
                                compass_motorways := SlateControl{height: 48 text: "AVOID MOTORWAYS: OFF"}
                                compass_ferries := SlateControl{height: 48 text: "AVOID FERRIES: OFF"}
                            }
                            compass_stop_actions := View{
                                visible: false
                                width: Fill height: 48 flow: Right spacing: 4
                                margin: Inset{bottom: 4}
                                compass_up := SlateControl{height: Fill text: "EARLIER"}
                                compass_down := SlateControl{height: Fill text: "LATER"}
                                compass_remove := SlateControl{height: Fill text: "REMOVE"}
                                compass_order := SlateControl{height: Fill text: "BEST ORDER"}
                            }
                            compass_settings := ScrollYView{
                                visible: false
                                width: Fill height: Fill flow: Down spacing: 4
                                padding: Inset{top: 8 bottom: 8}
                                compass_online := SlateControl{height: 48 text: "LIVE MAP AND SEARCH: ON"}
                                compass_maps := SlateControl{height: 48 text: "REGIONS FOR OFFLINE USE"}
                                compass_parked := SlateControl{height: 48 text: "I PARKED HERE"}
                                compass_traffic := SlateControl{height: 48 text: "LIVE TRAFFIC: OFF"}
                                compass_units := SlateControl{height: 48 text: "DISTANCES: KILOMETRES"}
                                compass_voice := SlateControl{height: 48 text: "SPOKEN DIRECTIONS: ON"}
                                compass_light := SlateControl{height: 48 text: "MAP: DARK"}
                                compass_north := SlateControl{height: 48 text: "ON THE WAY: AHEAD IS UP"}
                                compass_forget := SlateControl{height: 48 text: "FORGET THE PARTS I LOOKED AT"}
                                Label{
                                    width: Fill height: Fit padding: Inset{top: 12} max_lines: 20
                                    text: "The live map asks servers, as any map app does. OpenFreeMap learns which part of the map you look at, Photon what you search for and roughly where, Overpass which place you tap, FOSSGIS where a way begins and ends, and Transitous the same for a journey by public transport. They also see your internet address, and Transitous gets the address of this project, as its volunteers ask for a contact. Live traffic is off until you enter a key, and then tells TomTom the way that you drive.

Parts of the map that you have seen stay on this phone, so that they are there without a connection. Your exact position and what you searched for are never written down.

With LIVE MAP AND SEARCH off, nobody is asked, and Compass uses only the regions that you have downloaded.

Map data © OpenStreetMap contributors, under the Open Database License; mistakes can be mended at openstreetmap.org/fixthemap. Map: openfreemap.org, © OpenMapTiles. Ways: Valhalla at FOSSGIS. Search: Photon by komoot. Timetables: transitous.org/sources. Traffic © TomTom."
                                    draw_text +: {color: RemusSecondary text_style: theme.font_regular{font_size: 11}}
                                }
                            }
                            compass_delete := SlateControl{visible: false height: 48 margin: Inset{bottom: 4} text: "DELETE"}
                            compass_main := SlatePrimary{visible: false margin: Inset{bottom: 8}}
                        }

                        beacon_panel := View{
                            visible: false
                            width: Fill
                            height: Fill
                            flow: Down
                            View{
                                width: Fill height: 48 flow: Right align: Align{y: 0.5} spacing: 8
                                beacon_plain := Label{
                                    visible: false
                                    width: Fit height: Fit text: "NOT SECURE"
                                    draw_text +: {color: SlateAmber text_style: theme.font_bold{font_size: 9}}
                                }
                                beacon_words := CourierInput{
                                    width: Fill empty_text: "Address or search"
                                    autocapitalize: None
                                    autocorrect: Disabled
                                    return_key_type: Go
                                }
                                beacon_reload := SlateTab{visible: false width: 64 text: "RELOAD"}
                            }
                            beacon_progress := View{
                                width: Fill height: 2
                                show_bg: true
                                draw_bg +: {
                                    progress: uniform(0.0)
                                    ink: uniform(SlateAmber)
                                    track: uniform(ShellLine)
                                    pixel: fn() {
                                        if self.pos.x < self.progress {
                                            return self.ink
                                        }
                                        return self.track
                                    }
                                }
                            }
                            beacon_note := SlateNote{margin: Inset{top: 6 bottom: 6} max_lines: 5 text_overflow: Ellipsis}
                            beacon_offer := View{
                                visible: false
                                width: Fill height: 48 flow: Right align: Align{y: 0.5} spacing: 4
                                beacon_offer_text := Label{
                                    width: Fill height: Fit max_lines: 2 text_overflow: Ellipsis
                                    draw_text +: {color: SlateAmber text_style: theme.font_regular{font_size: 11}}
                                }
                                beacon_yes := SlateControl{width: 72 height: 40 text: "SAVE"}
                                beacon_no := SlateControl{width: 64 height: 40 text: "NO"}
                            }
                            // The web page lies on this.
                            beacon_surface := View{visible: false width: Fill height: Fill margin: Inset{left: -16 right: -16}}
                            beacon_list := mod.widgets.SlateList{visible: false}
                            beacon_reader := mod.widgets.AlmanacPage{visible: false}
                            beacon_empty := View{
                                width: Fill height: Fill padding: 12
                                beacon_empty_text := Label{
                                    width: Fill height: Fit max_lines: 20
                                    draw_text +: {color: ShellText text_style: theme.font_regular{font_size: 13}}
                                }
                            }
                            beacon_site := ScrollYView{
                                visible: false
                                width: Fill height: Fill flow: Down spacing: 4
                                padding: Inset{top: 8 bottom: 8}
                                beacon_of_site := View{
                                    width: Fill height: Fit flow: Down spacing: 4
                                    beacon_site_name := Label{
                                        width: Fill height: Fit padding: Inset{top: 4 bottom: 6}
                                        draw_text +: {color: ShellText text_style: theme.font_bold{font_size: 14}}
                                    }
                                    beacon_save := SlateControl{height: 48 text: "SAVE THIS PAGE"}
                                    beacon_blocking := SlateControl{height: 48 text: "BLOCK ADS AND TRACKERS: ON"}
                                    beacon_scripts := SlateControl{height: 48 text: "SCRIPTS: ON"}
                                    beacon_keep := SlateControl{height: 48 text: "STAY SIGNED IN: OFF"}
                                }
                                Label{
                                    width: Fill height: Fit padding: Inset{top: 14 bottom: 6}
                                    text: "EVERY SITE"
                                    draw_text +: {color: RemusSecondary text_style: theme.font_bold{font_size: 11}}
                                }
                                View{
                                    width: Fill height: 48 flow: Right spacing: 4 align: Align{x: 0.5 y: 0.5}
                                    beacon_smaller := SlateControl{height: Fill text: "A −"}
                                    View{
                                        width: 72 height: Fill align: Align{x: 0.5 y: 0.5}
                                        beacon_zoom := Label{
                                            width: Fit height: Fit text: ""
                                            draw_text +: {color: RemusSecondary text_style: theme.font_regular{font_size: 12}}
                                        }
                                    }
                                    beacon_larger := SlateControl{height: Fill text: "A +"}
                                }
                                beacon_engine := SlateControl{height: 48 text: "SEARCH WITH: DUCKDUCKGO"}
                                beacon_forget := SlateControl{height: 48 text: "FORGET EVERYTHING NOW"}
                                beacon_lists := Label{
                                    width: Fill height: Fit padding: Inset{top: 10} max_lines: 6
                                    draw_text +: {color: RemusSecondary text_style: theme.font_regular{font_size: 11}}
                                }
                            }
                            beacon_insecure := SlateControl{visible: false height: 48 margin: Inset{bottom: 8} text: "OPEN WITHOUT A SECURE CONNECTION"}
                            beacon_main := SlatePrimary{visible: false margin: Inset{bottom: 8}}
                            View{
                                width: Fill height: 48 flow: Right
                                beacon_back := SlateTab{text: "←"}
                                beacon_forward := SlateTab{text: "→"}
                                beacon_read := SlateTab{text: "READ"}
                                beacon_pages := SlateTab{text: "PAGES"}
                                beacon_menu := SlateTab{text: "MORE"}
                            }
                        }

                        vision_panel := View{
                            visible: false
                            clip_x: false
                            width: Fill
                            height: Fill
                            flow: Down
                            spacing: 8
                            vision_library := View{
                                width: Fill height: Fill flow: Down spacing: 8
                                View{
                                    width: Fill height: 32 flow: Right align: Align{y: 0.5}
                                    Label{
                                        width: Fill height: Fit
                                        text: "TABULA VISION"
                                        draw_text +: {color: RemusSecondary text_style: theme.font_bold{font_size: 16}}
                                    }
                                    vision_summary := Label{
                                        width: Fit height: Fit text: ""
                                        draw_text +: {color: RemusSecondary text_style: theme.font_regular{font_size: 10}}
                                    }
                                }
                                View{
                                    width: Fill height: 48 flow: Right
                                    vision_tab_all := SlateTab{text: "ALL"}
                                    vision_tab_photos := SlateTab{text: "PHOTOS"}
                                    vision_tab_videos := SlateTab{text: "VIDEOS"}
                                    vision_tab_albums := SlateTab{text: "ALBUMS"}
                                }
                                vision_album_back := SlateBack{visible: false}
                                vision_note := SlateNote{}
                                vision_grid := mod.widgets.VisionGrid{}
                                vision_empty := View{
                                    visible: false
                                    width: Fill height: Fill padding: 12
                                    vision_empty_text := Label{
                                        width: Fill height: Fit
                                        draw_text +: {color: ShellText text_style: theme.font_regular{font_size: 13}}
                                    }
                                }
                                vision_camera := SlatePrimary{text: "CAMERA"}
                                vision_empty_trash := SlateControl{visible: false height: 48 draw_text +: {text_style: theme.font_bold{font_size: 12}}}
                            }
                            vision_look := View{
                                visible: false
                                clip_x: false
                                width: Fill height: Fill flow: Down spacing: 8
                                vision_back := SlateBack{}
                                // Pictures reach the edges of the screen.
                                vision_stage := mod.widgets.VisionStage{margin: Inset{left: -16 right: -16}}
                                vision_view_note := SlateNote{}
                                vision_film := View{
                                    visible: false
                                    width: Fill height: Fit flow: Down
                                    vision_progress := SlateProgress{draw_bg +: {surface: uniform(ShellBg)}}
                                    View{
                                        width: Fill height: Fit flow: Right
                                        vision_elapsed := Label{
                                            width: Fit height: Fit text: "0:00"
                                            draw_text +: {color: RemusSecondary text_style: theme.font_regular{font_size: 11}}
                                        }
                                        View{width: Fill height: 1}
                                        vision_length := Label{
                                            width: Fit height: Fit text: ""
                                            draw_text +: {color: RemusSecondary text_style: theme.font_regular{font_size: 11}}
                                        }
                                    }
                                }
                                vision_detail := Label{
                                    width: Fill height: Fit max_lines: 1 text_overflow: Ellipsis
                                    draw_text +: {color: RemusSecondary text_style: theme.font_regular{font_size: 10}}
                                }
                                vision_actions := View{
                                    width: Fill height: 56 flow: Right spacing: 4
                                    vision_email := SlateControl{text: "EMAIL"}
                                    vision_restore := SlateControl{visible: false text: "RESTORE"}
                                    vision_turn := SlateControl{text: "TURN"}
                                    vision_play := SlatePlay{visible: false}
                                    vision_sound := SlateControl{visible: false text: "SOUND\nON"}
                                    vision_delete := SlateControl{text: "DELETE"}
                                }
                            }
                            vision_lens := View{
                                visible: false
                                clip_x: false
                                width: Fill height: Fill flow: Down spacing: 8
                                View{
                                    width: Fill height: 48 flow: Overlay
                                    vision_lens_back := SlateBack{text: "←  Camera"}
                                    View{
                                        width: Fill height: Fill align: Align{x: 1.0 y: 0.5} padding: Inset{right: 12}
                                        vision_lens_time := Label{
                                            width: Fit height: Fit
                                            draw_text +: {color: SlateAmber text_style: theme.font_bold{font_size: 12}}
                                        }
                                    }
                                }
                                vision_finder := mod.widgets.VisionStage{margin: Inset{left: -16 right: -16}}
                                vision_lens_note := SlateNote{}
                                View{
                                    width: Fill height: 48 flow: Right
                                    vision_photo_mode := SlateTab{text: "PHOTO"}
                                    vision_video_mode := SlateTab{text: "VIDEO"}
                                }
                                View{
                                    width: Fill height: 72 flow: Right spacing: 4
                                    vision_last := SlateControl{height: Fill}
                                    vision_shutter := SlateControl{
                                        height: Fill
                                        draw_bg +: {
                                            filming: uniform(0.0)
                                            recording: uniform(0.0)
                                            ready: uniform(0.0)
                                            faint: uniform(ShellLine)
                                            amber: uniform(SlateAmber)
                                            pixel: fn() {
                                                let sdf = Sdf2d.viewport(self.pos * self.rect_size)
                                                sdf.rect(0.0, 0.0, self.rect_size.x, self.rect_size.y)
                                                sdf.fill(mix(self.surface, self.pressed, self.down))
                                                let x = self.rect_size.x * 0.5
                                                let y = self.rect_size.y * 0.5
                                                sdf.circle(x, y, 28.0)
                                                sdf.stroke(mix(self.faint, self.ink, self.ready), 2.0)
                                                if self.recording > 0.5 {
                                                    sdf.rect(x - 10.0, y - 10.0, 20.0, 20.0)
                                                } else if self.filming > 0.5 {
                                                    sdf.circle(x, y, 12.0)
                                                } else {
                                                    sdf.circle(x, y, 23.0)
                                                }
                                                sdf.fill(mix(self.faint, self.amber, self.ready))
                                                return sdf.result
                                            }
                                        }
                                    }
                                    vision_flip := SlateControl{height: Fill}
                                }
                            }
                        }

                        // Everything in it is a way into Chronos.
                        calendar_panel := View{width: Fill height: 112 chronos_zone := mod.widgets.ChronosZone{height: Fill}}

                        utility_title := Label{
                            height: 24
                            text: "SLATES"
                            draw_text +: {
                                color: ShellText
                                text_style: theme.font_bold{font_size: 11}
                            }
                        }
                        // The list is drawn in a batch of its own. A list that moves asks everything in its batch
                        // to be drawn anew, and in the page's batch that would be the kept clock too.
                        apps_frame := View{
                            width: Fill height: Fill
                            new_batch: true
                            apps_scroll := ScrollYView{
                                width: Fill
                                height: Fill
                                flow: Down
                                spacing: 8
                                clip_y: true
                                scroll_bars.scroll_bar_y.show_handle: false
                                scroll_bars.scroll_bar_y.mouse_drag_children: true
                                utility_status := Label{
                                    width: Fill
                                    height: Fit
                                    max_lines: 8
                                    text: ""
                                    draw_text +: {
                                        color: ShellText
                                        text_style: theme.font_regular{font_size: 10}
                                    }
                                }
                                first_run := View{
                                    visible: false
                                    width: Fill height: Fit flow: Down spacing: 8
                                    Label{width: Fill height: Fit text: "WELCOME TO TABULA"}
                                    Label{
                                        width: Fill height: Fit max_lines: 20
                                        text: "Before relying on this device, verify the date and time zone, secure account access, and connect to a trusted network in Settings. Phone hardware and emergency calls are not yet verified. No settings are changed automatically."
                                    }
                                    first_run_status := Label{width: Fill height: Fit max_lines: 8 text: ""}
                                    first_run_settings := PhoneActionButton{text: "Open Settings"}
                                    first_run_continue := PhoneActionButton{text: "I have read this"}
                                }
                                home_slates := View{
                                    width: Fill height: Fit flow: Down spacing: 8
                                    courier_slate := View{width: Fill height: 180 flow: Overlay
                                        slate_courier := SlateCommunication{text: "COURIER\nCalls, texts,\nemail and contacts"}
                                        IconPlace{courier_icon := SlateIcon{}}
                                    }
                                    slate_ambient := View{width: Fill height: 180 flow: Right spacing: 8
                                        slate_weather := SlateTile{
                                            text: "WEATHER\nLoading..."
                                            draw_bg +: {color: uniform(SlateSteel) color_hover: uniform(SlateSteel) color_down: uniform(SlateSteel) color_focus: uniform(SlateSteel)}
                                        }
                                        View{width: Fill height: Fill flow: Overlay
                                            slate_audio := SlateTile{
                                                text: "ZEPHYR\nMusic"
                                                draw_bg +: {color: uniform(SlateSteel) color_hover: uniform(SlateSteel) color_down: uniform(SlateSteel) color_focus: uniform(SlateSteel)}
                                            }
                                            IconPlace{
                                                align: Align{x: 1.0 y: 1.0} padding: Inset{right: 10 bottom: 6}
                                                zephyr_icon := SlateIcon{width: 116 height: 116}
                                            }
                                        }
                                    }
                                    View{width: Fill height: 96 flow: Overlay
                                        slate_remus := SlateCommunication{text: "REMUS"}
                                        IconPlace{remus_icon := SlateIcon{width: 80 height: 80}}
                                    }
                                    View{
                                        width: Fill height: 144 flow: Overlay
                                        slate_settings := SlateTile{text: "SETTINGS"}
                                        // Over the button, which still gets every tap.
                                        View{
                                            width: Fill height: Fill flow: Down spacing: 12
                                            padding: Inset{left: 14 right: 14 top: 44 bottom: 0}
                                            View{
                                                width: Fill height: Fit flow: Right spacing: 8
                                                radio_wifi := RadioState{name +: {text: "Wi-Fi"}}
                                                radio_signal := RadioState{name +: {text: "Signal"}}
                                                radio_data := RadioState{name +: {text: "Mobile data"}}
                                                radio_roaming := RadioState{name +: {text: "Roaming"}}
                                            }
                                            View{
                                                width: Fill height: Fit flow: Right spacing: 8
                                                radio_bluetooth := RadioState{name +: {text: "Bluetooth"}}
                                                radio_nfc := RadioState{name +: {text: "NFC"}}
                                                radio_airplane := RadioState{name +: {text: "Airplane mode"}}
                                                View{width: Fill height: 1}
                                            }
                                        }
                                    }
                                    View{width: Fill height: 176 flow: Right spacing: 8
                                        View{width: Fill height: Fill flow: Overlay
                                            slate_beacon := PassiveSlate{text: "BEACON\nPrivate web"}
                                            IconPlace{align: Align{x: 1.0 y: 1.0} padding: Inset{right: 10 bottom: 6} beacon_icon := SlateIcon{width: 96 height: 96}}
                                        }
                                        View{width: Fill height: Fill flow: Overlay
                                            slate_almanac := PassiveSlate{text: "ALMANAC\nOffline"}
                                            IconPlace{align: Align{x: 1.0 y: 1.0} padding: Inset{right: 10 bottom: 6} almanac_icon := SlateIcon{width: 96 height: 96}}
                                        }
                                    }
                                    View{width: Fill height: 132 flow: Overlay
                                        slate_compass := PassiveSlate{width: Fill height: Fill text: "COMPASS\nMaps and directions"}
                                        IconPlace{compass_icon := SlateIcon{width: 112 height: 112}}
                                    }
                                    View{width: Fill height: 176 flow: Right spacing: 8
                                        View{width: Fill height: Fill flow: Overlay
                                            slate_chronos := PassiveSlate{text: "CHRONOS\nCalendar, alarms"}
                                            IconPlace{align: Align{x: 1.0 y: 1.0} padding: Inset{right: 10 bottom: 6} chronos_icon := SlateIcon{width: 96 height: 96}}
                                        }
                                        View{width: Fill height: Fill flow: Overlay
                                            slate_abacus := PassiveSlate{text: "ABACUS\nCalculator"}
                                            IconPlace{align: Align{x: 1.0 y: 1.0} padding: Inset{right: 10 bottom: 6} abacus_icon := SlateIcon{width: 96 height: 96}}
                                        }
                                    }
                                    vision_slate := View{width: Fill height: 180 flow: Overlay
                                        slate_gallery := PassiveSlate{text: "VISION\nPhotos & videos"}
                                        IconPlace{vision_icon := SlateIcon{}}
                                    }
                                    slate_all_apps := PassiveSlate{height: 56 text: "ALL APPS  →"}
                                }
                                    power_settings := View{
                                        visible: false
                                        width: Fill height: Fit flow: Down spacing: 8
                                        Label{width: Fill height: Fit text: "SETTINGS"}
                                        battery_percentage_toggle := PhoneActionButton{text: "Battery percentage: Off"}
                                        system_settings := PhoneActionButton{text: "GNOME Settings"}
                                        settings_refresh := PhoneActionButton{text: "Refresh hardware status"}
                                        settings_result := Label{width: Fill height: Fit max_lines: 80 text: "Actions require supported drivers and authorized system services."}
                                        Label{width: Fill height: Fit text: "WI-FI"}
                                        View{width: Fill height: 48 flow: Right spacing: 8
                                            wifi_on := PhoneActionButton{text: "On"}
                                            wifi_off := PhoneActionButton{text: "Off"}
                                            wifi_scan := PhoneActionButton{text: "Scan"}
                                        }
                                        settings_ssid := AppTextInput{width: Fill empty_text: "Network name (SSID) from Scan"}
                                        settings_wifi_password := AppTextInput{width: Fill is_password: true empty_text: "WPA password (blank for saved / open network)"}
                                        View{width: Fill height: 48 flow: Right spacing: 8
                                            wifi_connect := PhoneActionButton{text: "Connect"}
                                            wifi_disconnect := PhoneActionButton{text: "Disconnect"}
                                        }
                                        wifi_answer := SettingsAnswer{}
                                        Label{width: Fill height: Fit text: "BLUETOOTH"}
                                        View{width: Fill height: 48 flow: Right spacing: 8
                                            bluetooth_on := PhoneActionButton{text: "On"}
                                            bluetooth_off := PhoneActionButton{text: "Off"}
                                            bluetooth_scan := PhoneActionButton{text: "Scan"}
                                        }
                                        settings_bluetooth_address := AppTextInput{width: Fill empty_text: "Paired device address (AA:BB:CC:DD:EE:FF)"}
                                        View{width: Fill height: 48 flow: Right spacing: 8
                                            bluetooth_connect := PhoneActionButton{text: "Connect"}
                                            bluetooth_disconnect := PhoneActionButton{text: "Disconnect"}
                                        }
                                        bluetooth_pairing := PhoneActionButton{text: "Pair devices (PIN confirmation)"}
                                        bluetooth_answer := SettingsAnswer{}
                                        Label{width: Fill height: Fit text: "EMAIL ACCOUNTS"}
                                        email_accounts := PhoneActionButton{text: "Online accounts (browser sign-in)"}
                                        accounts_answer := SettingsAnswer{}
                                        Label{width: Fill height: Fit text: "CELLULAR / SIM"}
                                        View{width: Fill height: 48 flow: Right spacing: 8
                                            cellular_on := PhoneActionButton{text: "Radio on"}
                                            cellular_off := PhoneActionButton{text: "Radio off"}
                                        }
                                        cellular_answer := SettingsAnswer{}
                                        Label{width: Fill height: Fit text: "MOBILE DATA"}
                                        Label{width: Fill height: Fit max_lines: 4 text: "Used only without Wi-Fi, and never while roaming. Your carrier may charge for it."}
                                        View{width: Fill height: 48 flow: Right spacing: 8
                                            data_on := PhoneActionButton{text: "On"}
                                            data_off := PhoneActionButton{text: "Off"}
                                        }
                                        data_answer := SettingsAnswer{}
                                        settings_apn := AppTextInput{width: Fill empty_text: "Carrier APN (only if On does not work)"}
                                        Label{width: Fill height: Fit text: "DISPLAY / AUDIO"}
                                        settings_brightness := AppTextInput{width: Fill empty_text: "Brightness percent (1-100)"}
                                        brightness_apply := PhoneActionButton{text: "Set brightness"}
                                        settings_volume := AppTextInput{width: Fill empty_text: "Speaker volume percent (0-100)"}
                                        volume_apply := PhoneActionButton{text: "Set volume"}
                                        View{width: Fill height: 48 flow: Right spacing: 8
                                            speaker_mute := PhoneActionButton{text: "Toggle speaker mute"}
                                            mic_mute := PhoneActionButton{text: "Toggle mic mute"}
                                        }
                                        display_answer := SettingsAnswer{}
                                        Label{width: Fill height: Fit text: "DEVICE POWER"}
                                        View{width: Fill height: 84 flow: Right spacing: 8
                                            restart_device := UtilityTile{text: "Restart"}
                                            shutdown_device := UtilityTile{text: "Shut down"}
                                        }
                                        power_status := Label{width: Fill height: Fit text: "Choose an action. Unsaved work may be lost."}
                                        View{width: Fill height: 84 flow: Right spacing: 8
                                            confirm_power := UtilityTile{text: "Confirm"}
                                            cancel_power := UtilityTile{text: "Cancel"}
                                        }
                                        Label{width: Fill height: Fit text: "HARDWARE STATUS"}
                                        hardware_status := Label{width: Fill height: Fit max_lines: 100 text: "Hardware status has not been read."}
                                    }
                                app_tiles := View{visible: false width: Fill height: Fit flow: Down spacing: 8
                                View{width: Fill height: 68 flow: Right spacing: 12
                                    courier_button := UtilityTile{text: "COURIER"}
                                    browser_button := UtilityTile{text: "BEACON"}
                                    camera_button := UtilityTile{text: "CAMERA"}
                                }
                                View{width: Fill height: 68 flow: Right spacing: 12
                                    photos_button := UtilityTile{text: "VISION"}
                                    maps_button := UtilityTile{text: "COMPASS"}
                                    music_button := UtilityTile{text: "ZEPHYR"}
                                }
                                View{width: Fill height: 68 flow: Right spacing: 12
                                    chronos_button := UtilityTile{text: "CHRONOS"}
                                    weather_button := UtilityTile{text: "WEATHER"}
                                    files_button := UtilityTile{text: "FILES"}
                                }
                                View{width: Fill height: 68 flow: Right spacing: 12
                                    notes_button := UtilityTile{text: "NOTES"}
                                    calculator_button := UtilityTile{text: "ABACUS"}
                                    settings_button := UtilityTile{text: "SETTINGS"}
                                }
                                View{width: Fill height: 68 flow: Right spacing: 12
                                    almanac_button := UtilityTile{text: "ALMANAC"}
                                    View{width: Fill height: Fill}
                                    View{width: Fill height: Fill}
                                }
                                Label{
                                    width: Fill height: Fit max_lines: 8
                                    text: "Home shows the weather of the old app, whose data is separate from GNOME Weather."
                                }
                                View{width: Fill height: 68 flow: Right spacing: 12
                                    legacy_weather := UtilityTile{text: "OLD WEATHER"}
                                }
                                legacy_settings := UtilityTile{text: "TABULA HARDWARE / POWER"}
                                }
                            }
                        }

                    }
                    }
                    native_reader_panel := View{
                        width: Fill
                        height: Fill
                        flow: Down
                        spacing: 0
                        padding: 0
                        visible: false
                        native_app_surface := View{
                            width: Fill
                            height: Fill
                        }
                        native_app_status := Label{visible: false width: Fill height: Fit max_lines: 4 text: ""}
                    }

                    keyboard_panel := View{
                        // The keyboard has a window of its own here, and tells how high.
                        width: Fill
                        height: 318
                        visible: false
                    }
                    keyboard_toolbar := View{
                        width: Fill height: 48 flow: Right spacing: 4
                        keyboard_back := PhoneActionButton{grab_key_focus: false width: 56 text: "Back" draw_text +: {text_style: theme.font_regular{font_size: 11}}}
                        navigation_title := Label{width: Fill height: Fill align: Align{x: 0.5 y: 0.5} text: "Home" draw_text +: {color: ShellText text_style: theme.font_regular{font_size: 11}}}
                        keyboard_home := PhoneActionButton{grab_key_focus: false width: 56 text: "Home" draw_text +: {text_style: theme.font_regular{font_size: 11}}}
                        keyboard_toggle := PhoneActionButton{grab_key_focus: false width: 72 text: "Keyboard" draw_text +: {text_style: theme.font_regular{font_size: 11}}}
                        keyboard_hide := PhoneActionButton{grab_key_focus: false width: 54 text: "Hide" draw_text +: {text_style: theme.font_regular{font_size: 11}}}
                    }
                }
            }
        }
    }
}

struct AppsReveal {
    frame: NextFrame,
    target: f64,
    closed_height: f64,
    attempts: u8,
}

#[derive(Script, ScriptHook)]
pub struct App {
    #[live]
    ui: WidgetRef,
    #[rust]
    pending_power: Option<power::PowerAction>,
    #[rust]
    clock_tick: Option<Timer>,
    #[rust]
    keyboard: InputState,
    #[rust]
    keyboard_tick: Option<Timer>,
    #[rust]
    apps_reveal: Option<AppsReveal>,
    #[rust]
    press: Press,
    #[rust]
    keys: Keyboard,
    #[rust]
    weather_zip: String,
    #[rust]
    weather_place: String,
    #[rust]
    weather_ticks: u32,
    #[rust]
    weather_offline: bool,
    #[rust]
    clock_minute: Option<(u32, u32)>,
    #[rust]
    calendar_day: Option<(i32, u32, u32)>,
    #[rust]
    current_screen: AppScreen,
    #[rust]
    navigation_gestures: NavigationGestureTracker,
    #[rust]
    store: Option<DataStore>,
    #[rust]
    chronos: Chronos,
    #[rust]
    abacus: Abacus,
    #[rust]
    native_apps: NativeApps,
    /// The app on screen was asked to close then, and may refuse.
    #[rust]
    close_asked: Option<Instant>,
    #[rust]
    zephyr: Zephyr,
    #[rust]
    vision: Vision,
    #[rust]
    almanac: Almanac,
    #[rust]
    compass: Compass,
    #[rust]
    beacon: Beacon,
    #[rust]
    courier: Courier,
    /// Where Back leads from Vision and from contained apps.
    #[rust]
    origins: Origins,
    #[rust]
    hardware_settings: HardwareSettings,
    #[rust]
    battery_ticks: u32,
    #[rust]
    battery_last_error: Option<String>,
    #[rust]
    battery_display: Option<(f32, battery::Band)>,
    #[rust]
    show_battery_percentage: bool,
    #[rust]
    app_usage: Option<AppUsage>,
    /// The apps in the order that their tiles have on screen.
    #[rust]
    tiles: Vec<(&'static str, &'static str, &'static str)>,
    #[rust]
    pending_app_usage: Option<(&'static str, &'static str)>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum AppScreen {
    #[default]
    Home,
    Abacus,
    Chronos,
    Weather,
    Zephyr,
    Vision,
    Almanac,
    Compass,
    Beacon,
    Courier,
    NativeReader,
}

impl AppScreen {
    /// These are part of the shell. They have lists that scroll by themselves.
    fn is_own_app(self) -> bool {
        matches!(self, Self::Abacus | Self::Chronos | Self::Zephyr | Self::Vision | Self::Almanac | Self::Compass | Self::Beacon | Self::Courier)
    }
}

/// How long a contained app may take to close until it seems to have refused.
const CLOSE_NOTICE: Duration = Duration::from_secs(5);

/// Makepad would also compute a second picture of each letter, which its shader does not use.
/// It takes a helper thread long, and most of the room that the letters have.
fn draw_plain_letters(cx: &mut Cx) {
    CxDraw::lazy_construct_fonts(cx);
    let fonts = cx.get_global::<Rc<RefCell<Fonts>>>().clone();
    fonts.borrow_mut().set_outline_rasterization_mode(OutlineRasterizationMode::Sdf);
}

fn first_run_needed(state: Option<&str>) -> Result<bool, &'static str> {
    match state {
        None => Ok(true),
        Some("complete") => Ok(false),
        Some(_) => Err("Invalid first-run state; review this guidance and acknowledge it again."),
    }
}

fn battery_percentage_setting(state: Option<&str>) -> Result<bool, &'static str> {
    match state {
        None | Some("false") => Ok(false),
        Some("true") => Ok(true),
        Some(_) => Err("Invalid battery percentage setting."),
    }
}

fn twelve_hours(hour: u32) -> (u32, &'static str) {
    let half = if hour < 12 { "AM" } else { "PM" };
    (if hour % 12 == 0 { 12 } else { hour % 12 }, half)
}

fn format_clock_time(hour: u32, minute: u32) -> String {
    let (hour, half) = twelve_hours(hour);
    format!("{hour}:{minute:02} {half}")
}

fn format_home_clock(hour: u32, minute: u32) -> String {
    format!("{}:{minute:02}", twelve_hours(hour).0)
}

fn home_slate_size(width: f64) -> f64 {
    ((width - 40.0) / 2.0).max(0.0)
}

/// Where a part of the page is, in the pixels of the window.
fn pixels(ui: &WidgetRef, cx: &mut Cx, id: &[LiveId]) -> keyboard::Bounds {
    let area = ui.widget(cx, id).area();
    let rect = area.rect(cx);
    let dpi = cx.get_dpi_factor_of(&area);
    (
        (rect.pos.x * dpi).round() as i32,
        (rect.pos.y * dpi).round() as i32,
        (rect.size.x * dpi).round().max(0.0) as u32,
        (rect.size.y * dpi).round().max(0.0) as u32,
    )
}

/// Home says this until a service answers.
const WEATHER_OFFLINE: &str = "Weather\nOffline";
const WEATHER_REQUESTS: [LiveId; 5] = [
    live_id!(weather_geocode),
    live_id!(weather_points),
    live_id!(weather_stations),
    live_id!(weather_forecast),
    live_id!(weather_locate),
];

/// Weather is checked every half hour, or often enough to notice a new network.
fn weather_due(seconds: u32, offline: bool) -> bool {
    seconds >= if offline { 30 } else { 1800 }
}

fn format_slate_weather(text: &str) -> String {
    format!("WEATHER\n{}", text.strip_prefix("Weather\n").unwrap_or(text))
}

impl App {
    fn refresh_navigation_clock(&mut self, cx: &mut Cx) {
        let now = makepad_civil_time::local_now();
        let text = if self.current_screen == AppScreen::Home
            && !self.ui.widget(cx, ids!(power_settings)).visible()
        {
            "Home".to_string()
        } else {
            format_clock_time(now.hour, now.minute)
        };
        self.ui.label(cx, ids!(navigation_title)).set_text(cx, &text);
    }

    fn refresh_battery_preference(&mut self, cx: &mut Cx) {
        self.ui.widget(cx, ids!(system_status)).set_visible(cx, self.show_battery_percentage);
        self.ui.button(cx, ids!(battery_percentage_toggle)).set_text(
            cx, if self.show_battery_percentage { "Battery percentage: On" } else { "Battery percentage: Off" });
        self.update_battery_bar(cx);
    }

    fn store(&self) -> Result<&DataStore, String> {
        self.store.as_ref().ok_or_else(|| "Persistent app storage is unavailable.".to_string())
    }

    fn refresh_app_tiles(&mut self, cx: &mut Cx) {
        self.tiles = self.app_usage.clone().unwrap_or_default().ordered();
        for (slot, (_, _, label)) in home_app_slots().into_iter().zip(&self.tiles) {
            self.ui.button(cx, slot).set_text(cx, label);
        }
    }

    fn record_app_usage(&mut self, id: &str) -> Result<(), String> {
        let usage = self
            .app_usage
            .as_ref()
            .ok_or("App usage data is unavailable.")?;
        let mut updated = usage.clone();
        updated.record(id)?;
        let serialized = serde_json::to_string(&updated.0)
            .map_err(|error| format!("Cannot encode app usage: {error}"))?;
        self.store()?
            .save_state("app-usage", &serialized)
            .map_err(|error| format!("Cannot save app usage: {error}"))?;
        self.app_usage = Some(updated);
        Ok(())
    }

    /// Another page comes on screen. No field that is out of sight keeps the keyboard.
    fn put_keyboard_away(&mut self, cx: &mut Cx) {
        cx.set_key_focus(Area::Empty);
        self.keyboard = InputState::default();
        self.keyboard_layout(cx);
    }

    /// A contained app would cover any other page.
    fn hide_native_app(&mut self) {
        if let Err(error) = self.native_apps.hide() {
            log!("mobile-os-shell: {error}");
        }
    }

    fn show_home(&mut self, cx: &mut Cx) {
        self.hide_native_app();
        self.put_keyboard_away(cx);
        self.origins.clear();
        self.refresh_app_tiles(cx);
        self.pending_power = None;
        self.ui
            .widget(cx, ids!(power_settings))
            .set_visible(cx, false);
        self.ui.widget(cx, ids!(app_tiles)).set_visible(cx, false);
        self.ui.widget(cx, ids!(home_slates)).set_visible(cx, true);
        self.ui.button(cx, ids!(slate_all_apps)).set_text(cx, "ALL APPS  →");
        self.apps_reveal = None;
        self.current_screen = AppScreen::Home;
        self.ui
            .widget(cx, ids!(native_reader_panel))
            .set_visible(cx, false);
        self.ui
            .widget(cx, ids!(shell_content_scroll))
            .set_visible(cx, true);
        self.ui.widget(cx, ids!(header)).set_visible(cx, true);
        self.ui
            .widget(cx, ids!(calendar_panel))
            .set_visible(cx, true);
        self.ui.widget(cx, ids!(utility_title)).set_visible(cx, true);
        self.ui.widget(cx, ids!(apps_frame)).set_visible(cx, true);
        self.ui
            .widget(cx, ids!(app_workspace))
            .set_visible(cx, false);
        self.ui.widget(cx, ids!(zephyr_panel)).set_visible(cx, false);
        self.ui.widget(cx, ids!(vision_panel)).set_visible(cx, false);
        self.ui.widget(cx, ids!(almanac_panel)).set_visible(cx, false);
        self.ui.widget(cx, ids!(abacus_panel)).set_visible(cx, false);
        self.ui.widget(cx, ids!(chronos_panel)).set_visible(cx, false);
        self.ui.widget(cx, ids!(compass_panel)).set_visible(cx, false);
        self.ui.widget(cx, ids!(beacon_panel)).set_visible(cx, false);
        self.ui.widget(cx, ids!(courier_panel)).set_visible(cx, false);
        self.refresh_zephyr_slate(cx);
        self.courier.leave();
        self.refresh_vision_slate(cx);
        self.refresh_almanac_slate(cx);
        self.chronos.show_zone(cx, &self.ui);
        self.refresh_compass_slate(cx);
        self.refresh_beacon_slate(cx);
        self.refresh_courier_slate(cx);
        let mut scroll = self.ui.widget(cx, ids!(shell_content_scroll));
        script_apply_eval!(cx, scroll, {scroll_bars.ignore_scroll_input: true});
        scroll.set_scroll_pos(cx, dvec2(0.0, 0.0));
        // The page that was here before can be far longer than Home.
        self.ui
            .widget(cx, ids!(apps_scroll))
            .set_scroll_pos(cx, Vec2d::default());
        self.ui.label(cx, ids!(navigation_title)).set_text(cx, "Home");
        self.ui.redraw(cx);
    }

    /// The app list opens below the edge of the screen. Once it has been laid out,
    /// scroll its heading to the top so its tiles can be tapped straight away.
    fn start_apps_reveal(&mut self, cx: &mut Cx) -> Option<AppsReveal> {
        let scroll = self.ui.view(cx, ids!(apps_scroll));
        let extent = scroll.scroll_extent()?;
        let heading = self.ui.widget(cx, ids!(slate_all_apps)).area().rect(cx);
        Some(AppsReveal {
            frame: cx.new_next_frame(),
            target: extent.pos.y + heading.pos.y - scroll.area().rect(cx).pos.y,
            closed_height: extent.total.y,
            attempts: 0,
        })
    }

    fn continue_apps_reveal(&mut self, cx: &mut Cx, event: &Event) {
        let Some(mut reveal) = self.apps_reveal.take_if(|reveal| {
            reveal.frame.is_event(event).is_some()
        }) else {
            return;
        };
        let scroll = self.ui.view(cx, ids!(apps_scroll));
        if scroll.scroll_extent().is_some_and(|extent| extent.total.y > reveal.closed_height) {
            scroll.set_scroll_pos(cx, dvec2(0.0, reveal.target));
        } else if reveal.attempts < 30 {
            reveal.attempts += 1;
            reveal.frame = cx.new_next_frame();
            self.apps_reveal = Some(reveal);
        }
    }

    fn show_workspace(&mut self, cx: &mut Cx, screen: AppScreen) {
        if screen != AppScreen::NativeReader {
            self.hide_native_app();
        }
        // Another contained app is another page too.
        if screen != self.current_screen || screen == AppScreen::NativeReader {
            self.put_keyboard_away(cx);
        }
        self.ui
            .widget(cx, ids!(shell_content_scroll))
            .set_visible(cx, screen != AppScreen::NativeReader);
        self.current_screen = screen;
        self.ui.widget(cx, ids!(power_settings)).set_visible(cx, false);
        self.ui.widget(cx, ids!(header)).set_visible(cx, false);
        self.ui
            .widget(cx, ids!(calendar_panel))
            .set_visible(cx, false);
        self.ui.widget(cx, ids!(utility_title)).set_visible(cx, false);
        self.ui.widget(cx, ids!(apps_frame)).set_visible(cx, false);
        self.ui
            .widget(cx, ids!(app_workspace))
            .set_visible(cx, !screen.is_own_app());
        self.ui
            .widget(cx, ids!(zephyr_panel))
            .set_visible(cx, screen == AppScreen::Zephyr);
        self.ui
            .widget(cx, ids!(vision_panel))
            .set_visible(cx, screen == AppScreen::Vision);
        self.ui
            .widget(cx, ids!(almanac_panel))
            .set_visible(cx, screen == AppScreen::Almanac);
        self.ui
            .widget(cx, ids!(abacus_panel))
            .set_visible(cx, screen == AppScreen::Abacus);
        self.ui
            .widget(cx, ids!(chronos_panel))
            .set_visible(cx, screen == AppScreen::Chronos);
        self.ui
            .widget(cx, ids!(compass_panel))
            .set_visible(cx, screen == AppScreen::Compass);
        self.ui
            .widget(cx, ids!(beacon_panel))
            .set_visible(cx, screen == AppScreen::Beacon);
        self.ui
            .widget(cx, ids!(courier_panel))
            .set_visible(cx, screen == AppScreen::Courier);
        let mut scroll = self.ui.widget(cx, ids!(shell_content_scroll));
        let fixed = screen.is_own_app();
        script_apply_eval!(cx, scroll, {scroll_bars.ignore_scroll_input: #(fixed)});
        self.refresh_navigation_clock(cx);
        for (id, visible) in [
            (ids!(weather_app_panel), screen == AppScreen::Weather),
            (ids!(native_reader_panel), screen == AppScreen::NativeReader),
        ] {
            self.ui.widget(cx, id).set_visible(cx, visible);
        }
    }

    fn open_zephyr(&mut self, cx: &mut Cx) {
        if let Err(error) = self.record_app_usage("music") {
            log!("mobile-os-shell: {error}");
        }
        self.show_workspace(cx, AppScreen::Zephyr);
        self.zephyr.open(cx, &self.ui);
        self.ui.redraw(cx);
    }

    fn refresh_zephyr_slate(&mut self, cx: &mut Cx) {
        let text = self.zephyr.slate();
        // The name of a song needs the room of the picture.
        let strength = if text.lines().count() > 2 { 0.3 } else { 1.0 };
        self.ui.image(cx, ids!(zephyr_icon)).set_uniform(cx, live_id!(strength), &[strength]);
        self.ui.button(cx, ids!(slate_audio)).set_text(cx, &text);
    }

    fn poll_zephyr(&mut self, cx: &mut Cx) {
        let open = self.current_screen == AppScreen::Zephyr;
        if self.zephyr.poll(cx, &self.ui, self.store.as_ref(), open) {
            self.refresh_zephyr_slate(cx);
        }
    }

    /// Puts Vision on screen. `open` chooses its page and gets the folder for its own files.
    fn show_vision(
        &mut self,
        cx: &mut Cx,
        open: impl FnOnce(&mut Vision, &mut Cx, &WidgetRef, &Path) -> Result<(), String>,
    ) -> Result<(), String> {
        let data = self.store()?.root().to_path_buf();
        open(&mut self.vision, cx, &self.ui, &data)?;
        self.show_workspace(cx, AppScreen::Vision);
        self.ui.redraw(cx);
        Ok(())
    }

    fn refresh_vision_slate(&mut self, cx: &mut Cx) {
        let text = self.vision.slate();
        self.ui.button(cx, ids!(slate_gallery)).set_text(cx, &text);
    }

    fn open_almanac(&mut self, cx: &mut Cx) -> Result<(), String> {
        let data = self.store()?.root().to_path_buf();
        self.show_workspace(cx, AppScreen::Almanac);
        self.almanac.open(cx, &self.ui, &data);
        self.ui.redraw(cx);
        Ok(())
    }

    fn refresh_almanac_slate(&mut self, cx: &mut Cx) {
        let text = self.almanac.slate();
        self.ui.button(cx, ids!(slate_almanac)).set_text(cx, &text);
    }

    fn poll_almanac(&mut self, cx: &mut Cx) {
        if self.almanac.poll(cx, &self.ui) {
            self.refresh_almanac_slate(cx);
        }
    }

    fn open_abacus(&mut self, cx: &mut Cx) -> Result<(), String> {
        let data = self.store()?.root().to_path_buf();
        self.show_workspace(cx, AppScreen::Abacus);
        self.abacus.open(cx, &self.ui, &data);
        self.ui.redraw(cx);
        Ok(())
    }

    fn open_chronos(&mut self, cx: &mut Cx, entry: Entry) {
        self.show_workspace(cx, AppScreen::Chronos);
        self.chronos.open(cx, &self.ui, entry);
        self.ui.redraw(cx);
    }

    /// Opens Chronos from Home.
    fn enter_chronos(&mut self, cx: &mut Cx, entry: Entry) {
        if let Err(error) = self.record_app_usage("chronos") {
            log!("mobile-os-shell: {error}");
        }
        self.origins.clear();
        self.open_chronos(cx, entry);
    }

    fn poll_chronos(&mut self, cx: &mut Cx) {
        if self.chronos.poll(cx, &self.ui) && self.current_screen == AppScreen::Home {
            self.chronos.show_zone(cx, &self.ui);
        }
        self.grant_chronos_wishes(cx);
        if self.chronos.is_wanted() {
            if self.current_screen != AppScreen::Chronos {
                let place = self.place(cx);
                self.origins.opened_from(place);
            }
            self.open_chronos(cx, Entry::Stay);
        }
    }

    fn grant_chronos_wishes(&mut self, cx: &mut Cx) {
        open_links(self.chronos.take_errands());
        if self.chronos.wants_accounts() {
            if let Err(error) = self.open_client_app(cx, "online-accounts", Some(Origin::Chronos)) {
                self.chronos.say(format!("Online accounts unavailable: {error}"));
                self.open_chronos(cx, Entry::Stay);
            }
        }
    }

    fn open_compass(&mut self, cx: &mut Cx) -> Result<(), String> {
        let data = self.store()?.root().to_path_buf();
        self.show_workspace(cx, AppScreen::Compass);
        self.compass.open(cx, &self.ui, &data);
        self.ui.redraw(cx);
        Ok(())
    }

    fn refresh_compass_slate(&mut self, cx: &mut Cx) {
        let text = self.compass.slate();
        self.ui.button(cx, ids!(slate_compass)).set_text(cx, &text);
    }

    fn poll_compass(&mut self, cx: &mut Cx) {
        if self.compass.poll(cx, &self.ui) {
            self.refresh_compass_slate(cx);
        }
        open_links(self.compass.take_errands());
        if self.compass.is_wanted() {
            if self.current_screen != AppScreen::Compass {
                let place = self.place(cx);
                self.origins.opened_from(place);
            }
            if let Err(error) = self.open_compass(cx) {
                log!("mobile-os-shell: Compass: {error}");
            }
        }
    }

    fn open_beacon(&mut self, cx: &mut Cx) {
        self.show_workspace(cx, AppScreen::Beacon);
        self.beacon.open(cx, &self.ui);
        self.ui.redraw(cx);
    }

    fn refresh_beacon_slate(&mut self, cx: &mut Cx) {
        let text = self.beacon.slate();
        self.ui.button(cx, ids!(slate_beacon)).set_text(cx, &text);
    }

    fn poll_beacon(&mut self, cx: &mut Cx) {
        if self.beacon.poll(cx, &self.ui) {
            self.refresh_beacon_slate(cx);
        }
        self.grant_beacon_wishes(cx);
    }

    fn grant_beacon_wishes(&mut self, cx: &mut Cx) {
        for wish in self.beacon.take_wishes() {
            match wish {
                beacon::Wish::Show => {
                    if self.current_screen != AppScreen::Beacon {
                        let place = self.place(cx);
                        self.origins.opened_from(place);
                    }
                    self.open_beacon(cx);
                }
                beacon::Wish::Back => {
                    if self.current_screen == AppScreen::Beacon {
                        self.navigate_back(cx);
                    }
                }
                beacon::Wish::OpenFile { path, kind } => {
                    if let Err(error) = self.open_file(cx, kind, path) {
                        self.beacon.say(format!("The file is in Downloads. {error}"));
                        self.open_beacon(cx);
                    } else {
                        self.origins.opened_from(Some(Origin::Beacon));
                    }
                }
            }
        }
    }

    fn poll_vision(&mut self, cx: &mut Cx) {
        if self.vision.poll(cx, &self.ui) {
            self.refresh_vision_slate(cx);
        }
        self.grant_vision_wishes(cx);
    }

    fn grant_vision_wishes(&mut self, cx: &mut Cx) {
        for wish in self.vision.take_wishes() {
            match wish {
                vision::Wish::Quiet => {
                    if self.zephyr.pause(cx) {
                        self.refresh_zephyr_slate(cx);
                    }
                }
                vision::Wish::Email(path) => {
                    self.open_courier(cx, Some(Tab::Email));
                    self.courier.attach(cx, &self.ui, path);
                }
                vision::Wish::Show(path) => {
                    let was_open = self.current_screen == AppScreen::Vision;
                    let place = self.place(cx);
                    match self.open_file(cx, "vision", path) {
                        Ok(()) if was_open => {}
                        Ok(()) => self.origins.opened_from(place),
                        Err(error) => log!("mobile-os-shell: Vision: {error}"),
                    }
                }
            }
        }
    }

    /// Without a tab, Courier shows the page that it has chosen itself.
    fn open_courier(&mut self, cx: &mut Cx, tab: Option<Tab>) {
        if tab.is_some() {
            if let Err(error) = self.record_app_usage("courier") {
                log!("mobile-os-shell: {error}");
            }
        }
        self.show_workspace(cx, AppScreen::Courier);
        self.courier.open(cx, &self.ui, tab);
        self.ui.redraw(cx);
    }

    fn refresh_courier_slate(&mut self, cx: &mut Cx) {
        let text = self.courier.slate();
        self.ui.button(cx, ids!(slate_courier)).set_text(cx, &text);
    }

    fn poll_courier(&mut self, cx: &mut Cx) {
        let open = self.current_screen == AppScreen::Courier;
        if self.courier.poll(cx, &self.ui, open) {
            self.refresh_courier_slate(cx);
        }
        self.grant_courier_wishes(cx);
    }

    fn grant_courier_wishes(&mut self, cx: &mut Cx) {
        for wish in self.courier.take_wishes() {
            match wish {
                Wish::Show => self.open_courier(cx, None),
                Wish::OnlineAccounts => {
                    if let Err(error) = self.open_client_app(cx, "online-accounts", Some(Origin::Courier)) {
                        self.courier.say(format!("Online accounts unavailable: {error}"));
                        self.open_courier(cx, None);
                    }
                }
                Wish::OpenFile { path, kind } => match self.open_file(cx, &kind, path) {
                    Ok(()) => self.origins.opened_from(Some(Origin::Courier)),
                    Err(error) => {
                        self.courier.say(format!("The file was saved in Downloads. {error}"));
                        self.open_courier(cx, None);
                    }
                },
            }
        }
    }

    fn navigate_back(&mut self, cx: &mut Cx) {
        if self.current_screen == AppScreen::Courier && self.courier.back(cx, &self.ui) {
            return;
        }
        if self.current_screen == AppScreen::Zephyr && self.zephyr.back(cx, &self.ui) {
            return;
        }
        if self.current_screen == AppScreen::Almanac && self.almanac.back(cx, &self.ui) {
            return;
        }
        if self.current_screen == AppScreen::Abacus && self.abacus.back(cx, &self.ui) {
            return;
        }
        if self.current_screen == AppScreen::Chronos {
            if !self.chronos.back(cx, &self.ui) {
                self.go_back(cx);
            }
            return;
        }
        if self.current_screen == AppScreen::Compass {
            if !self.compass.back(cx, &self.ui) {
                self.go_back(cx);
            }
            return;
        }
        if self.current_screen == AppScreen::Beacon {
            if !self.beacon.back(cx, &self.ui) {
                self.go_back(cx);
            }
            return;
        }
        if self.current_screen == AppScreen::Vision {
            if !self.vision.back(cx, &self.ui) {
                self.go_back(cx);
            }
            return;
        }
        if self.current_screen == AppScreen::NativeReader {
            self.close_native_app(cx);
        } else if self.current_screen != AppScreen::Home
            || self.ui.widget(cx, ids!(power_settings)).visible()
        {
            self.show_home(cx);
        }
    }

    /// What is on screen, as the place that Back leads to from something that it opens.
    fn place(&mut self, cx: &mut Cx) -> Option<Origin> {
        match self.current_screen {
            AppScreen::Courier => Some(Origin::Courier),
            AppScreen::Beacon => Some(Origin::Beacon),
            AppScreen::Compass => Some(Origin::Compass),
            AppScreen::Chronos => Some(Origin::Chronos),
            AppScreen::NativeReader => self.native_apps.foreground().map(Origin::App),
            _ if self.ui.widget(cx, ids!(power_settings)).visible() => Some(Origin::Settings),
            _ => None,
        }
    }

    /// Shows the place that Vision or a contained app was opened from.
    fn go_back(&mut self, cx: &mut Cx) {
        while let Some(origin) = self.origins.take() {
            match origin {
                Origin::Courier => return self.open_courier(cx, None),
                Origin::Beacon => return self.open_beacon(cx),
                Origin::Chronos => return self.open_chronos(cx, Entry::Stay),
                Origin::Compass => match self.open_compass(cx) {
                    Ok(()) => return,
                    Err(error) => log!("mobile-os-shell: {error}"),
                },
                Origin::Settings => return self.open_power_settings(cx),
                Origin::App(kind) => match self.native_apps.show(kind) {
                    Ok(()) => return self.show_native_app(cx),
                    Err(error) => log!("mobile-os-shell: {error}"),
                },
            }
        }
        self.show_home(cx);
    }

    fn show_native_app(&mut self, cx: &mut Cx) {
        self.show_workspace(cx, AppScreen::NativeReader);
        self.ui.redraw(cx);
    }

    fn navigate_home(&mut self, cx: &mut Cx) {
        if self.current_screen == AppScreen::NativeReader {
            if let Err(error) = self.native_apps.hide() {
                log!("mobile-os-shell: {error}");
                self.show_app_status(cx, &error);
                return;
            }
            self.ui.label(cx, ids!(utility_status)).set_text(cx, "");
        }
        if self.current_screen != AppScreen::Home
            || self.ui.widget(cx, ids!(power_settings)).visible()
        {
            self.show_home(cx);
        } else {
            self.put_keyboard_away(cx);
            self.ui
                .widget(cx, ids!(apps_scroll))
                .set_scroll_pos(cx, Vec2d::default());
        }
    }

    /// Says something below the app on screen.
    fn show_app_status(&mut self, cx: &mut Cx, status: &str) {
        self.close_asked = None;
        self.ui.label(cx, ids!(native_app_status)).set_text(cx, status);
        self.ui.widget(cx, ids!(native_app_status)).set_visible(cx, true);
    }

    /// Back in a contained app.
    fn close_native_app(&mut self, cx: &mut Cx) {
        match self.native_apps.request_close() {
            Ok(()) => {
                self.show_app_status(cx, "Close the app or resolve its save prompt to return.");
                self.close_asked = self.native_apps.has_opened().then(Instant::now);
            }
            Err(error) => {
                log!("mobile-os-shell: {error}");
                self.show_app_status(cx, &error);
            }
        }
    }

    fn pixels(&self, cx: &mut Cx, id: &[LiveId]) -> keyboard::Bounds {
        pixels(&self.ui, cx, id)
    }

    fn update_native_surface(&mut self, cx: &mut Cx) {
        if self.current_screen != AppScreen::NativeReader {
            return;
        }
        let bounds = self.pixels(cx, ids!(native_app_surface));
        if let Err(error) = self.native_apps.update_bounds(bounds) {
            log!("mobile-os-shell: {error}");
            self.show_app_status(cx, &error);
        }
    }

    /// Opens the contained open-source client for a home app. Errors when the
    /// client cannot run in the current session; there are no built-in fallbacks.
    fn open_client_app(
        &mut self,
        cx: &mut Cx,
        app_id: &str,
        origin: Option<Origin>,
    ) -> Result<String, String> {
        #[cfg(target_os = "linux")]
        {
            let root = self.store()?.root().to_path_buf();
            let name = self.native_apps.launch_client(app_id, root)?;
            self.pending_app_usage = HOME_APPS
                .iter()
                .find(|(id, _, _)| *id == app_id)
                .map(|(id, _, _)| (*id, name));
            self.origins.opened_from(origin);
            self.show_opening(cx, name);
            Ok(format!("Opening {name}…"))
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (cx, origin);
            Err(format!(
                "Open-source client for {app_id} requires the Linux X11 session."
            ))
        }
    }

    /// Opens a file in Vision or in the contained app for its kind. The caller tells `origins`
    /// where it came from.
    fn open_file(&mut self, cx: &mut Cx, kind: &str, path: PathBuf) -> Result<(), String> {
        if kind == "vision" {
            return self.show_vision(cx, |vision, cx, ui, data| vision.open_file(cx, ui, data, &path));
        }
        if kind == "calendar" {
            self.chronos.open_file(&path);
            self.open_chronos(cx, Entry::Stay);
            return Ok(());
        }
        #[cfg(target_os = "linux")]
        {
            let root = self.store()?.root().to_path_buf();
            let name = self.native_apps.open_file(kind, path, root)?;
            self.show_opening(cx, name);
            Ok(())
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (cx, path);
            Err(format!("Opening {kind} files requires the Linux X11 session."))
        }
    }

    #[cfg(target_os = "linux")]
    fn show_opening(&mut self, cx: &mut Cx, name: &str) {
        self.show_native_app(cx);
        self.show_app_status(cx, &format!("Opening {name}… Tap Home to leave it loading."));
    }

    fn poll_native_apps(&mut self, cx: &mut Cx) {
        if self.close_asked.is_some_and(|asked| asked.elapsed() > CLOSE_NOTICE) {
            self.close_asked = None;
            self.ui.widget(cx, ids!(native_app_status)).set_visible(cx, false);
        }
        match self.native_apps.activity() {
            Ok(Some(title)) => {
                if self.current_screen == AppScreen::NativeReader {
                    self.close_asked = None;
                    self.ui.widget(cx, ids!(native_app_status)).set_visible(cx, false);
                    // Home still says that the app is opening.
                    self.ui.label(cx, ids!(utility_status)).set_text(cx, "");
                }
                if self.pending_app_usage.is_some_and(|(_, name)| name == title) {
                    if let Some((id, _)) = self.pending_app_usage.take() {
                        if let Err(error) = self.record_app_usage(id) {
                            log!("mobile-os-shell: {error}");
                            self.show_app_status(cx, &error);
                        }
                    }
                }
            }
            Err(error) => {
                log!("mobile-os-shell: {error}");
                self.show_app_status(cx, &error);
            }
            Ok(None) => {}
        }
        #[cfg(target_os = "linux")]
        if let Some(kind) = self.native_apps.take_wanted() {
            let place = self.place(cx);
            match self.native_apps.show(kind) {
                Ok(()) => {
                    self.origins.opened_from(place);
                    self.show_native_app(cx);
                }
                Err(error) => log!("mobile-os-shell: {error}"),
            }
        }
        if let Some((kind, foreground, result)) = self.native_apps.poll() {
            self.origins.app_ended(kind);
            if !foreground || self.current_screen != AppScreen::NativeReader {
                if let Err(error) = result {
                    log!("mobile-os-shell: background app failed: {error}");
                    self.ui.label(cx, ids!(utility_status)).set_text(cx, &error);
                }
                return;
            }
            self.pending_app_usage = None;
            let failed = result.is_err();
            let status = result.unwrap_or_else(|error| format!("Could not run app: {error}"));
            if failed {
                log!("mobile-os-shell: {status}");
            }
            self.go_back(cx);
            match self.current_screen {
                AppScreen::Courier if failed => {
                    self.courier.say(status);
                    self.open_courier(cx, None);
                }
                AppScreen::Courier | AppScreen::NativeReader => {}
                _ => self.ui.label(cx, ids!(utility_status)).set_text(cx, &status),
            }
        }
    }

    fn set_weather_status(&mut self, cx: &mut Cx, slate_text: Option<&str>, status: &str) {
        if let Some(text) = slate_text {
            self.weather_offline = text == WEATHER_OFFLINE;
            self.ui.button(cx, ids!(slate_weather)).set_text(cx, &format_slate_weather(text));
        }
        self.ui
            .label(cx, ids!(weather_app_status))
            .set_text(cx, status);
    }

    fn refresh_weather(&mut self, cx: &mut Cx) {
        self.weather_ticks = 0;
        let zip = self.weather_zip.clone();
        // While offline the tile keeps saying so until something answers.
        let tile = (!self.weather_offline).then(|| format!("Weather\n{zip}..."));
        self.set_weather_status(cx, tile.as_deref(), &format!("Looking up ZIP {zip}..."));
        let request = HttpRequest::new(
            format!("https://api.zippopotam.us/us/{zip}"),
            HttpMethod::GET,
        );
        cx.http_request(live_id!(weather_geocode), request);
    }

    fn locate_weather(&mut self, cx: &mut Cx) {
        self.set_weather_status(cx, None, "Finding your approximate location...");
        let request = HttpRequest::new("https://ipwho.is/".to_string(), HttpMethod::GET);
        cx.http_request(live_id!(weather_locate), request);
    }

    fn save_weather_zip(&mut self, cx: &mut Cx, zip: &str) {
        let saved = self.store().and_then(|store| {
            store.save_state("weather-zip", zip).map_err(|error| format!("Could not save ZIP: {error}"))
        });
        if let Err(error) = saved {
            log!("mobile-os-shell: {error}");
            self.set_weather_status(cx, None, &error);
            return;
        }
        self.weather_zip = zip.to_string();
        self.ui
            .text_input(cx, ids!(weather_input))
            .set_text(cx, zip);
        self.refresh_weather(cx);
    }

    fn save_weather(&mut self, cx: &mut Cx) {
        let input = self.ui.text_input(cx, ids!(weather_input)).text();
        let zip = input.trim();
        if !valid_zip(zip) {
            self.set_weather_status(cx, None, "Enter a 5-digit US ZIP code such as 97216.");
            return;
        }
        self.save_weather_zip(cx, zip);
    }

    fn handle_weather_response(&mut self, cx: &mut Cx, responses: &[NetworkResponse]) {
        for response in responses {
            let (request, answer) = match response {
                NetworkResponse::HttpResponse { request_id, response } => {
                    let body = response.body_string().unwrap_or_default();
                    let mut answer = weather_answer(response.status_code, &body);
                    if *request_id == live_id!(weather_locate) {
                        // Nothing asks for the location again.
                        answer = Ok(answer.unwrap_or_default());
                    }
                    (*request_id, answer)
                }
                NetworkResponse::HttpError { request_id, error } => {
                    (*request_id, Err(format!("{error:?}")))
                }
                _ => continue,
            };
            if !WEATHER_REQUESTS.contains(&request) {
                continue;
            }
            let answer = match answer {
                Ok(answer) => answer,
                Err(error) => {
                    if !self.weather_offline {
                        log!("mobile-os-shell: weather request failed: {error}");
                    }
                    self.set_weather_status(
                        cx,
                        Some(WEATHER_OFFLINE),
                        "Could not reach the weather service. Check the network connection.",
                    );
                    continue;
                }
            };
            if request == live_id!(weather_geocode) {
                let Some((latitude, longitude, place)) = zip_place(&answer) else {
                    let zip = self.weather_zip.clone();
                    self.set_weather_status(
                        cx,
                        Some("Weather\nBad ZIP"),
                        &format!("ZIP {zip} was not found. Enter another ZIP code."),
                    );
                    continue;
                };
                self.weather_place = place;
                nws_request(
                    cx,
                    live_id!(weather_points),
                    format!("https://api.weather.gov/points/{latitude:.4},{longitude:.4}"),
                );
            } else if request == live_id!(weather_points) {
                match answer["properties"]["observationStations"].as_str() {
                    Some(url) => nws_request(cx, live_id!(weather_stations), url.to_string()),
                    None => self.set_weather_status(
                        cx,
                        Some("Weather\nUnavailable"),
                        "The National Weather Service has no data for this location (US only).",
                    ),
                }
            } else if request == live_id!(weather_stations) {
                match answer["observationStations"][0].as_str() {
                    Some(url) => nws_request(
                        cx,
                        live_id!(weather_forecast),
                        format!("{url}/observations/latest"),
                    ),
                    None => self.set_weather_status(
                        cx,
                        Some("Weather\nUnavailable"),
                        "No nearby weather station was found.",
                    ),
                }
            } else if request == live_id!(weather_forecast) {
                match observation(&answer) {
                    Some((slate, details)) => {
                        let status = format!("{} (ZIP {})\n{details}", self.weather_place, self.weather_zip);
                        self.set_weather_status(cx, Some(&slate), &status);
                    }
                    None => self.set_weather_status(
                        cx,
                        Some("Weather\nUnavailable"),
                        "The nearest station reported no current temperature. Try again shortly.",
                    ),
                }
            } else {
                let zip = answer["postal"].as_str().and_then(|code| code.split('-').next());
                match zip.filter(|zip| valid_zip(zip)) {
                    Some(zip) => self.save_weather_zip(cx, zip),
                    None => self.set_weather_status(
                        cx,
                        None,
                        "Location lookup did not return a US ZIP code. Enter one manually.",
                    ),
                }
            }
        }
    }

    fn update_font_sizes(&mut self, cx: &mut Cx) {
        let size = self.ui.window(cx, ids!(main_window)).get_inner_size(cx);
        if size.x <= 0.0 || size.y <= 0.0 {
            return;
        }
        let scale = (size.x / 430.0).min(size.y / 900.0).clamp(0.72, 1.5);
        let mut time = self.ui.widget(cx, ids!(time_label));
        script_apply_eval!(cx, time, {
            height: #(96.0 * scale),
            draw_text.text_style.font_size: #(64.0 * scale)
        });
        let slate_size = home_slate_size(size.x);
        for id in [ids!(courier_slate), ids!(slate_ambient), ids!(vision_slate)] {
            let mut slate = self.ui.widget(cx, id);
            script_apply_eval!(cx, slate, {height: #(slate_size)});
        }
        let mut utility_title = self.ui.widget(cx, ids!(utility_title));
        script_apply_eval!(cx, utility_title, {draw_text.text_style.font_size: #(11.0 * scale)});
        let mut utility_status = self.ui.widget(cx, ids!(utility_status));
        script_apply_eval!(cx, utility_status, {draw_text.text_style.font_size: #(10.0 * scale)});

        let font_targets: &[(&[LiveId], f64)] = &[
            (ids!(weather_save_button), 14.0),
            (ids!(weather_locate_button), 14.0),
        ];
        for (id, base_size) in font_targets {
            let mut widget = self.ui.widget(cx, id);
            let font_size = base_size * scale;
            let inner = widget.widget(cx, ids!(text));
            if !inner.is_empty() {
                widget = inner;
            }
            script_apply_eval!(cx, widget, {draw_text.text_style.font_size: #(font_size)});
        }
        let grid_font = ((size.x - 72.0) / 3.0 / 14.0).clamp(8.0, 14.0);
        for id in home_app_slots() {
            let mut widget = self.ui.widget(cx, id);
            script_apply_eval!(cx, widget, {draw_text.text_style.font_size: #(grid_font)});
        }
    }

    fn update_clock(&mut self, cx: &mut Cx) {
        let now = makepad_civil_time::local_now();
        let time = format_home_clock(now.hour, now.minute);
        if self.clock_minute != Some((now.hour, now.minute)) {
            self.clock_minute = Some((now.hour, now.minute));
            self.ui.button(cx, ids!(time_label)).set_text(cx, &time);
        }
        self.refresh_navigation_clock(cx);
        let day_key = (now.year, now.month, now.day);
        if self.calendar_day != Some(day_key) {
            self.calendar_day = Some(day_key);
            let weekday = makepad_civil_time::weekday(
                makepad_civil_time::from_ymd(now.year, now.month, now.day)) as usize;
            self.ui.label(cx, ids!(home_date)).set_text(cx, &format!(
                "{}, {} {}", WEEKDAYS[weekday], MONTHS[(now.month - 1) as usize], now.day
            ).to_uppercase());
        }
        if self.current_screen == AppScreen::Home {
            self.chronos.show_zone(cx, &self.ui);
        }
    }

    fn activate_utility(&mut self, cx: &mut Cx, name: &str, app_id: &str) {
        if app_id == "settings" {
            self.open_power_settings(cx);
            return;
        }
        if app_id == "music" {
            self.open_zephyr(cx);
            return;
        }
        if app_id == "browser" {
            if let Err(error) = self.record_app_usage(app_id) {
                log!("mobile-os-shell: {error}");
            }
            self.origins.clear();
            self.open_beacon(cx);
            return;
        }
        if app_id == "chronos" {
            self.enter_chronos(cx, Entry::Stay);
            return;
        }
        if app_id == "calculator" {
            if let Err(error) = self.record_app_usage(app_id) {
                log!("mobile-os-shell: {error}");
            }
            if let Err(error) = self.open_abacus(cx) {
                self.ui.label(cx, ids!(utility_status)).set_text(cx, &format!("{name} unavailable: {error}"));
            }
            return;
        }
        if app_id == "almanac" {
            if let Err(error) = self.record_app_usage(app_id) {
                log!("mobile-os-shell: {error}");
            }
            if let Err(error) = self.open_almanac(cx) {
                self.ui.label(cx, ids!(utility_status)).set_text(cx, &format!("{name} unavailable: {error}"));
            }
            return;
        }
        if app_id == "maps" {
            if let Err(error) = self.record_app_usage(app_id) {
                log!("mobile-os-shell: {error}");
            }
            self.origins.clear();
            if let Err(error) = self.open_compass(cx) {
                self.ui.label(cx, ids!(utility_status)).set_text(cx, &format!("{name} unavailable: {error}"));
            }
            return;
        }
        if app_id == "photos" || app_id == "camera" {
            if let Err(error) = self.record_app_usage(app_id) {
                log!("mobile-os-shell: {error}");
            }
            self.origins.clear();
            let shown = self.show_vision(cx, |vision, cx, ui, data| {
                if app_id == "camera" {
                    vision.open_camera(cx, ui, data);
                } else {
                    vision.open(cx, ui, data);
                }
                Ok(())
            });
            if let Err(error) = shown {
                self.ui.label(cx, ids!(utility_status)).set_text(cx, &format!("{name} unavailable: {error}"));
            }
            return;
        }
        if app_id == "courier" {
            self.open_courier(cx, Some(Tab::Inbox));
            return;
        }
        let status = match self.open_client_app(cx, app_id, None) {
            Ok(status) => status,
            Err(error) => {
                self.ui
                    .widget(cx, ids!(apps_scroll))
                    .set_scroll_pos(cx, Vec2d::default());
                format!("{name} unavailable: {error}")
            }
        };
        self.ui
            .label(cx, ids!(utility_status))
            .set_text(cx, &status);
    }

    fn open_power_settings(&mut self, cx: &mut Cx) {
        self.show_home(cx);
        self.ui.widget(cx, ids!(header)).set_visible(cx, false);
        self.ui.widget(cx, ids!(app_tiles)).set_visible(cx, false);
        self.ui.widget(cx, ids!(home_slates)).set_visible(cx, false);
        self.ui.widget(cx, ids!(utility_title)).set_visible(cx, false);
        self.ui
            .widget(cx, ids!(calendar_panel))
            .set_visible(cx, false);
        self.ui
            .widget(cx, ids!(apps_scroll))
            .set_scroll_pos(cx, Vec2d::default());
        self.pending_power = None;
        self.ui
            .widget(cx, ids!(power_settings))
            .set_visible(cx, true);
        self.refresh_navigation_clock(cx);
        self.ui.label(cx, ids!(power_status)).set_text(
            cx,
            "Choose Restart or Shut down, then Confirm. Unsaved work may be lost.",
        );
        for (_, _, _, answer) in settings_buttons() {
            self.ui.widget(cx, answer).set_visible(cx, answer == ids!(settings_result));
        }
        self.ui.redraw(cx);
        self.request_hardware_setting(cx, REFRESH, "", "");
    }

    fn show_settings_answer(&mut self, cx: &mut Cx, action: &str, answer: &str) {
        let id = settings_buttons()
            .into_iter()
            .find(|(_, asked, _, _)| *asked == action)
            .map_or(&ids!(settings_result)[..], |(_, _, _, place)| place);
        self.ui.label(cx, id).set_text(cx, answer);
        self.ui.widget(cx, id).set_visible(cx, true);
        self.ui.redraw(cx);
    }

    fn request_hardware_setting(&mut self, cx: &mut Cx, action: &str, value: &str, secret: &str) {
        let message = match self.hardware_settings.request(action, value, secret) {
            Ok(()) if action == REFRESH => "Reading hardware...".to_string(),
            Ok(()) => "One moment...".to_string(),
            Err(error) => {
                log!("mobile-os-shell: {error}");
                error
            }
        };
        self.show_settings_answer(cx, action, &message);
    }

    fn poll_hardware_settings(&mut self, cx: &mut Cx) {
        while let Some((action, result)) = self.hardware_settings.poll() {
            let answer = match result {
                Ok(status) if action == REFRESH => {
                    self.ui.label(cx, ids!(hardware_status)).set_text(cx, &status);
                    "Hardware status refreshed. Details are below.".to_string()
                }
                Ok(answer) => answer,
                Err(error) => {
                    log!("mobile-os-shell: {error}");
                    error
                }
            };
            self.show_settings_answer(cx, &action, &answer);
        }
    }

    /// Home's Settings slate: what is on is bright, the rest is dim.
    fn refresh_settings_slate(&mut self, cx: &mut Cx) {
        let Some(radios) = self.hardware_settings.radios() else {
            return;
        };
        for (name, id) in [
            ("wifi", ids!(radio_wifi.state)),
            ("signal", ids!(radio_signal.state)),
            ("data", ids!(radio_data.state)),
            ("roaming", ids!(radio_roaming.state)),
            ("bluetooth", ids!(radio_bluetooth.state)),
            ("nfc", ids!(radio_nfc.state)),
            ("airplane", ids!(radio_airplane.state)),
        ] {
            let radio = &radios[name];
            let ink = if radio["on"] == true {
                shell_colors().text
            } else {
                vec4(163.0 / 255.0, 168.0 / 255.0, 179.0 / 255.0, 1.0)
            };
            let mut label = self.ui.label(cx, id);
            label.set_text(cx, radio["text"].as_str().unwrap_or("Unknown"));
            script_apply_eval!(cx, label, {draw_text.color: #(ink)});
        }
    }

    fn update_battery_bar(&mut self, cx: &mut Cx) {
        let root = std::env::var_os("MOBILE_OS_BATTERY_PATH")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/sys/class/power_supply"));
        let state = match battery::read_state(&root) {
            Ok(capacity) => {
                self.battery_last_error = None;
                capacity
            }
            Err(error) => {
                if self.battery_last_error.as_ref() != Some(&error) {
                    log!("mobile-os-shell: {error}");
                    self.battery_last_error = Some(error);
                }
                None
            }
        };
        let (charge, band) = battery::display(state);
        let text = match state {
            Some(state) => format!("{}%{}", state.percentage, if state.charging { " charging" } else { "" }),
            None => "Battery unavailable".to_string(),
        };
        self.ui.label(cx, ids!(status_battery)).set_text(cx, &text);
        if self.battery_display == Some((charge, band)) {
            return;
        }
        self.battery_display = Some((charge, band));
        let color = match band {
            battery::Band::Green => vec4(34.0 / 255.0, 197.0 / 255.0, 94.0 / 255.0, 1.0),
            battery::Band::Yellow => vec4(234.0 / 255.0, 179.0 / 255.0, 8.0 / 255.0, 1.0),
            battery::Band::Red => vec4(239.0 / 255.0, 68.0 / 255.0, 68.0 / 255.0, 1.0),
            battery::Band::Purple => vec4(168.0 / 255.0, 85.0 / 255.0, 247.0 / 255.0, 1.0),
            battery::Band::Unknown => vec4(0.25, 0.25, 0.25, 1.0),
        };
        let mut bar = self.ui.widget(cx, ids!(battery_bar));
        script_apply_eval!(cx, bar, {draw_bg.charge: #(charge), draw_bg.color: #(color)});
        bar.redraw(cx);
    }
}

impl MatchEvent for App {
    fn handle_startup(&mut self, cx: &mut Cx) {
        set_base_theme(cx, BaseTheme::Dark);
        draw_plain_letters(cx);
        for (id, data) in slate_icons() {
            if let Err(error) = self.ui.image(cx, id).load_png_from_data(cx, data) {
                log!("mobile-os-shell: Cannot show an icon: {error:?}");
            }
        }
        self.keyboard_tick = Some(cx.start_interval(0.15));
        self.keyboard_layout(cx);
        match DataStore::from_environment() {
            Ok(store) => {
                match store.read_state("battery-percentage")
                    .map_err(|error| format!("Cannot read battery percentage setting: {error}"))
                    .and_then(|state| battery_percentage_setting(state.as_deref()).map_err(str::to_string))
                {
                    Ok(show) => self.show_battery_percentage = show,
                    Err(error) => {
                        log!("mobile-os-shell: {error}");
                        self.ui.label(cx, ids!(utility_status)).set_text(cx, &error);
                    }
                }
                self.refresh_battery_preference(cx);
                match store.read_state("app-usage")
                    .map_err(|error| format!("Cannot read app usage: {error}"))
                    .and_then(|state| AppUsage::from_state(state.as_deref()))
                {
                    Ok(usage) => self.app_usage = Some(usage),
                    Err(error) => {
                        log!("mobile-os-shell: {error}");
                        self.ui.label(cx, ids!(utility_status)).set_text(cx, &error);
                    }
                }
                if std::env::var_os("MOBILE_OS_FIRST_RUN").as_deref()
                    == Some(std::ffi::OsStr::new("1"))
                {
                    let result = store.read_state("first-run");
                    let needed = match result {
                        Ok(state) => match first_run_needed(state.as_deref()) {
                            Ok(needed) => needed,
                            Err(message) => {
                                log!("mobile-os-shell: {message}");
                                self.ui
                                    .label(cx, ids!(first_run_status))
                                    .set_text(cx, message);
                                true
                            }
                        },
                        Err(error) => {
                            let message = format!("Cannot read first-run state: {error}");
                            log!("mobile-os-shell: {message}");
                            self.ui
                                .label(cx, ids!(first_run_status))
                                .set_text(cx, &message);
                            true
                        }
                    };
                    self.ui.widget(cx, ids!(first_run)).set_visible(cx, needed);
                }
                self.zephyr.load_settings(&store);
                self.almanac.load(store.root());
                self.chronos.load(store.root());
                if let Err(error) = self.chronos.listen() {
                    log!("mobile-os-shell: {error}");
                }
                self.compass.load(store.root());
                if let Err(error) = self.compass.listen() {
                    log!("mobile-os-shell: Compass hears no other apps: {error}");
                }
                self.beacon.load(store.root());
                if let Err(error) = self.beacon.listen() {
                    log!("mobile-os-shell: {error}");
                }
                if let Err(error) = self.vision.listen() {
                    log!("mobile-os-shell: {error}");
                }
                self.store = Some(store);
                self.weather_zip = match self.store.as_ref().map(|s| s.read_state("weather-zip")) {
                    Some(Ok(Some(value))) if valid_zip(value.trim()) => value.trim().to_string(),
                    _ => "97216".to_string(),
                };
                self.ui
                    .text_input(cx, ids!(weather_input))
                    .set_text(cx, &self.weather_zip.clone());
            }
            Err(error) => {
                log!("mobile-os-shell: could not initialize app storage: {error}");
                if std::env::var_os("MOBILE_OS_FIRST_RUN").as_deref()
                    == Some(std::ffi::OsStr::new("1"))
                {
                    self.ui.widget(cx, ids!(first_run)).set_visible(cx, true);
                    self.ui.label(cx, ids!(first_run_status)).set_text(
                        cx,
                        &format!("Cannot save first-run acknowledgement: {error}"),
                    );
                }
            }
        }
        self.ensure_keyboard(cx);
        self.refresh_app_tiles(cx);
        self.update_font_sizes(cx);
        self.update_clock(cx);
        self.update_battery_bar(cx);
        self.refresh_weather(cx);
        self.clock_tick = Some(cx.start_interval(1.0));
    }

    fn handle_audio_devices(&mut self, cx: &mut Cx, devices: &AudioDevicesEvent) {
        self.zephyr.audio_devices(cx, devices);
    }

    fn handle_actions(&mut self, cx: &mut Cx, actions: &Actions) {
        if self.zephyr.handle_actions(cx, &self.ui, actions, self.store.as_ref()) {
            self.refresh_zephyr_slate(cx);
        }
        if self.current_screen == AppScreen::Almanac {
            self.almanac.handle_actions(cx, &self.ui, actions);
        }
        if self.current_screen == AppScreen::Abacus {
            self.abacus.handle_actions(cx, &self.ui, actions);
        }
        if self.current_screen == AppScreen::Chronos {
            self.chronos.handle_actions(cx, &self.ui, actions);
            self.grant_chronos_wishes(cx);
        }
        if self.current_screen == AppScreen::Compass {
            self.compass.handle_actions(cx, &self.ui, actions);
            open_links(self.compass.take_errands());
        }
        if self.current_screen == AppScreen::Beacon {
            self.beacon.handle_actions(cx, &self.ui, actions);
            self.grant_beacon_wishes(cx);
        }
        if self.current_screen == AppScreen::Vision {
            self.vision.handle_actions(cx, &self.ui, actions);
            self.grant_vision_wishes(cx);
        }
        if self.current_screen == AppScreen::Courier {
            self.courier.handle_actions(cx, &self.ui, actions);
            self.grant_courier_wishes(cx);
        }
        if self.ui.button(cx, ids!(battery_percentage_toggle)).clicked(actions) {
            let show = !self.show_battery_percentage;
            let result = self.store()
                .and_then(|store| store.save_state("battery-percentage", if show { "true" } else { "false" })
                    .map_err(|error| format!("Cannot save battery percentage setting: {error}")));
            match result {
                Ok(()) => {
                    self.show_battery_percentage = show;
                    self.refresh_battery_preference(cx);
                }
                Err(error) => {
                    log!("mobile-os-shell: {error}");
                    self.ui.label(cx, ids!(settings_result)).set_text(cx, &error);
                }
            }
        }
        if self
            .ui
            .button(cx, ids!(first_run_settings))
            .clicked(actions)
        {
            let status = self
                .open_client_app(cx, "settings", None)
                .unwrap_or_else(|error| format!("Settings unavailable: {error}"));
            self.ui
                .label(cx, ids!(first_run_status))
                .set_text(cx, &status);
        }
        if self
            .ui
            .button(cx, ids!(first_run_continue))
            .clicked(actions)
        {
            let result = self
                .store()
                .and_then(|store| {
                    store
                        .save_state("first-run", "complete")
                        .map_err(|error| format!("Cannot save first-run acknowledgement: {error}"))
                });
            match result {
                Ok(()) => self.ui.widget(cx, ids!(first_run)).set_visible(cx, false),
                Err(error) => {
                    log!("mobile-os-shell: {error}");
                    self.ui
                        .label(cx, ids!(first_run_status))
                        .set_text(cx, &error);
                }
            }
        }
        for (id, action, input, _) in settings_buttons() {
            if self.ui.button(cx, id).clicked(actions) {
                if SETTINGS_APPS.contains(&action) {
                    if let Err(error) = self.open_client_app(cx, action, Some(Origin::Settings)) {
                        log!("mobile-os-shell: {error}");
                        self.show_settings_answer(cx, action, &error);
                    }
                    break;
                }
                let value = input
                    .map(|id| self.ui.text_input(cx, id).text())
                    .unwrap_or_default();
                let secret = if action == "wifi-connect" {
                    let field = self.ui.text_input(cx, ids!(settings_wifi_password));
                    let value = field.text();
                    field.set_text(cx, "");
                    value
                } else {
                    String::new()
                };
                self.request_hardware_setting(cx, action, &value, &secret);
                break;
            }
        }
        for (id, action, message) in [
            (
                ids!(restart_device),
                power::PowerAction::Restart,
                "Restart the device? Press Confirm to proceed.",
            ),
            (
                ids!(shutdown_device),
                power::PowerAction::Shutdown,
                "Shut down the device? Press Confirm to proceed.",
            ),
        ] {
            if self.ui.button(cx, id).clicked(actions) {
                self.pending_power = Some(action);
                self.ui.label(cx, ids!(power_status)).set_text(cx, message);
            }
        }
        if self.ui.button(cx, ids!(cancel_power)).clicked(actions) {
            self.show_home(cx);
        }
        if self.ui.button(cx, ids!(confirm_power)).clicked(actions) {
            if let Some(action) = self.pending_power.take() {
                let message = match power::execute(action) {
                    Ok(ends_shell) => {
                        if ends_shell {
                            cx.quit();
                        }
                        "Device power request accepted.".to_string()
                    }
                    Err(error) => {
                        log!("mobile-os-shell: {error}");
                        error
                    }
                };
                self.ui.label(cx, ids!(power_status)).set_text(cx, &message);
            }
        }
        self.handle_keyboard_actions(cx, actions);
        if self.ui.button(cx, ids!(slate_all_apps)).clicked(actions) {
            let expanded = !self.ui.widget(cx, ids!(app_tiles)).visible();
            self.ui.widget(cx, ids!(app_tiles)).set_visible(cx, expanded);
            self.ui.button(cx, ids!(slate_all_apps)).set_text(cx,
                if expanded { "HIDE ALL APPS  ↑" } else { "ALL APPS  →" });
            self.apps_reveal = if expanded { self.start_apps_reveal(cx) } else { None };
        }
        if self.ui.button(cx, ids!(slate_remus)).clicked(actions) {
            self.activate_utility(cx, "Remus", "remus");
        }
        for (button, name, app_id) in [
            (ids!(slate_courier), "Courier", "courier"),
            (ids!(slate_weather), "Weather", "weather"),
            (ids!(slate_audio), "Zephyr", "music"),
            (ids!(slate_settings), "Settings", "settings"),
            (ids!(slate_abacus), "Abacus", "calculator"),
            (ids!(slate_almanac), "Almanac", "almanac"),
            (ids!(slate_beacon), "Beacon", "browser"),
            (ids!(slate_chronos), "Chronos", "chronos"),
            (ids!(slate_compass), "Compass", "maps"),
            (ids!(slate_gallery), "Vision", "photos"),
        ] {
            if self.ui.button(cx, button).clicked(actions) {
                self.activate_utility(cx, name, app_id);
            }
        }
        if self.ui.button(cx, ids!(time_label)).clicked(actions) {
            self.enter_chronos(cx, Entry::Clocks);
        } else if self.ui.button(cx, ids!(legacy_weather)).clicked(actions) {
            self.show_workspace(cx, AppScreen::Weather);
        } else if self.ui.button(cx, ids!(legacy_settings)).clicked(actions) {
            self.open_power_settings(cx);
        } else if self
            .ui
            .button(cx, ids!(weather_save_button))
            .clicked(actions)
        {
            self.save_weather(cx);
        } else if self
            .ui
            .button(cx, ids!(weather_locate_button))
            .clicked(actions)
        {
            self.locate_weather(cx);
        }

        for (slot, (app_id, name, _)) in home_app_slots().into_iter().zip(self.tiles.clone()) {
            if self.ui.button(cx, slot).clicked(actions) {
                self.activate_utility(cx, name, app_id);
                break;
            }
        }
    }
}

impl AppMain for App {
    fn script_mod(vm: &mut ScriptVm) -> ScriptValue {
        makepad_widgets::script_mod(vm);
        self::script_mod(vm)
    }

    fn handle_event(&mut self, cx: &mut Cx, event: &Event) {
        if let Event::KeyDown(key) = event {
            if key.key_code == KeyCode::KeyP
                && key.modifiers.control
                && key.modifiers.alt
                && !key.is_repeat
            {
                self.open_power_settings(cx);
                return;
            }
        }
        self.continue_apps_reveal(cx, event);
        let size = self.ui.window(cx, ids!(main_window)).get_inner_size(cx);
        let gesture = self.navigation_gestures.handle_event(event, size.x, size.y);
        if self.route_keyboard_pointer(cx, event) {
            if gesture == Some(NavigationGesture::Home) {
                self.navigate_home(cx);
            }
            return;
        }
        if let Event::WindowCloseRequested(request) = event {
            if self.current_screen == AppScreen::NativeReader {
                request.accept_close.set(false);
                self.close_native_app(cx);
                return;
            }
        }
        if matches!(event, Event::WindowGeomChange(_)) {
            self.update_font_sizes(cx);
        }
        if let Event::BackPressed { handled } = event {
            if !handled.get() {
                self.navigate_back(cx);
                handled.set(true);
            }
        }
        // Dragging along Zephyr's progress line can end up looking like a swipe.
        let swiped_back = gesture == Some(NavigationGesture::Back)
            && !self.zephyr.scrubbing()
            && !(self.current_screen == AppScreen::Vision && self.vision.holding(cx, &self.ui));
        let mut lifted = None;
        if swiped_back {
            self.navigate_back(cx);
            lifted = navigation::lifted_outside(event);
        }
        let event = lifted.as_ref().unwrap_or(event);
        if self
            .clock_tick
            .as_ref()
            .is_some_and(|timer| timer.is_event(event).is_some())
        {
            self.update_clock(cx);
            self.battery_ticks += 1;
            if self.battery_ticks >= 2 {
                self.battery_ticks = 0;
                self.update_battery_bar(cx);
            }
            self.poll_native_apps(cx);
            self.poll_hardware_settings(cx);
            if let Err(error) = self.hardware_settings.watch_radios() {
                log!("mobile-os-shell: {error}");
            }
            self.refresh_settings_slate(cx);
            self.poll_zephyr(cx);
            self.poll_vision(cx);
            self.vision.tick(cx, &self.ui);
            self.poll_almanac(cx);
            self.almanac.tick(cx, &self.ui);
            self.abacus.poll(cx, &self.ui);
            self.abacus.tick(cx, &self.ui);
            self.poll_chronos(cx);
            self.chronos.tick(cx, &self.ui);
            self.poll_compass(cx);
            self.compass.tick(cx, &self.ui);
            self.poll_beacon(cx);
            self.beacon.tick(cx, &self.ui);
            self.poll_courier(cx);
            self.courier.tick(cx, &self.ui, self.current_screen == AppScreen::Courier);
            self.zephyr.tick(cx, &self.ui, self.current_screen == AppScreen::Zephyr);
            self.weather_ticks += 1;
            if weather_due(self.weather_ticks, self.weather_offline) {
                self.refresh_weather(cx);
            }
        }
        if let Event::NetworkResponses(responses) = event {
            self.handle_weather_response(cx, responses);
        }
        self.match_event(cx, event);
        if matches!(event, Event::Signal) {
            self.poll_native_apps(cx);
            self.poll_hardware_settings(cx);
            self.refresh_settings_slate(cx);
            self.poll_zephyr(cx);
            self.poll_vision(cx);
            self.poll_almanac(cx);
            self.abacus.poll(cx, &self.ui);
            self.poll_chronos(cx);
            self.poll_compass(cx);
            self.poll_beacon(cx);
            self.poll_courier(cx);
        }
        self.ui.handle_event(cx, event, &mut Scope::empty());
        if self.current_screen == AppScreen::Courier {
            self.courier.handle_pointer(cx, &self.ui, event);
        }
        if self.current_screen == AppScreen::Zephyr {
            if self.zephyr.handle_pointer(cx, &self.ui, event, self.store.as_ref()) {
                self.refresh_zephyr_slate(cx);
            }
        }
        if self.current_screen == AppScreen::Almanac {
            self.almanac.handle_event(cx, &self.ui, event);
        } else if self.almanac.is_open() {
            self.almanac.leave();
        }
        if self.current_screen == AppScreen::Abacus {
            self.abacus.handle_event(cx, &self.ui, event);
        } else if self.abacus.is_open() {
            self.abacus.leave(cx, &self.ui);
        }
        if self.current_screen == AppScreen::Chronos {
            self.chronos.handle_event(cx, &self.ui, event);
        } else if self.chronos.is_open() {
            self.chronos.leave(cx);
        }
        if self.current_screen == AppScreen::Home && !self.ui.widget(cx, ids!(power_settings)).visible() {
            let entry = list::pointer(event).and_then(|pointer| self.chronos.follow_zone(cx, &self.ui, pointer));
            if let Some(entry) = entry {
                self.enter_chronos(cx, entry);
            }
        }
        if self.current_screen == AppScreen::Compass {
            self.compass.handle_event(cx, &self.ui, event);
        } else if self.compass.is_open() {
            self.compass.leave(cx, &self.ui);
        }
        if self.current_screen == AppScreen::Beacon {
            self.beacon.handle_event(cx, &self.ui, event);
            let surface = self.pixels(cx, ids!(beacon_surface));
            self.beacon.follow_surface(surface);
        } else if self.beacon.is_open() {
            // The page must not lie on what is shown now.
            self.beacon.leave();
        }
        if self.current_screen == AppScreen::Vision {
            self.vision.handle_event(cx, &self.ui, event);
            self.grant_vision_wishes(cx);
        } else if self.vision.is_open() {
            // A call, another app or Home has taken the screen.
            self.vision.leave(cx, &self.ui);
        }
        self.update_native_surface(cx);
        self.update_keys(cx);
        if matches!(
            event,
            Event::MouseDown(_) | Event::TouchUpdate(_) | Event::KeyFocus(_)
        ) {
            self.update_keyboard_focus(cx);
            let point = match event {
                Event::MouseDown(mouse) => Some(mouse.abs),
                Event::TouchUpdate(update) => update
                    .touches
                    .iter()
                    .find(|touch| touch.state == TouchState::Start)
                    .map(|touch| touch.abs),
                _ => None,
            };
            if self.current_screen != AppScreen::NativeReader && point.is_some() {
                for (id, _) in shell_text_inputs() {
                    let widget = self.ui.widget(cx, id);
                    if point.is_some_and(|point| widget.point_hits_area(cx, point)) {
                        self.ui.text_input(cx, id).take_key_focus(cx);
                        self.keyboard.select(format!("{:?}", widget.widget_uid()));
                        self.ensure_keyboard(cx);
                        self.keyboard_layout(cx);
                        break;
                    }
                }
            }
        }
        if self
            .keyboard_tick
            .as_ref()
            .is_some_and(|timer| timer.is_event(event).is_some())
        {
            if self.current_screen == AppScreen::Courier {
                self.courier.finish_focus(cx, &self.ui);
            }
            if self.current_screen == AppScreen::Beacon {
                self.beacon.finish_focus(cx, &self.ui);
            }
            self.update_keyboard_focus(cx);
        }
    }
}

/// Hands links from Tabula's own apps to the app that opens them, in the same way as any other app's.
fn open_links(links: Vec<String>) {
    for link in links {
        let opener = std::process::Command::new("/usr/bin/python3")
            .arg(service::helper("native-app-open.py"))
            .arg(&link)
            .spawn();
        match opener {
            Ok(mut opener) => {
                // Nobody waits for it, but it must not stay behind as a zombie.
                std::thread::spawn(move || opener.wait());
            }
            Err(error) => log!("mobile-os-shell: a link was not opened: {error}"),
        }
    }
}

const WEEKDAYS: [&str; 7] = [
    "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday",
];
const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

fn valid_zip(value: &str) -> bool {
    value.len() == 5 && value.bytes().all(|byte| byte.is_ascii_digit())
}

/// What a service for the weather has answered. An error means that it has to be asked again:
/// it is busy or has a problem, or something else has answered in its place.
fn weather_answer(status: u16, body: &str) -> Result<Value, String> {
    match status {
        200 => serde_json::from_str(body).map_err(|error| error.to_string()),
        429 | 500.. => Err(format!("HTTP status {status}")),
        _ => Ok(Value::Null),
    }
}

/// Latitude, longitude and name of a ZIP code's place, from zippopotam.us.
fn zip_place(answer: &Value) -> Option<(f64, f64, String)> {
    let place = &answer["places"][0];
    let text = |name: &str| place[name].as_str().unwrap_or_default();
    let name = format!("{}, {}", text("place name"), text("state abbreviation"));
    Some((text("latitude").parse().ok()?, text("longitude").parse().ok()?, name))
}

/// What a station of the National Weather Service has measured, for Home and for Old Weather.
fn observation(answer: &Value) -> Option<(String, String)> {
    let measured = &answer["properties"];
    let value = |name: &str| measured[name]["value"].as_f64();
    let temperature = value("temperature")? * 9.0 / 5.0 + 32.0;
    let precipitation = value("precipitationLastHour").unwrap_or(0.0) / 25.4;
    let humidity = value("relativeHumidity").unwrap_or(0.0);
    let wind = value("windSpeed").unwrap_or(0.0) * 0.621_371;
    let sky = measured["textDescription"].as_str().filter(|text| !text.is_empty()).unwrap_or("Conditions");
    let short: String = if sky.chars().count() > 9 {
        sky.chars().take(8).chain(['…']).collect()
    } else {
        sky.to_string()
    };
    let station = measured["station"].as_str().and_then(|url| url.rsplit('/').next()).unwrap_or_default();
    Some((
        format!("{temperature:.0}°F\n{short}"),
        format!(
            "{temperature:.0}°F · {sky}\nPrecipitation (last hour) {precipitation:.2} in\nHumidity {humidity:.0}%\nWind {wind:.0} mph\nSource: National Weather Service station {station}."
        ),
    ))
}

fn nws_request(cx: &mut Cx, id: LiveId, url: String) {
    let mut request = HttpRequest::new(url, HttpMethod::GET);
    request.set_header("Accept".to_string(), "application/geo+json".to_string());
    // api.weather.gov answers 403 to requests without a User-Agent, and the Linux HTTP client sends none.
    request.set_header(
        "User-Agent".to_string(),
        "mobile-os-shell (weather widget)".to_string(),
    );
    cx.http_request(id, request);
}

impl App {
    fn ensure_keyboard(&mut self, cx: &mut Cx) {
        // Without storage it can still type, and remembers until the phone is switched off.
        let folder = self.store().map(|store| store.root().to_path_buf()).or_else(|_| folders::runtime_folder());
        if let Err(error) = folder.and_then(|folder| self.keys.start(&folder.join("keyboard"))) {
            log!("mobile-os-shell: keyboard unavailable: {error}");
            self.ui.label(cx, ids!(utility_status)).set_text(cx, &error);
        }
    }

    fn keyboard_layout(&mut self, cx: &mut Cx) {
        let panel = self.ui.view(cx, ids!(keyboard_panel));
        let width = self.ui.window(cx, ids!(main_window)).get_inner_size(cx).x;
        let mut walk = panel.walk(cx);
        walk.height = Size::Fixed(self.keys.height(width));
        panel.set_walk(cx, walk);
        panel.set_visible(cx, self.keyboard.visible && self.keys.ready());
        self.ui.widget(cx, ids!(keyboard_hide)).set_visible(cx, self.keys.ready());
        self.ui.redraw(cx);
    }

    fn update_keys(&mut self, cx: &mut Cx) {
        let was_ready = self.keys.ready();
        if self.keys.poll() {
            if was_ready && !self.keys.ready() {
                // The next tap on Keyboard or on a field starts it again.
                self.keyboard.hide();
            }
            self.keyboard_layout(cx);
        }
        if !self.keys.ready() {
            return;
        }
        let drawn = !self.ui.widget(cx, ids!(keyboard_panel)).area().is_empty();
        let bounds = (self.keyboard.visible && drawn).then(|| self.pixels(cx, ids!(keyboard_panel)));
        self.keys.place(bounds);
    }

    fn update_keyboard_focus(&mut self, cx: &mut Cx) {
        let mut target = None;
        if self.current_screen == AppScreen::NativeReader {
            if let Some(path) = self.native_apps.input_path() {
                match fs::read_to_string(path) {
                    Ok(state) => match keyboard::NativeInputFocus::parse(&state) {
                        Ok(focus) => {
                            target = focus.editable.then(|| Target {
                                name: format!("native-{}", focus.serial),
                                kind: if focus.kind == "private" { "text" } else { focus.kind },
                                empty: focus.empty,
                                learn: focus.kind == "text",
                            });
                        }
                        Err(error) => log!("mobile-os-shell: keyboard: {error}"),
                    },
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(error) => {
                        log!("mobile-os-shell: cannot read native keyboard focus: {error}")
                    }
                }
            }
        } else if let Some(field) = self.beacon.field().filter(|_| self.current_screen == AppScreen::Beacon) {
            target = Some(field);
        } else {
            for (id, kind) in shell_text_inputs() {
                let widget = self.ui.widget(cx, id);
                if !widget.area().is_empty() && widget.key_focus(cx) {
                    target = Some(Target {
                        name: format!("{:?}", widget.widget_uid()),
                        kind,
                        empty: self.ui.text_input(cx, id).text().is_empty(),
                        // Where somebody wants to go is not kept, not even as a word.
                        learn: matches!(kind, "text" | "names" | "search") && self.current_screen != AppScreen::Compass,
                    });
                    if self.keyboard.visible && self.keys.ready() {
                        self.show_field(cx, &widget);
                    }
                    break;
                }
            }
        }
        let previous = self.keyboard.visible;
        let name = target.as_ref().map_or(String::new(), |target| target.name.clone());
        let changed_target = self.keyboard.target != name;
        self.keyboard.follow(name);
        if self.keyboard.visible && changed_target {
            self.ensure_keyboard(cx);
        }
        if previous != self.keyboard.visible {
            if self.keyboard.visible {
                self.ensure_keyboard(cx);
            }
            self.keyboard_layout(cx);
        }
        if self.keyboard.visible {
            // Called up without a field, it types what it is told.
            let unknown = Target { name: String::new(), kind: "plain", empty: false, learn: false };
            self.keys.follow(target.unwrap_or(unknown));
        }
        self.update_keyboard_content_height(cx);
    }

    /// Scrolls the page so that the keyboard does not cover the field.
    fn show_field(&mut self, cx: &mut Cx, widget: &WidgetRef) {
        let scroll = if self.ui.widget(cx, ids!(power_settings)).visible() {
            self.ui.view(cx, ids!(apps_scroll))
        } else {
            self.ui.view(cx, ids!(shell_content_scroll))
        };
        let (viewport, rect) = (scroll.area().rect(cx), widget.area().rect(cx));
        let Some(extent) = scroll.scroll_extent() else { return };
        let delta = if rect.pos.y + rect.size.y > viewport.pos.y + viewport.size.y - 12.0 {
            rect.pos.y + rect.size.y - (viewport.pos.y + viewport.size.y - 12.0)
        } else if rect.pos.y < viewport.pos.y + 12.0 {
            rect.pos.y - viewport.pos.y - 12.0
        } else {
            0.0
        };
        if delta.abs() > 0.5 {
            scroll.set_scroll_pos(cx, dvec2(0.0, (extent.pos.y + delta).max(0.0)));
        }
    }

    fn handle_keyboard_actions(&mut self, cx: &mut Cx, actions: &Actions) {
        if self.ui.button(cx, ids!(keyboard_home)).clicked(actions) {
            self.navigate_home(cx);
        }
        if self.ui.button(cx, ids!(keyboard_back)).clicked(actions) {
            if self.keyboard.visible && self.keys.ready() {
                self.keyboard.hide();
                self.keyboard_layout(cx);
            } else {
                self.navigate_back(cx);
            }
        }
        if self.ui.button(cx, ids!(keyboard_toggle)).clicked(actions) {
            self.keyboard.toggle();
            if self.keyboard.visible {
                self.ensure_keyboard(cx);
            }
            self.keyboard_layout(cx);
        }

        if self.ui.button(cx, ids!(keyboard_hide)).clicked(actions) {
            self.keyboard.hide();
            self.keyboard_layout(cx);
        }
    }
}

type SettingsButton = (&'static [LiveId], &'static str, Option<&'static [LiveId]>, &'static [LiveId]);

/// These buttons of the Settings page open an app.
const SETTINGS_APPS: [&str; 3] = ["settings", "bluetooth-settings", "online-accounts"];

/// The buttons of the Settings page: what each asks for, the field that goes with it, and
/// where the answer appears.
fn settings_buttons() -> [SettingsButton; 22] {
    [
        (ids!(system_settings), "settings", None, ids!(settings_result)),
        (ids!(settings_refresh), REFRESH, None, ids!(settings_result)),
        (ids!(wifi_on), "wifi-on", None, ids!(wifi_answer)),
        (ids!(wifi_off), "wifi-off", None, ids!(wifi_answer)),
        (ids!(wifi_scan), "wifi-scan", None, ids!(wifi_answer)),
        (ids!(wifi_connect), "wifi-connect", Some(ids!(settings_ssid)), ids!(wifi_answer)),
        (ids!(wifi_disconnect), "wifi-disconnect", None, ids!(wifi_answer)),
        (ids!(bluetooth_on), "bluetooth-on", None, ids!(bluetooth_answer)),
        (ids!(bluetooth_off), "bluetooth-off", None, ids!(bluetooth_answer)),
        (ids!(bluetooth_scan), "bluetooth-scan", None, ids!(bluetooth_answer)),
        (
            ids!(bluetooth_connect),
            "bluetooth-connect",
            Some(ids!(settings_bluetooth_address)),
            ids!(bluetooth_answer),
        ),
        (
            ids!(bluetooth_disconnect),
            "bluetooth-disconnect",
            Some(ids!(settings_bluetooth_address)),
            ids!(bluetooth_answer),
        ),
        (ids!(bluetooth_pairing), "bluetooth-settings", None, ids!(bluetooth_answer)),
        (ids!(email_accounts), "online-accounts", None, ids!(accounts_answer)),
        (ids!(cellular_on), "cellular-on", None, ids!(cellular_answer)),
        (ids!(cellular_off), "cellular-off", None, ids!(cellular_answer)),
        (ids!(data_on), "data-on", Some(ids!(settings_apn)), ids!(data_answer)),
        (ids!(data_off), "data-off", None, ids!(data_answer)),
        (ids!(brightness_apply), "brightness", Some(ids!(settings_brightness)), ids!(display_answer)),
        (ids!(volume_apply), "volume", Some(ids!(settings_volume)), ids!(display_answer)),
        (ids!(speaker_mute), "speaker-mute", None, ids!(display_answer)),
        (ids!(mic_mute), "mic-mute", None, ids!(display_answer)),
    ]
}

/// The text fields of the shell, with what the keyboard should be like.
fn shell_text_inputs() -> [(&'static [LiveId], &'static str); 31] {
    [
        (ids!(chronos_title), "text"),
        (ids!(chronos_place), "names"),
        (ids!(chronos_about), "text"),
        (ids!(chronos_name), "text"),
        (ids!(chronos_link), "url"),
        (ids!(chronos_city), "search"),
        (ids!(chronos_alarm_name), "text"),
        (ids!(chronos_timer_name), "text"),
        (ids!(weather_input), "number"),
        (ids!(settings_ssid), "plain"),
        (ids!(settings_wifi_password), "password"),
        (ids!(settings_bluetooth_address), "plain"),
        (ids!(settings_apn), "plain"),
        (ids!(settings_brightness), "number"),
        (ids!(settings_volume), "number"),
        (ids!(courier_search), "search"),
        (ids!(almanac_words), "search"),
        (ids!(compass_words), "search"),
        // Nobody should learn it.
        (ids!(compass_key), "password"),
        (ids!(beacon_words), "url"),
        (ids!(courier_number), "names"),
        (ids!(courier_text), "text"),
        (ids!(courier_to), "email"),
        (ids!(courier_subject), "text"),
        (ids!(courier_body), "text"),
        (ids!(person_name), "names"),
        (ids!(person_phone), "phone"),
        (ids!(person_other_phone), "phone"),
        (ids!(person_email), "email"),
        (ids!(person_other_email), "email"),
        (ids!(person_note), "text"),
    ]
}

impl App {
    fn route_keyboard_pointer(&mut self, cx: &mut Cx, event: &Event) -> bool {
        let inside = |point: Vec2d, cx: &Cx| {
            [ids!(keyboard_panel), ids!(keyboard_toolbar)]
                .into_iter()
                .any(|id| {
                    if id == ids!(keyboard_panel)
                        && !(self.keyboard.visible && self.keys.ready())
                    {
                        return false;
                    }
                    let area = self.ui.widget(cx, id).area();
                    !area.is_empty() && area.rect(cx).contains(point)
                })
        };
        let (start, stop, point) = match event {
            Event::MouseDown(mouse) => (true, false, Some(mouse.abs)),
            Event::MouseUp(mouse) => (false, true, Some(mouse.abs)),
            Event::MouseMove(mouse) => (false, false, Some(mouse.abs)),
            Event::TouchUpdate(update) => {
                let Some(touch) = update.touches.first() else {
                    return false;
                };
                (
                    touch.state == TouchState::Start,
                    touch.state == TouchState::Stop,
                    Some(touch.abs),
                )
            }
            Event::FingerCancel(_) => (false, true, None),
            _ => return false,
        };
        let over = point.is_some_and(|point| inside(point, cx));
        let routed = self.press.is_on_keys(start, stop, over);
        if routed {
            self.ui
                .widget(cx, ids!(keyboard_panel))
                .handle_event(cx, event, &mut Scope::empty());
            self.ui
                .widget(cx, ids!(keyboard_toolbar))
                .handle_event(cx, event, &mut Scope::empty());
        }
        routed
    }
}

impl App {
    fn update_keyboard_content_height(&mut self, cx: &mut Cx) {
        let content = self.ui.view(cx, ids!(main_content));
        let mut walk = content.walk(cx);
        let preserve_form = self.keyboard.visible
            && self.keys.ready()
            && !matches!(
                self.current_screen,
                AppScreen::Home | AppScreen::NativeReader | AppScreen::Courier | AppScreen::Beacon | AppScreen::Compass | AppScreen::Chronos
            );
        let height = if preserve_form {
            Size::Fixed(
                (self.ui.window(cx, ids!(main_window)).get_inner_size(cx).y - 48.0).max(1.0),
            )
        } else {
            Size::fill()
        };
        if walk.height != height {
            walk.height = height;
            content.set_walk(cx, walk);
            if !preserve_form {
                self.ui
                    .widget(cx, ids!(shell_content_scroll))
                    .set_scroll_pos(cx, dvec2(0.0, 0.0));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        first_run_needed,
        battery_percentage_setting, format_clock_time, format_home_clock, format_slate_weather,
        home_slate_size, observation, settings_buttons, shell_colors, slate_icons, valid_zip,
        weather_answer, weather_due, zip_place, AppUsage, BTreeMap, Value, Vec4, HOME_APPS, SETTINGS_APPS,
    };
    use makepad_widgets::image_cache::ImageBuffer;
    use serde_json::json;

    #[test]
    fn app_usage_orders_by_confirmed_launches_and_keeps_default_ties() {
        let mut usage = AppUsage::from_state(None).unwrap();
        assert_eq!(usage.ordered(), HOME_APPS.to_vec());
        usage.record("chronos").unwrap();
        usage.record("settings").unwrap();
        usage.record("settings").unwrap();
        let serialized = serde_json::to_string(&usage.0).unwrap();
        let restored = AppUsage::from_state(Some(&serialized)).unwrap();
        let ids: Vec<_> = restored.ordered().iter().map(|app| app.0).collect();
        assert_eq!(&ids[..4], &["settings", "chronos", "courier", "browser"]);
        let old = AppUsage::from_state(Some("{\"calendar\":2,\"clock\":3,\"music\":4}")).unwrap();
        assert_eq!(old.ordered()[0].0, "chronos");
        assert_eq!(old.0, BTreeMap::from([("chronos".into(), 5), ("music".into(), 4)]));
    }

    #[test]
    fn every_slate_icon_is_a_picture_with_lines_on_black() {
        for (id, data) in slate_icons() {
            let image = ImageBuffer::from_png(data).unwrap();
            assert_eq!((image.width, image.height), (576, 576), "{id:?}");
            // The slate takes the brightness for how much gold a point gets.
            let gold = image.data.iter().filter(|point| *point & 0xff > 0x80).count();
            let share = gold as f64 / image.data.len() as f64;
            assert!((0.02..0.5).contains(&share), "{id:?}: {share}");
            assert_eq!(image.data[0] & 0xff, 0, "{id:?}");
        }
    }

    #[test]
    fn invalid_app_usage_is_not_silently_reset() {
        assert!(AppUsage::from_state(Some("{\"calendar\":-1}")).is_err());
        assert!(AppUsage::from_state(Some("not json")).is_err());
    }

    #[test]
    fn battery_percentage_is_opt_in_and_rejects_invalid_saved_state() {
        assert_eq!(battery_percentage_setting(None), Ok(false));
        assert_eq!(battery_percentage_setting(Some("false")), Ok(false));
        assert_eq!(battery_percentage_setting(Some("true")), Ok(true));
        assert!(battery_percentage_setting(Some("invalid")).is_err());
    }

    #[test]
    fn clock_formats_midnight_noon_and_afternoon_for_navigation() {
        assert_eq!(format_clock_time(0, 5), "12:05 AM");
        assert_eq!(format_clock_time(12, 30), "12:30 PM");
        assert_eq!(format_clock_time(23, 9), "11:09 PM");
        assert_eq!(format_home_clock(0, 5), "12:05");
        assert_eq!(format_home_clock(12, 30), "12:30");
        assert_eq!(format_home_clock(23, 9), "11:09");
    }

    #[test]
    fn weather_is_checked_sooner_while_offline() {
        assert!(!weather_due(30, false));
        assert!(weather_due(1800, false));
        assert!(!weather_due(29, true));
        assert!(weather_due(30, true));
    }

    #[test]
    fn slate_weather_does_not_repeat_its_label() {
        assert_eq!(format_slate_weather("Weather\nOffline"), "WEATHER\nOffline");
        assert_eq!(format_slate_weather("43°F\nRain"), "WEATHER\n43°F\nRain");
    }

    #[test]
    fn home_slate_pairs_are_square_and_fill_the_available_width() {
        for width in [240.0, 430.0, 800.0] {
            assert_eq!(home_slate_size(width) * 2.0 + 40.0, width);
        }
        assert_eq!(home_slate_size(20.0), 0.0);
    }

    #[test]
    fn shell_text_contrast_meets_wcag_for_dark_theme() {
        fn luminance(color: Vec4) -> f32 {
            fn channel(value: f32) -> f32 {
                if value <= 0.04045 { value / 12.92 } else { ((value + 0.055) / 1.055).powf(2.4) }
            }
            0.2126 * channel(color.x) + 0.7152 * channel(color.y) + 0.0722 * channel(color.z)
        }
        let colors = shell_colors();
        for background in [colors.background, colors.hover, colors.toolbar] {
            let text = luminance(colors.text);
            let surface = luminance(background);
            let ratio = (text.max(surface) + 0.05) / (text.min(surface) + 0.05);
            assert!(ratio >= 4.5, "Dark text contrast: {ratio}");
        }
    }

    #[test]
    fn first_run_requires_acknowledgement_and_rejects_invalid_state() {
        assert_eq!(first_run_needed(None), Ok(true));
        assert_eq!(first_run_needed(Some("complete")), Ok(false));
        assert!(first_run_needed(Some("incomplete")).is_err());
    }

    #[test]
    fn weather_is_read_from_the_answers_of_the_services() {
        assert!(valid_zip("90210") && !valid_zip("9021") && !valid_zip("9021a"));
        let place = json!({"post code": "90210", "places": [{"place name": "Beverly Hills",
            "longitude": "-118.5", "latitude": "34.25", "state abbreviation": "CA"}]});
        assert_eq!(zip_place(&place), Some((34.25, -118.5, "Beverly Hills, CA".to_string())));
        assert_eq!(zip_place(&Value::Null), None);
        let mut answer = json!({"properties": {
            "station": "https://api.weather.gov/stations/KSMO",
            "textDescription": "Mostly Cloudy",
            "temperature": {"value": 20.0},
            "windSpeed": {"value": 16.1},
            "relativeHumidity": {"value": 61.4},
            "precipitationLastHour": {"value": null},
        }});
        let (slate, details) = observation(&answer).unwrap();
        assert_eq!(slate, "68°F\nMostly C…");
        assert_eq!(details, "68°F · Mostly Cloudy\nPrecipitation (last hour) 0.00 in\n\
            Humidity 61%\nWind 10 mph\nSource: National Weather Service station KSMO.");
        answer["properties"]["temperature"]["value"] = Value::Null;
        assert_eq!(observation(&answer), None);
    }

    #[test]
    fn a_busy_weather_service_is_asked_again_and_a_clear_answer_counts() {
        for status in [429, 500, 503] {
            assert!(weather_answer(status, "{}").is_err(), "{status}");
        }
        // The page of a network that wants a sign-in first.
        assert!(weather_answer(200, "<html></html>").is_err());
        assert_eq!(weather_answer(200, "{\"places\": []}"), Ok(json!({"places": []})));
        assert_eq!(weather_answer(404, "{}"), Ok(Value::Null));
    }

    #[test]
    fn every_settings_button_asks_for_something_else() {
        let mut actions: Vec<_> = settings_buttons().iter().map(|button| button.1).collect();
        assert!(SETTINGS_APPS.iter().all(|app| actions.contains(app)));
        let count = actions.len();
        actions.sort();
        actions.dedup();
        assert_eq!(actions.len(), count);
    }
}
