pub use makepad_widgets;
use makepad_widgets::*;
use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

#[cfg(target_os = "linux")]
mod connectivity;
mod courier;
use courier::{Courier, Tab, Wish};
mod file_browser;
mod list;
mod native_apps;
mod onboard;
use onboard::{InputState, Onboard};
mod navigation;
mod power;
use native_apps::NativeApps;
mod battery;
mod clock;
mod service;
mod settings;
use settings::HardwareSettings;
mod storage;
mod zephyr;
use zephyr::Zephyr;
use makepad_widgets::makepad_platform::{
    event::TouchState, HttpMethod, HttpRequest, NetworkResponse,
};
use navigation::NavigationGestureTracker;
use storage::{DataStore, FileKind};

app_main!(App);

const HOME_APPS: [(&str, &str, &str); 13] = [
    ("courier", "Courier", "COURIER"),
    ("browser", "Browser", "BROWSER"),
    ("camera", "Camera", "CAMERA"),
    ("photos", "Photos", "PHOTOS"),
    ("maps", "Maps", "MAPS"),
    ("music", "Zephyr", "ZEPHYR"),
    ("calendar", "Calendar", "CALENDAR"),
    ("clock", "Clock", "CLOCK"),
    ("weather", "Weather", "WEATHER"),
    ("files", "Files", "FILES"),
    ("notes", "Notes", "NOTES"),
    ("calculator", "Calculator", "CALCULATOR"),
    ("settings", "Settings", "SETTINGS"),
];

fn home_app_slots() -> [&'static [LiveId]; 13] {
    [
        ids!(courier_button),
        ids!(browser_button),
        ids!(camera_button),
        ids!(photos_button),
        ids!(maps_button),
        ids!(music_button),
        ids!(calendar_button),
        ids!(clock_button),
        ids!(weather_button),
        ids!(files_button),
        ids!(notes_button),
        ids!(calculator_button),
        ids!(settings_button),
    ]
}

#[derive(Clone, Default)]
struct AppUsage(BTreeMap<String, u64>);

impl AppUsage {
    fn from_state(state: Option<&str>) -> Result<Self, String> {
        match state {
            None => Ok(Self::default()),
            Some(value) => serde_json::from_str(value)
                .map(Self)
                .map_err(|error| format!("Invalid app usage data: {error}")),
        }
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

fn shell_colors(_cx: &mut Cx) -> ShellColors {
    shell_colors_dark()
}

fn shell_colors_dark() -> ShellColors {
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

    let ShellBg = #(shell_colors(vm.cx_mut()).background)
    let ShellText = #(shell_colors(vm.cx_mut()).text)
    let ShellHover = #(shell_colors(vm.cx_mut()).hover)
    let ShellLine = #(shell_colors(vm.cx_mut()).line)
    let ShellToolbar = #(shell_colors(vm.cx_mut()).toolbar)
    let SlateGraphite = #x1b1e24
    let SlateAmber = #xd49a42
    let SlateSteel = #x283645
    let SlateIndigo = #x243b55
    let SlatePassive = #x15171c
    let SlatePassiveLine = #x262a33
    // Remus's palette; its background, ink and lines are already the shell's.
    let RemusPanel = #x17191e
    let RemusSecondary = #xa3a8b3

    let CalendarDay = View{
        width: Fill
        height: Fill
        align: Align{x: 0.5 y: 0.5}
        show_bg: true
        draw_bg +: {
            today: uniform(0.0)
            pixel: fn() {
                let sdf = Sdf2d.viewport(self.pos * self.rect_size)
                let r = min(self.rect_size.x, self.rect_size.y) * 0.42
                sdf.circle(self.rect_size.x * 0.5, self.rect_size.y * 0.5, r)
                sdf.fill(vec4(0.53, 0.81, 0.98, self.today))
                return sdf.result
            }
        }
        text := Label{
            width: Fit
            height: Fit
            margin: Inset{top: -2}
            text: ""
            draw_text +: {
                color: ShellText
                text_style: theme.font_regular{font_size: 13}
            }
        }
    }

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

    let SlateTile = Button{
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

    let SlateGallery = SlateTile{
        draw_bg +: {
            slate_surface: uniform(SlatePassive)
            slate_line: uniform(SlatePassiveLine)
            slate_ink: uniform(ShellText)
            pixel: fn() {
                let sdf = Sdf2d.viewport(self.pos * self.rect_size)
                sdf.rect(0.0, 0.0, self.rect_size.x, self.rect_size.y)
                sdf.fill(self.slate_surface)
                sdf.rect(0.5, 0.5, self.rect_size.x - 1.0, self.rect_size.y - 1.0)
                sdf.stroke(mix(self.slate_line, self.slate_ink, max(max(self.hover, self.focus), self.down)), 1.0)
                let x = self.rect_size.x - 42.0
                sdf.rect(x, 16.0, 24.0, 18.0)
                sdf.stroke(self.slate_ink, 1.0)
                sdf.circle(x + 17.0, 21.0, 2.0)
                sdf.fill(self.slate_ink)
                sdf.rect(x + 4.0, 27.0, 6.0, 3.0)
                sdf.fill(self.slate_ink)
                sdf.rect(x + 10.0, 25.0, 5.0, 5.0)
                sdf.fill(self.slate_ink)
                return sdf.result
            }
        }
    }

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

    // Gboard-style dark keys: rounded, flat, no underline.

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

    let ClockLink = Button{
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

    let CalendarOpenButton = Button{
        reset_hover_on_click: true
        width: Fill
        height: 48
        padding: 0
        align: Align{x: 0.5 y: 0.5}
        draw_text +: {
            color: ShellText
            color_hover: ShellText
            color_down: ShellText
            text_style: theme.font_bold{font_size: 16}
        }
        draw_bg +: {
            color: uniform(ShellBg)
            color_hover: uniform(ShellHover)
            color_down: uniform(ShellHover)
            border_size: uniform(0.0)
            border_radius: uniform(0.0)
        }
    }


    mod.widgets.StoredFileBrowserBase = #(file_browser::StoredFileBrowser::register_widget(vm))
    mod.widgets.StoredFileBrowser = set_type_default() do mod.widgets.StoredFileBrowserBase{
        width: Fill
        height: Fill
        file_items := PortalList{
            width: Fill
            height: Fill
            CalendarFileRow := View{width: Fill height: 64 flow: Down padding: 6
                file_title := Label{width: Fill height: Fit text: ""}
                file_details := Label{width: Fill height: Fit text: ""}
            }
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
                        show_bg: true draw_bg.color: ShellToolbar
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
                        show_bg: true
                        draw_bg.color: ShellBg

                        // Zone A stays outside the independently scrolling app area.
                        header := View{
                            width: Fill
                            height: Fit
                            flow: Right
                            spacing: 8

                            header_time_column := View{
                                width: Fill
                                height: Fit
                                flow: Down
                                spacing: 2

                                Label{
                                    visible: false
                                    padding: 0
                                    text: "MOBILE OS"
                                    draw_text +: {
                                        color: ShellText
                                        text_style: theme.font_bold{font_size: 11}
                                    }
                                }
                                time_label := ClockLink{
                                    text: "9:41 AM"
                                    draw_text +: {
                                        color: ShellText
                                        text_style: theme.font_regular{font_size: 64}
                                    }
                                }
                                home_date := Label{
                                    width: Fill height: 24 text: ""
                                    draw_text +: {color: ShellText text_style: theme.font_regular{font_size: 15}}
                                }
                            }
                            weather_box := View{
                                visible: false
                                width: 144
                                height: 100
                                flow: Right
                                align: Align{y: 0.5}
                                spacing: 0
                                weather_icon := View{
                                    width: 48
                                    height: 48
                                    margin: Inset{left: 4}
                                    show_bg: true
                                    draw_bg +: {
                                        kind: uniform(0.0)
                                        night: uniform(0.0)
                                        pixel: fn() {
                                            let sdf = Sdf2d.viewport(self.pos * self.rect_size)
                                            let s = self.rect_size.x
                                            let sun = #xffc233
                                            let moon = #xe8e2c0
                                            let cloud = #xc9ced6
                                            let dark = #x7b8290
                                            let k = self.kind
                                            if k < 6.5 {
                                                var cx = 0.5
                                                var cy = 0.5
                                                var r = 0.24
                                                if k > 0.5 {
                                                    cx = 0.3
                                                    cy = 0.3
                                                    r = 0.15
                                                }
                                                if self.night > 0.5 {
                                                    sdf.circle(s * cx, s * cy, s * r)
                                                    sdf.circle(s * (cx + r * 0.55), s * (cy - r * 0.3), s * r * 0.85)
                                                    sdf.subtract()
                                                    sdf.fill(moon)
                                                } else {
                                                    sdf.circle(s * cx, s * cy, s * r)
                                                    sdf.fill(sun)
                                                    sdf.circle(s * cx, s * cy, s * r * 1.45)
                                                    sdf.stroke(vec4(1.0, 0.76, 0.2, 0.45), s * 0.05)
                                                }
                                            }
                                            if k > 0.5 {
                                                var c = cloud
                                                if k > 6.5 {
                                                    c = dark
                                                }
                                                var y = -0.08
                                                if k < 1.5 {
                                                    y = 0.1
                                                }
                                                sdf.circle(s * 0.34, s * (0.58 + y), s * 0.14)
                                                sdf.fill(c)
                                                sdf.circle(s * 0.52, s * (0.5 + y), s * 0.19)
                                                sdf.fill(c)
                                                sdf.circle(s * 0.7, s * (0.6 + y), s * 0.13)
                                                sdf.fill(c)
                                                sdf.box(s * 0.3, s * (0.6 + y), s * 0.45, s * 0.13, s * 0.05)
                                                sdf.fill(c)
                                                if k > 2.5 {
                                                    if k < 3.5 {
                                                        sdf.box(s * 0.2, s * 0.8, s * 0.6, s * 0.04, s * 0.02)
                                                        sdf.fill(vec4(0.8, 0.82, 0.86, 0.8))
                                                        sdf.box(s * 0.28, s * 0.9, s * 0.5, s * 0.04, s * 0.02)
                                                        sdf.fill(vec4(0.8, 0.82, 0.86, 0.6))
                                                    }
                                                    if k > 3.5 {
                                                        if k < 4.5 {
                                                            sdf.box(s * 0.3, s * 0.78, s * 0.05, s * 0.14, s * 0.02)
                                                            sdf.fill(#x4aa3ff)
                                                            sdf.box(s * 0.5, s * 0.8, s * 0.05, s * 0.14, s * 0.02)
                                                            sdf.fill(#x4aa3ff)
                                                            sdf.box(s * 0.7, s * 0.78, s * 0.05, s * 0.14, s * 0.02)
                                                            sdf.fill(#x4aa3ff)
                                                        }
                                                    }
                                                    if k > 4.5 {
                                                        if k < 5.5 {
                                                            sdf.circle(s * 0.32, s * 0.84, s * 0.04)
                                                            sdf.fill(#xffffff)
                                                            sdf.circle(s * 0.5, s * 0.9, s * 0.04)
                                                            sdf.fill(#xffffff)
                                                            sdf.circle(s * 0.68, s * 0.84, s * 0.04)
                                                            sdf.fill(#xffffff)
                                                        }
                                                    }
                                                    if k > 5.5 {
                                                        sdf.box(s * 0.26, s * 0.78, s * 0.05, s * 0.14, s * 0.02)
                                                        sdf.fill(#x4aa3ff)
                                                        sdf.box(s * 0.72, s * 0.78, s * 0.05, s * 0.14, s * 0.02)
                                                        sdf.fill(#x4aa3ff)
                                                        sdf.box(s * 0.5, s * 0.66, s * 0.1, s * 0.12, s * 0.02)
                                                        sdf.fill(sun)
                                                        sdf.box(s * 0.44, s * 0.76, s * 0.1, s * 0.12, s * 0.02)
                                                        sdf.fill(sun)
                                                        sdf.box(s * 0.4, s * 0.86, s * 0.08, s * 0.1, s * 0.02)
                                                        sdf.fill(sun)
                                                    }
                                                }
                                            }
                                            return sdf.result
                                        }
                                    }
                                }
                                weather_widget := Button{
                                    reset_hover_on_click: true
                                    width: Fill
                                    height: Fill
                                    text: "Weather\nLoading..."
                                    draw_text +: {
                                        color: ShellText
                                        color_hover: ShellText
                                        color_down: ShellText
                                        text_style: theme.font_bold{font_size: 10}
                                    }
                                    draw_bg +: {
                                        color: uniform(vec4(0.0, 0.0, 0.0, 0.0))
                                        color_hover: uniform(vec4(0.0, 0.0, 0.0, 0.0))
                                        color_down: uniform(vec4(0.0, 0.0, 0.0, 0.0))
                                        border_color: uniform(vec4(0.0, 0.0, 0.0, 0.0))
                                        border_color_hover: uniform(vec4(0.0, 0.0, 0.0, 0.0))
                                        border_color_down: uniform(vec4(0.0, 0.0, 0.0, 0.0))
                                        border_radius: uniform(8.0)
                                        border_size: uniform(0.0)
                                    }
                                }
                            }
                        }

                        app_workspace := View{
                            width: Fill
                            height: Fill
                            flow: Down
                            spacing: 8
                            padding: 16
                            show_bg: true
                            draw_bg.color: ShellBg
                            visible: false

                            calendar_app_panel := View{
                                width: Fill
                                height: Fill
                                flow: Down
                                spacing: 12
                                Label{
                                    height: 38
                                    text: "CALENDAR"
                                    draw_text +: {color: ShellText text_style: theme.font_bold{font_size: 22}}
                                }
                                Label{
                                    width: Fill
                                    height: 42
                                    text: "Events are saved locally as .ics calendar files."
                                    draw_text +: {color: ShellText text_style: theme.font_regular{font_size: 13}}
                                }
                                calendar_event_when_input := AppTextInput{
                                    width: Fill
                                    height: 50
                                    empty_text: "YYYY-MM-DD HH:MM"
                                    autocorrect: Disabled
                                    autocapitalize: None
                                    return_key_type: Next
                                }
                                calendar_event_title_input := AppTextInput{
                                    width: Fill
                                    height: 50
                                    empty_text: "Event title"
                                    autocorrect: Enabled
                                    return_key_type: Done
                                }
                                calendar_save_event_button := PhoneActionButton{text: "Save event"}
                                calendar_app_status := Label{
                                    width: Fill
                                    height: 28
                                    max_lines: 2
                                    text: "Saved event files. Select one to preview."
                                    draw_text +: {color: ShellText text_style: theme.font_regular{font_size: 12}}
                                }
                                calendar_files_browser := mod.widgets.StoredFileBrowser{
                                    width: Fill
                                    height: Fill
                                }
                            }

                            clock_app_panel := View{
                                width: Fill
                                height: Fill
                                flow: Down
                                spacing: 12
                                visible: false
                                Label{
                                    height: 38
                                    text: "CLOCK"
                                    draw_text +: {color: ShellText text_style: theme.font_bold{font_size: 22}}
                                }
                                Label{
                                    width: Fill
                                    height: 44
                                    text: "Alerts need the clock service and a display session. Device wake is not supported."
                                    draw_text +: {color: ShellText text_style: theme.font_regular{font_size: 13}}
                                }
                                timer_seconds_input := AppTextInput{
                                    width: Fill
                                    height: 50
                                    empty_text: "Timer duration in seconds"
                                    input_mode: Numeric
                                    autocorrect: Disabled
                                    return_key_type: Done
                                }
                                clock_timer_button := PhoneActionButton{text: "Start timer"}
                                clock_alarm_input := AppTextInput{
                                    width: Fill
                                    height: 50
                                    empty_text: "Daily alarm time (HH:MM)"
                                    autocorrect: Disabled
                                    autocapitalize: None
                                    return_key_type: Done
                                }
                                clock_save_alarm_button := PhoneActionButton{text: "Save alarm"}
                                clock_app_status := Label{
                                    width: Fill
                                    height: Fill
                                    max_lines: 6
                                    text: "No timer running. No alarm set."
                                    draw_text +: {color: ShellText text_style: theme.font_regular{font_size: 14}}
                                }
                            }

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
                                    height: 84
                                    max_lines: 4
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
                                courier_back := SlateTab{
                                    visible: false
                                    align: Align{x: 0.0 y: 0.5}
                                    padding: Inset{left: 12 right: 12}
                                    draw_text +: {text_style: theme.font_bold{font_size: 13}}
                                }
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
                            courier_mail := ScrollYView{
                                visible: false
                                width: Fill height: Fill flow: Down spacing: 12 padding: 12
                                scroll_bars.scroll_bar_y.show_handle: false
                                scroll_bars.scroll_bar_y.mouse_drag_children: true
                                courier_mail_subject := Label{
                                    width: Fill height: Fit
                                    draw_text +: {color: ShellText text_style: theme.font_bold{font_size: 17}}
                                }
                                courier_mail_from := Label{
                                    width: Fill height: Fit
                                    draw_text +: {color: RemusSecondary text_style: theme.font_regular{font_size: 11}}
                                }
                                courier_mail_body := Label{
                                    width: Fill height: Fit
                                    draw_text +: {color: ShellText text_style: theme.font_regular{font_size: 13}}
                                }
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
                            zephyr_group_back := SlateTab{
                                visible: false
                                align: Align{x: 0.0 y: 0.5}
                                padding: Inset{left: 12 right: 12}
                                draw_text +: {text_style: theme.font_bold{font_size: 13}}
                            }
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
                                zephyr_progress := View{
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
                                    zephyr_play := SlateControl{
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

                        calendar_panel := RoundedView{
                            width: Fill
                            height: 112
                            flow: Down
                            spacing: 4
                            padding: 12
                            draw_bg +: {
                                color: SlateIndigo
                                border_radius: 0
                                border_size: 0
                                border_color: #x161616
                            }
                            calendar_month := CalendarOpenButton{
                                height: 32
                                align: Align{x: 0.0 y: 0.5}
                                draw_bg +: {
                                    color: uniform(SlateIndigo)
                                    color_hover: uniform(SlateIndigo)
                                    color_down: uniform(SlateIndigo)
                                }
                                text: "NEXT EVENT"
                            }
                            View{
                                visible: false
                                width: Fill
                                height: 22
                                flow: Right
                                sunday_label := Label{width: Fill align: Align{x: 0.5 y: 0.5} text: "Su" draw_text +: {color: ShellText text_style: theme.font_bold{font_size: 11}}}
                                monday_label := Label{width: Fill align: Align{x: 0.5 y: 0.5} text: "Mo" draw_text +: {color: ShellText text_style: theme.font_bold{font_size: 11}}}
                                tuesday_label := Label{width: Fill align: Align{x: 0.5 y: 0.5} text: "Tu" draw_text +: {color: ShellText text_style: theme.font_bold{font_size: 11}}}
                                wednesday_label := Label{width: Fill align: Align{x: 0.5 y: 0.5} text: "We" draw_text +: {color: ShellText text_style: theme.font_bold{font_size: 11}}}
                                thursday_label := Label{width: Fill align: Align{x: 0.5 y: 0.5} text: "Th" draw_text +: {color: ShellText text_style: theme.font_bold{font_size: 11}}}
                                friday_label := Label{width: Fill align: Align{x: 0.5 y: 0.5} text: "Fr" draw_text +: {color: ShellText text_style: theme.font_bold{font_size: 11}}}
                                saturday_label := Label{width: Fill align: Align{x: 0.5 y: 0.5} text: "Sa" draw_text +: {color: ShellText text_style: theme.font_bold{font_size: 11}}}
                            }
                            calendar_days := View{
                                visible: false
                                width: Fill
                                height: 32
                                flow: Down
                                spacing: 0
                                View{width: Fill height: Fill flow: Right
                                    day_1 := CalendarDay{} day_2 := CalendarDay{} day_3 := CalendarDay{} day_4 := CalendarDay{} day_5 := CalendarDay{} day_6 := CalendarDay{} day_7 := CalendarDay{}
                                }
                            }
                            events_title := Label{
                                visible: false
                                height: 18
                                text: "UP NEXT"
                                draw_text +: {
                                    color: ShellText
                                    text_style: theme.font_bold{font_size: 11}
                                }
                            }
                            events_text := Label{
                                width: Fill
                                height: 28
                                max_lines: 2
                                text: "No upcoming events. Add entries to events.txt."
                                draw_text +: {
                                    color: ShellText
                                    text_style: theme.font_regular{font_size: 11}
                                }
                            }
                        }

                        utility_title := Label{
                            height: 24
                            text: "SLATES"
                            draw_text +: {
                                color: ShellText
                                text_style: theme.font_bold{font_size: 11}
                            }
                        }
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
                                slate_courier := SlateCommunication{height: 180 text: "COURIER\nCalls, texts, email and contacts"}
                                slate_ambient := View{width: Fill height: 180 flow: Right spacing: 8
                                    slate_weather := SlateTile{
                                        text: "WEATHER\nLoading..."
                                        draw_bg +: {color: uniform(SlateSteel) color_hover: uniform(SlateSteel) color_down: uniform(SlateSteel) color_focus: uniform(SlateSteel)}
                                    }
                                    slate_audio := SlateTile{
                                        text: "ZEPHYR\nMusic"
                                        draw_bg +: {color: uniform(SlateSteel) color_hover: uniform(SlateSteel) color_down: uniform(SlateSteel) color_focus: uniform(SlateSteel)}
                                    }
                                }
                                slate_remus := SlateCommunication{height: 96 text: "REMUS"}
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
                                slate_gallery := SlateGallery{height: 180 text: "GALLERY"}
                                slate_all_apps := SlateTile{
                                    height: 56 text: "ALL APPS  →"
                                    draw_bg +: {
                                        color: uniform(SlatePassive)
                                        color_hover: uniform(SlatePassive)
                                        color_down: uniform(SlatePassive)
                                        color_focus: uniform(SlatePassive)
                                        border_color: uniform(SlatePassiveLine)
                                    }
                                }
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
                                    Label{width: Fill height: Fit text: "EMAIL ACCOUNTS"}
                                    email_accounts := PhoneActionButton{text: "Online accounts (browser sign-in)"}
                                    Label{width: Fill height: Fit text: "CELLULAR / SIM"}
                                    View{width: Fill height: 48 flow: Right spacing: 8
                                        cellular_on := PhoneActionButton{text: "Radio on"}
                                        cellular_off := PhoneActionButton{text: "Radio off"}
                                    }
                                    settings_apn := AppTextInput{width: Fill empty_text: "Carrier APN (unlocked SIM)"}
                                    cellular_connect := PhoneActionButton{text: "Connect mobile data"}
                                    Label{width: Fill height: Fit text: "DISPLAY / AUDIO"}
                                    settings_brightness := AppTextInput{width: Fill empty_text: "Brightness percent (1-100)"}
                                    brightness_apply := PhoneActionButton{text: "Set brightness"}
                                    settings_volume := AppTextInput{width: Fill empty_text: "Speaker volume percent (0-100)"}
                                    volume_apply := PhoneActionButton{text: "Set volume"}
                                    View{width: Fill height: 48 flow: Right spacing: 8
                                        speaker_mute := PhoneActionButton{text: "Toggle speaker mute"}
                                        mic_mute := PhoneActionButton{text: "Toggle mic mute"}
                                    }
                                    Label{width: Fill height: Fit text: "HARDWARE STATUS"}
                                    hardware_status := Label{width: Fill height: Fit max_lines: 100 text: "Hardware status has not been read."}
                                    Label{width: Fill height: Fit text: "DEVICE POWER"}
                                    Label{width: Fill height: Fit text: "Hold Power + Volume Up for 2 seconds, or Ctrl+Alt+P."}
                                    View{width: Fill height: 84 flow: Right spacing: 8
                                        restart_device := UtilityTile{text: "Restart"}
                                        shutdown_device := UtilityTile{text: "Shut down"}
                                    }
                                    power_status := Label{width: Fill height: Fit text: "Choose an action. Unsaved work may be lost."}
                                    View{width: Fill height: 84 flow: Right spacing: 8
                                        confirm_power := UtilityTile{text: "Confirm"}
                                        cancel_power := UtilityTile{text: "Cancel"}
                                    }
                                }
                            app_tiles := View{visible: false width: Fill height: Fit flow: Down spacing: 8
                            View{width: Fill height: 68 flow: Right spacing: 12
                                courier_button := UtilityTile{text: "COURIER"}
                                browser_button := UtilityTile{text: "BROWSER"}
                                camera_button := UtilityTile{text: "CAMERA"}
                            }
                            View{width: Fill height: 68 flow: Right spacing: 12
                                photos_button := UtilityTile{text: "PHOTOS"}
                                maps_button := UtilityTile{text: "MAPS"}
                                music_button := UtilityTile{text: "ZEPHYR"}
                            }
                            View{width: Fill height: 68 flow: Right spacing: 12
                                calendar_button := UtilityTile{text: "CALENDAR"}
                                clock_button := UtilityTile{text: "CLOCK"}
                                weather_button := UtilityTile{text: "WEATHER"}
                            }
                            View{width: Fill height: 68 flow: Right spacing: 12
                                files_button := UtilityTile{text: "FILES"}
                                notes_button := UtilityTile{text: "NOTES"}
                                calculator_button := UtilityTile{text: "CALCULATOR"}
                            }
                            View{width: Fill height: 68 flow: Right spacing: 12
                                settings_button := UtilityTile{text: "SETTINGS"}
                                connectivity_button := UtilityTile{text: "DEVICE STATUS"}
                                View{width: Fill height: Fill}
                            }
                            Label{
                                width: Fill height: Fit max_lines: 8
                                text: "Previous Tabula data and alarms are separate from GNOME apps. Home calendar and weather still use Tabula data."
                            }
                            View{width: Fill height: 68 flow: Right spacing: 12
                                legacy_calendar := UtilityTile{text: "OLD CALENDAR"}
                                legacy_clock := UtilityTile{text: "OLD CLOCK"}
                                legacy_weather := UtilityTile{text: "OLD WEATHER"}
                            }
                            legacy_settings := UtilityTile{text: "TABULA HARDWARE / POWER"}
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
                            show_bg: true
                            draw_bg +: {color: ShellBg}
                        }
                        native_app_back := PhoneActionButton{
                            width: Fill
                            height: 0
                            visible: false
                            text: "Back to Home"
                        }
                        native_app_title := Label{visible: false text: ""}
                        native_app_status := Label{visible: false width: Fill height: Fit max_lines: 4 text: ""}
                    }

                    keyboard_panel := View{
                        width: Fill
                        height: 276
                        flow: Down
                        padding: Inset{left: 4 right: 4 top: 6 bottom: 4}
                        spacing: 2
                        visible: false
                        show_bg: true
                        draw_bg.color: ShellToolbar

                    }
                    keyboard_toolbar := View{
                        width: Fill height: 48 flow: Right spacing: 4
                        show_bg: true
                        draw_bg.color: ShellToolbar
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
    power_menu_after_reader: bool,
    #[rust]
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    power_key_request: String,
    #[rust]
    clock_tick: Option<Timer>,
    #[rust]
    keyboard: InputState,
    #[rust]
    keyboard_tick: Option<Timer>,
    #[rust]
    apps_reveal: Option<AppsReveal>,
    #[rust]
    keyboard_pointer: bool,
    #[rust]
    onboard: Onboard,
    #[rust]
    weather_zip: String,
    #[rust]
    weather_place: String,
    #[rust]
    weather_ticks: u32,
    #[rust]
    weather_offline: bool,
    #[rust]
    event_minute: Option<(i32, u32, u32, u32, u32)>,
    #[rust]
    calendar_day: Option<(i32, u32, u32)>,
    #[rust]
    cached_events: String,
    #[rust]
    current_screen: AppScreen,
    #[rust]
    navigation_gestures: NavigationGestureTracker,
    #[rust]
    store: Option<DataStore>,
    #[rust]
    timer_remaining: Option<u64>,
    #[rust]
    alarm_time: Option<String>,
    #[rust]
    clock_error: Option<String>,
    #[rust]
    native_apps: NativeApps,
    #[rust]
    zephyr: Zephyr,
    #[rust]
    courier: Courier,
    #[rust]
    return_to_courier: bool,
    #[rust]
    hardware_settings: HardwareSettings,
    #[rust]
    hardware_refresh_requested: bool,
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
    #[rust]
    pending_app_usage: Option<(&'static str, &'static str)>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum AppScreen {
    #[default]
    Home,
    Calendar,
    Clock,
    Weather,
    Zephyr,
    Courier,
    NativeReader,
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

fn format_clock_time(hour: u32, minute: u32) -> String {
    let display_hour = match hour % 12 {
        0 => 12,
        value => value,
    };
    format!("{display_hour}:{minute:02} {}", if hour < 12 { "AM" } else { "PM" })
}

fn format_home_clock(hour: u32, minute: u32) -> String {
    let display_hour = match hour % 12 {
        0 => 12,
        value => value,
    };
    format!("{display_hour}:{minute:02}")
}

fn home_slate_size(width: f64) -> f64 {
    ((width - 40.0) / 2.0).max(0.0)
}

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

    fn refresh_app_tiles(&mut self, cx: &mut Cx) {
        let ordered = self.app_usage.clone().unwrap_or_default().ordered();
        for (slot, (_, _, label)) in home_app_slots().into_iter().zip(ordered) {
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
        self.store
            .as_ref()
            .ok_or("Persistent app storage is unavailable.")?
            .save_state("app-usage", &serialized)
            .map_err(|error| format!("Cannot save app usage: {error}"))?;
        self.app_usage = Some(updated);
        Ok(())
    }

    fn show_home(&mut self, cx: &mut Cx) {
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
        self.restore_shell_content(cx);
        self.ui.widget(cx, ids!(header)).set_visible(cx, true);
        self.ui
            .widget(cx, ids!(calendar_panel))
            .set_visible(cx, true);
        self.ui.widget(cx, ids!(utility_title)).set_visible(cx, true);
        self.ui.widget(cx, ids!(apps_scroll)).set_visible(cx, true);
        self.ui
            .widget(cx, ids!(app_workspace))
            .set_visible(cx, false);
        self.ui.widget(cx, ids!(zephyr_panel)).set_visible(cx, false);
        self.ui.widget(cx, ids!(courier_panel)).set_visible(cx, false);
        self.refresh_zephyr_slate(cx);
        self.courier.leave();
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

    /// Contained apps hide the scrolling shell; every non-app screen must undo that.
    fn restore_shell_content(&mut self, cx: &mut Cx) {
        self.ui
            .widget(cx, ids!(native_reader_panel))
            .set_visible(cx, false);
        self.ui
            .widget(cx, ids!(shell_content_scroll))
            .set_visible(cx, true);
    }

    fn show_workspace(&mut self, cx: &mut Cx, screen: AppScreen) {
        self.ui
            .widget(cx, ids!(shell_content_scroll))
            .set_visible(cx, screen != AppScreen::NativeReader);
        self.current_screen = screen;
        self.ui.widget(cx, ids!(header)).set_visible(cx, false);
        self.ui
            .widget(cx, ids!(calendar_panel))
            .set_visible(cx, false);
        self.ui.widget(cx, ids!(utility_title)).set_visible(cx, false);
        self.ui.widget(cx, ids!(apps_scroll)).set_visible(cx, false);
        self.ui
            .widget(cx, ids!(app_workspace))
            .set_visible(cx, !matches!(screen, AppScreen::Zephyr | AppScreen::Courier));
        self.ui
            .widget(cx, ids!(zephyr_panel))
            .set_visible(cx, screen == AppScreen::Zephyr);
        self.ui
            .widget(cx, ids!(courier_panel))
            .set_visible(cx, screen == AppScreen::Courier);
        let mut scroll = self.ui.widget(cx, ids!(shell_content_scroll));
        // These have lists that scroll by themselves.
        let fixed = matches!(screen, AppScreen::Zephyr | AppScreen::Courier);
        script_apply_eval!(cx, scroll, {scroll_bars.ignore_scroll_input: #(fixed)});
        self.refresh_navigation_clock(cx);
        for (id, visible) in [
            (ids!(calendar_app_panel), screen == AppScreen::Calendar),
            (ids!(clock_app_panel), screen == AppScreen::Clock),
            (ids!(weather_app_panel), screen == AppScreen::Weather),
            (ids!(native_reader_panel), screen == AppScreen::NativeReader),
        ] {
            self.ui.widget(cx, id).set_visible(cx, visible);
        }
        match screen {
            AppScreen::Calendar => self.refresh_calendar_list(cx),
            AppScreen::Clock => {
                self.refresh_clock_status(cx);
                if let Some(alarm) = self.alarm_time.as_deref() {
                    self.ui
                        .text_input(cx, ids!(clock_alarm_input))
                        .set_text(cx, alarm);
                }
            }
            _ => {}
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
        self.ui.button(cx, ids!(slate_audio)).set_text(cx, &text);
    }

    fn poll_zephyr(&mut self, cx: &mut Cx) {
        let open = self.current_screen == AppScreen::Zephyr;
        if self.zephyr.poll(cx, &self.ui, self.store.as_ref(), open) {
            self.refresh_zephyr_slate(cx);
        }
    }

    /// Without a tab, Courier shows the page that it has chosen itself.
    fn open_courier(&mut self, cx: &mut Cx, tab: Option<Tab>) {
        if tab.is_some() {
            if let Err(error) = self.record_app_usage("courier") {
                log!("mobile-os-shell: {error}");
            }
        }
        if self.current_screen == AppScreen::NativeReader {
            if let Err(error) = self.native_apps.set_backgrounded(true) {
                log!("mobile-os-shell: {error}");
            }
        }
        self.restore_shell_content(cx);
        self.ui.widget(cx, ids!(power_settings)).set_visible(cx, false);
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
                    if let Err(error) = self.open_client_app(cx, "online-accounts", AppScreen::Courier) {
                        self.courier.say(format!("Online accounts unavailable: {error}"));
                        self.open_courier(cx, None);
                    }
                }
                Wish::OpenFile { path, kind } => {
                    if let Err(error) = self.open_file(cx, &kind, path) {
                        self.courier.say(format!("The file was saved in Downloads. {error}"));
                        self.open_courier(cx, None);
                    }
                }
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
        if self.current_screen == AppScreen::NativeReader {
            self.close_native_app(cx);
        } else if self.current_screen != AppScreen::Home
            || self.ui.widget(cx, ids!(power_settings)).visible()
        {
            self.show_home(cx);
        }
    }

    fn navigate_home(&mut self, cx: &mut Cx) {
        if self.current_screen == AppScreen::NativeReader {
            match self.native_apps.set_backgrounded(true) {
                Ok(()) => {
                    self.return_to_courier = false;
                    self.ui.label(cx, ids!(utility_status)).set_text(cx, "");
                    self.show_home(cx);
                }
                Err(error) => {
                    log!("mobile-os-shell: {error}");
                    self.ui.label(cx, ids!(native_app_status)).set_text(cx, &error);
                    self.ui.widget(cx, ids!(native_app_status)).set_visible(cx, true);
                }
            }
            return;
        }
        if self.current_screen != AppScreen::Home
            || self.ui.widget(cx, ids!(power_settings)).visible()
        {
            self.show_home(cx);
        } else {
            self.ui
                .widget(cx, ids!(apps_scroll))
                .set_scroll_pos(cx, Vec2d::default());
        }
    }

    fn persist_record(
        &self,
        kind: FileKind,
        extension: &str,
        contents: &str,
    ) -> Result<PathBuf, String> {
        self.store
            .as_ref()
            .ok_or_else(|| "Persistent app storage is unavailable.".to_string())?
            .save_record(kind, extension, contents)
            .map_err(|error| format!("Could not save file: {error}"))
    }

    fn close_native_app(&mut self, cx: &mut Cx) {
        let status = match self.native_apps.request_close() {
            Ok(()) => "Close the app or resolve its save prompt to return.".to_string(),
            Err(error) => {
                log!("mobile-os-shell: {error}");
                error
            }
        };
        self.ui
            .label(cx, ids!(native_app_status))
            .set_text(cx, &status);
        self.ui.widget(cx, ids!(native_app_status)).set_visible(cx, true);
    }

    fn update_native_surface(&mut self, cx: &mut Cx) {
        if self.current_screen != AppScreen::NativeReader {
            return;
        }
        let area = self.ui.widget(cx, ids!(native_app_surface)).area();
        let rect = area.rect(cx);
        let dpi = cx.get_dpi_factor_of(&area);
        let bounds = (
            (rect.pos.x * dpi).round() as i32,
            (rect.pos.y * dpi).round() as i32,
            (rect.size.x * dpi).round().max(0.0) as u32,
            (rect.size.y * dpi).round().max(0.0) as u32,
        );
        if let Err(error) = self.native_apps.update_bounds(bounds) {
            log!("mobile-os-shell: {error}");
            self.ui
                .label(cx, ids!(native_app_status))
                .set_text(cx, &error);
            self.ui.widget(cx, ids!(native_app_status)).set_visible(cx, true);
        }
    }

    /// Opens the contained open-source client for a home app. Errors when the
    /// client cannot run in the current session; there are no built-in fallbacks.
    fn open_client_app(
        &mut self,
        cx: &mut Cx,
        app_id: &str,
        origin: AppScreen,
    ) -> Result<String, String> {
        #[cfg(target_os = "linux")]
        {
            let root = self
                .store
                .as_ref()
                .map(|store| store.root().to_path_buf())
                .ok_or("Persistent app storage is unavailable.")?;
            let name = self.native_apps.launch_client(app_id, root)?;
            self.pending_app_usage = HOME_APPS
                .iter()
                .find(|(id, _, _)| *id == app_id)
                .map(|(id, _, _)| (*id, name));
            self.return_to_courier = origin == AppScreen::Courier;
            Ok(self.show_opening(cx, name))
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (cx, origin);
            Err(format!(
                "Open-source client for {app_id} requires the Linux X11 session."
            ))
        }
    }

    /// Opens a file from Courier in the contained app for its kind.
    fn open_file(&mut self, cx: &mut Cx, kind: &str, path: PathBuf) -> Result<String, String> {
        #[cfg(target_os = "linux")]
        {
            let root = self
                .store
                .as_ref()
                .map(|store| store.root().to_path_buf())
                .ok_or("Persistent app storage is unavailable.")?;
            let name = self.native_apps.open_file(kind, path, root)?;
            self.return_to_courier = true;
            Ok(self.show_opening(cx, name))
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (cx, path);
            Err(format!("Opening {kind} files requires the Linux X11 session."))
        }
    }

    #[cfg(target_os = "linux")]
    fn show_opening(&mut self, cx: &mut Cx, name: &str) -> String {
        let back = "Back to Home";
        self.show_workspace(cx, AppScreen::NativeReader);
        self.ui.widget(cx, ids!(native_app_status)).set_visible(cx, true);
        self.ui.button(cx, ids!(native_app_back)).set_text(cx, back);
        self.ui.label(cx, ids!(native_app_title)).set_text(cx, name);
        self.ui.label(cx, ids!(native_app_status)).set_text(
            cx,
            &format!("Opening {name}… Tap Home to leave it loading."),
        );
        format!("Opening {name}…")
    }

    fn poll_native_apps(&mut self, cx: &mut Cx) {
        match self.native_apps.activity() {
            Ok(Some((title, back))) => {
                let back = if back == "Back to Home" && self.power_menu_after_reader {
                    "Back to Settings"
                } else {
                    &back
                };
                if self.current_screen == AppScreen::NativeReader {
                    self.ui
                        .label(cx, ids!(native_app_title))
                        .set_text(cx, &title);
                    self.ui.button(cx, ids!(native_app_back)).set_text(cx, back);
                    self.ui.widget(cx, ids!(native_app_status)).set_visible(cx, false);
                    self.ui.label(cx, ids!(native_app_status)).set_text(
                        cx,
                        "Links and attachments open here. Back returns to the previous app.",
                    );
                    // Home still says that the app is opening.
                    self.ui.label(cx, ids!(utility_status)).set_text(cx, "");
                }
                if self.pending_app_usage.is_some_and(|(_, name)| name == title) {
                    if let Some((id, _)) = self.pending_app_usage.take() {
                        if let Err(error) = self.record_app_usage(id) {
                            log!("mobile-os-shell: {error}");
                            self.ui.label(cx, ids!(native_app_status)).set_text(cx, &error);
                            self.ui.widget(cx, ids!(native_app_status)).set_visible(cx, true);
                        }
                    }
                }
            }
            Err(error) => {
                log!("mobile-os-shell: {error}");
                self.ui
                    .label(cx, ids!(native_app_status))
                    .set_text(cx, &error);
                self.ui.widget(cx, ids!(native_app_status)).set_visible(cx, true);
            }
            Ok(None) => {}
        }
        if let Some((foreground, result)) = self.native_apps.poll() {
            if !foreground {
                if let Err(error) = result {
                    log!("mobile-os-shell: background app failed: {error}");
                    self.ui.label(cx, ids!(utility_status)).set_text(cx, &error);
                }
                return;
            }
            self.pending_app_usage = None;
            if std::mem::take(&mut self.return_to_courier) && self.current_screen == AppScreen::NativeReader {
                if let Err(error) = result {
                    log!("mobile-os-shell: {error}");
                    self.courier.say(format!("Could not run app: {error}"));
                }
                self.open_courier(cx, None);
                return;
            }
            if self.current_screen == AppScreen::NativeReader {
                self.show_home(cx);
            }
            if result.is_err() {
                self.ui
                    .widget(cx, ids!(apps_scroll))
                    .set_scroll_pos(cx, Vec2d::default());
            }
            let status = result.unwrap_or_else(|error| format!("Could not run app: {error}"));
            self.ui
                .label(cx, ids!(utility_status))
                .set_text(cx, &status);
            if self.power_menu_after_reader {
                self.power_menu_after_reader = false;
                self.open_power_settings(cx);
            }
        }
    }

    fn refresh_category_browser(
        &mut self,
        cx: &mut Cx,
        kind: FileKind,
        browser_id: &[LiveId],
        status_id: &[LiveId],
        empty_status: &str,
    ) {
        let Some(store) = self.store.as_ref() else {
            self.ui
                .label(cx, status_id)
                .set_text(cx, "Persistent app storage is unavailable.");
            if let Some(mut browser) = self
                .ui
                .widget(cx, browser_id)
                .borrow_mut::<file_browser::StoredFileBrowser>()
            {
                browser.set_files(cx, Vec::new())
            }
            return;
        };
        match store.list_files() {
            Ok(files) => {
                let files = files
                    .into_iter()
                    .filter(|file| file.kind == kind)
                    .collect::<Vec<_>>();
                let status = if files.is_empty() {
                    empty_status.to_string()
                } else {
                    format!("{} saved · select a file to preview.", files.len())
                };
                self.ui.label(cx, status_id).set_text(cx, &status);
                if let Some(mut browser) = self
                    .ui
                    .widget(cx, browser_id)
                    .borrow_mut::<file_browser::StoredFileBrowser>()
                {
                    browser.set_files(cx, files);
                }
            }
            Err(error) => {
                log!(
                    "mobile-os-shell: could not list {} files: {error}",
                    kind.label()
                );
                self.ui.label(cx, status_id).set_text(
                    cx,
                    &format!("Unable to list {} files; see the shell log.", kind.label()),
                );
            }
        }
    }

    fn refresh_calendar_list(&mut self, cx: &mut Cx) {
        self.refresh_category_browser(
            cx,
            FileKind::Calendar,
            ids!(calendar_files_browser),
            ids!(calendar_app_status),
            "No saved events yet.",
        );
    }

    fn refresh_clock_status(&mut self, cx: &mut Cx) {
        match clock::request("status", None) {
            Ok(status) => {
                self.timer_remaining = status.remaining;
                self.alarm_time = status.alarm;
                self.ui.button(cx, ids!(clock_timer_button)).set_text(
                    cx,
                    if self.timer_remaining.is_some() {
                        "Stop timer"
                    } else {
                        "Start timer"
                    },
                );
                let timer = self
                    .timer_remaining
                    .map(format_timer)
                    .unwrap_or_else(|| "No timer running".to_string());
                let alarm = self
                    .alarm_time
                    .as_deref()
                    .map(|time| format!("Daily alarm: {time}"))
                    .unwrap_or_else(|| "No alarm set".to_string());
                let warning = status
                    .warning
                    .map(|text| format!("\n{text}"))
                    .unwrap_or_default();
                let error = self
                    .clock_error
                    .as_deref()
                    .map(|text| format!("\n{text}"))
                    .unwrap_or_default();
                self.ui
                    .label(cx, ids!(clock_app_status))
                    .set_text(cx, &format!("{timer}\n{alarm}{warning}{error}"));
            }
            Err(error) => {
                self.ui
                    .label(cx, ids!(clock_app_status))
                    .set_text(cx, &error);
            }
        }
    }

    fn save_calendar_event(&mut self, cx: &mut Cx) {
        let when = self
            .ui
            .text_input(cx, ids!(calendar_event_when_input))
            .text();
        let title = self
            .ui
            .text_input(cx, ids!(calendar_event_title_input))
            .text();
        let parsed = match parse_local_event(&format!("{when} | {title}")) {
            Ok(Some(event)) => event,
            Ok(None) => {
                self.ui
                    .label(cx, ids!(calendar_app_status))
                    .set_text(cx, "Enter a date, time, and event title.");
                return;
            }
            Err(error) => {
                self.ui
                    .label(cx, ids!(calendar_app_status))
                    .set_text(cx, &format!("Event not saved: {error}."));
                return;
            }
        };
        let (year, month, day, hour, minute) = parsed.timestamp;
        let contents = format!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Mobile OS//Calendar//EN\r\nBEGIN:VEVENT\r\nDTSTART:{year:04}{month:02}{day:02}T{hour:02}{minute:02}00\r\nSUMMARY:{}\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n",
            escape_ical(&parsed.title)
        );
        match self.persist_record(FileKind::Calendar, "ics", &contents) {
            Ok(path) => {
                self.ui.label(cx, ids!(calendar_app_status)).set_text(
                    cx,
                    &format!(
                        "Event saved locally: {}",
                        path.file_name().unwrap_or_default().to_string_lossy()
                    ),
                );
                self.event_minute = None;
                self.cached_events.clear();
                self.update_clock(cx);
                self.refresh_calendar_list(cx);
            }
            Err(error) => {
                log!("mobile-os-shell: {error}");
                self.ui
                    .label(cx, ids!(calendar_app_status))
                    .set_text(cx, &error);
            }
        }
    }

    fn set_weather_status(&mut self, cx: &mut Cx, widget_text: Option<&str>, status: &str) {
        if let Some(text) = widget_text {
            self.ui.button(cx, ids!(weather_widget)).set_text(cx, text);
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
        let Some(store) = self.store.as_ref() else {
            self.set_weather_status(cx, None, "Persistent app storage is unavailable.");
            return;
        };
        if let Err(error) = store.save_state("weather-zip", zip) {
            log!("mobile-os-shell: could not save weather ZIP: {error}");
            self.set_weather_status(cx, None, &format!("Could not save ZIP: {error}"));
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
            match response {
                NetworkResponse::HttpResponse {
                    request_id,
                    response,
                } => {
                    let body = compact_json(&response.body_string().unwrap_or_default());
                    let ok = response.status_code == 200;
                    if *request_id == live_id!(weather_geocode) {
                        self.weather_offline = false;
                        let lat = json_value(&body, "latitude").filter(|_| ok);
                        let lon = json_value(&body, "longitude").filter(|_| ok);
                        let (Some(lat), Some(lon)) = (lat, lon) else {
                            let zip = self.weather_zip.clone();
                            self.set_weather_status(
                                cx,
                                Some("Weather\nBad ZIP"),
                                &format!("ZIP {zip} was not found. Enter another ZIP code."),
                            );
                            continue;
                        };
                        let place = json_value(&body, "place name").unwrap_or_default();
                        let state = json_value(&body, "state abbreviation").unwrap_or_default();
                        self.weather_place = format!("{place}, {state}");
                        let (Ok(lat), Ok(lon)) = (lat.parse::<f64>(), lon.parse::<f64>()) else {
                            self.set_weather_status(
                                cx,
                                Some("Weather\nBad ZIP"),
                                "ZIP lookup returned no usable location.",
                            );
                            continue;
                        };
                        nws_request(
                            cx,
                            live_id!(weather_points),
                            format!("https://api.weather.gov/points/{lat:.4},{lon:.4}"),
                        );
                    } else if *request_id == live_id!(weather_points) {
                        match json_string(&body, "observationStations").filter(|_| ok) {
                            Some(url) => {
                                nws_request(cx, live_id!(weather_stations), url);
                            }
                            None => self.set_weather_status(
                                cx,
                                Some("Weather\nUnavailable"),
                                "The National Weather Service has no data for this location (US only).",
                            ),
                        }
                    } else if *request_id == live_id!(weather_stations) {
                        let station = body
                            .split_once("\"observationStations\":[\"")
                            .and_then(|(_, rest)| rest.split_once('"'))
                            .map(|(url, _)| url.to_string())
                            .filter(|_| ok);
                        match station {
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
                    } else if *request_id == live_id!(weather_forecast) {
                        let field = |name: &str| {
                            body.split_once(&format!("\"{name}\": {{"))
                                .or_else(|| body.split_once(&format!("\"{name}\":{{")))
                                .and_then(|(_, rest)| json_value(rest, "value"))
                                .and_then(|v| v.parse::<f32>().ok())
                        };
                        let temp = field("temperature").map(|c| c * 9.0 / 5.0 + 32.0);
                        let wind = field("windSpeed").map(|kmh| kmh * 0.621_371);
                        let humidity = field("relativeHumidity").unwrap_or(0.0);
                        let precip = field("precipitationLastHour")
                            .map(|mm| mm / 25.4)
                            .unwrap_or(0.0);
                        let description = json_string(&body, "textDescription")
                            .filter(|text| !text.is_empty())
                            .unwrap_or_else(|| "Conditions".to_string());
                        let icon_url = json_string(&body, "icon").unwrap_or_default();
                        let (kind, night) = weather_icon_from_nws(&icon_url);
                        let Some(temp) = temp.filter(|_| ok) else {
                            self.set_weather_status(
                                cx,
                                Some("Weather\nUnavailable"),
                                "The nearest station reported no current temperature. Try again shortly.",
                            );
                            continue;
                        };
                        let station = body
                            .split_once("/stations/")
                            .and_then(|(_, rest)| rest.split('/').next())
                            .unwrap_or_default()
                            .to_string();
                        let wind = wind.unwrap_or(0.0);
                        let short: String = if description.chars().count() > 9 {
                            description.chars().take(8).chain(['…']).collect()
                        } else {
                            description.clone()
                        };
                        let widget = format!("{temp:.0}°F\n{short}");
                        let status = format!(
                            "{} (ZIP {})\n{temp:.0}°F · {description}\nPrecipitation (last hour) {precip:.2} in\nHumidity {humidity:.0}%\nWind {wind:.0} mph\nSource: National Weather Service station {station}.",
                            self.weather_place, self.weather_zip,
                        );
                        self.set_weather_status(cx, Some(&widget), &status);
                        let mut icon = self.ui.widget(cx, ids!(weather_icon));
                        let night_value = if night { 1.0f32 } else { 0.0 };
                        script_apply_eval!(cx, icon, {
                            draw_bg.kind: #(kind)
                            draw_bg.night: #(night_value)
                        });
                        icon.redraw(cx);
                    } else if *request_id == live_id!(weather_locate) {
                        match json_value(&body, "postal")
                            .filter(|zip| ok && valid_zip(zip.split('-').next().unwrap_or("")))
                        {
                            Some(postal) => {
                                let zip = postal.split('-').next().unwrap_or("").to_string();
                                self.save_weather_zip(cx, &zip);
                            }
                            None => self.set_weather_status(
                                cx,
                                None,
                                "Location lookup did not return a US ZIP code. Enter one manually.",
                            ),
                        }
                    }
                }
                NetworkResponse::HttpError { request_id, error }
                    if (*request_id == live_id!(weather_geocode)
                        || *request_id == live_id!(weather_points)
                        || *request_id == live_id!(weather_stations)
                        || *request_id == live_id!(weather_forecast)
                        || *request_id == live_id!(weather_locate)) =>
                {
                    if !self.weather_offline {
                        log!("mobile-os-shell: weather request failed: {error:?}");
                    }
                    self.weather_offline = true;
                    self.set_weather_status(
                        cx,
                        Some("Weather\nOffline"),
                        "Could not reach the weather service. Check the network connection.",
                    );
                }
                _ => {}
            }
        }
    }

    fn save_alarm(&mut self, cx: &mut Cx) {
        let value = self.ui.text_input(cx, ids!(clock_alarm_input)).text();
        let alarm = value.trim().to_ascii_lowercase();
        if alarm != "off" && !valid_alarm_time(&alarm) {
            self.clock_error =
                Some("Enter a 24-hour alarm time such as 07:30, or type off.".to_string());
            self.refresh_clock_status(cx);
            return;
        }
        match clock::request("set-alarm", Some(&alarm)) {
            Ok(_) => {
                self.clock_error = None;
                self.ui
                    .text_input(cx, ids!(clock_alarm_input))
                    .set_text(cx, &alarm);
                self.refresh_clock_status(cx);
            }
            Err(error) => {
                log!("mobile-os-shell: {error}");
                self.clock_error = Some(error);
                self.refresh_clock_status(cx);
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
        for id in [ids!(slate_courier), ids!(slate_ambient), ids!(slate_gallery)] {
            let mut slate = self.ui.widget(cx, id);
            script_apply_eval!(cx, slate, {height: #(slate_size)});
        }
        let mut month = self.ui.widget(cx, ids!(calendar_month));
        script_apply_eval!(cx, month, {draw_text.text_style.font_size: #(16.0 * scale)});
        let mut events_title = self.ui.widget(cx, ids!(events_title));
        script_apply_eval!(cx, events_title, {draw_text.text_style.font_size: #(11.0 * scale)});
        let mut events_text = self.ui.widget(cx, ids!(events_text));
        script_apply_eval!(cx, events_text, {draw_text.text_style.font_size: #(11.0 * scale)});
        let mut utility_title = self.ui.widget(cx, ids!(utility_title));
        script_apply_eval!(cx, utility_title, {draw_text.text_style.font_size: #(11.0 * scale)});
        let mut utility_status = self.ui.widget(cx, ids!(utility_status));
        script_apply_eval!(cx, utility_status, {draw_text.text_style.font_size: #(10.0 * scale)});

        let font_targets: &[(&[LiveId], f64)] = &[
            (ids!(calendar_days.day_1), 13.0),
            (ids!(calendar_days.day_2), 13.0),
            (ids!(calendar_days.day_3), 13.0),
            (ids!(calendar_days.day_4), 13.0),
            (ids!(calendar_days.day_5), 13.0),
            (ids!(calendar_days.day_6), 13.0),
            (ids!(calendar_days.day_7), 13.0),
            (ids!(sunday_label), 11.0),
            (ids!(monday_label), 11.0),
            (ids!(tuesday_label), 11.0),
            (ids!(wednesday_label), 11.0),
            (ids!(thursday_label), 11.0),
            (ids!(friday_label), 11.0),
            (ids!(saturday_label), 11.0),
            (ids!(courier_button), 14.0),
            (ids!(calendar_save_event_button), 14.0),
            (ids!(clock_timer_button), 14.0),
            (ids!(clock_save_alarm_button), 14.0),
            (ids!(camera_button), 14.0),
            (ids!(settings_button), 14.0),
            (ids!(files_button), 14.0),
            (ids!(maps_button), 14.0),
            (ids!(music_button), 14.0),
            (ids!(weather_widget), 10.0),
            (ids!(weather_save_button), 14.0),
            (ids!(weather_locate_button), 14.0),
            (ids!(notes_button), 14.0),
            (ids!(calculator_button), 14.0),
            (ids!(browser_button), 14.0),
            (ids!(connectivity_button), 14.0),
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
        for id in [
            ids!(courier_button),
            ids!(camera_button),
            ids!(photos_button),
            ids!(music_button),
            ids!(maps_button),
            ids!(calendar_button),
            ids!(clock_button),
            ids!(weather_button),
            ids!(files_button),
            ids!(notes_button),
            ids!(calculator_button),
            ids!(browser_button),
            ids!(settings_button),
            ids!(connectivity_button),
        ] {
            let mut widget = self.ui.widget(cx, id);
            script_apply_eval!(cx, widget, {draw_text.text_style.font_size: #(grid_font)});
        }
    }

    fn update_clock(&mut self, cx: &mut Cx) {
        let now = makepad_civil_time::local_now();
        let time = format_home_clock(now.hour, now.minute);
        let minute_key = (now.year, now.month, now.day, now.hour, now.minute);

        if self.event_minute != Some(minute_key) {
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
            let day_labels = [
                ids!(calendar_days.day_1),
                ids!(calendar_days.day_2),
                ids!(calendar_days.day_3),
                ids!(calendar_days.day_4),
                ids!(calendar_days.day_5),
                ids!(calendar_days.day_6),
                ids!(calendar_days.day_7),
            ];
            for (label_id, date) in day_labels
                .into_iter()
                .zip(calendar_week(now.year, now.month, now.day))
            {
                let mut cell = self.ui.widget(cx, label_id);
                let is_today = date == (now.year, now.month, now.day);
                let (highlight, ink) = if is_today {
                    (1.0f32, vec4(0.08, 0.08, 0.08, 1.0))
                } else {
                    (0.0f32, shell_colors(cx).text)
                };
                script_apply_eval!(cx, cell, {draw_bg.today: #(highlight)});
                let mut label = cell.label(cx, ids!(text));
                label.set_text(cx, &date.2.to_string());
                script_apply_eval!(cx, label, {draw_text.color: #(ink)});
                cell.redraw(cx);
            }
        }
        if self.event_minute != Some(minute_key) {
            self.cached_events = upcoming_events_text(now, self.store.as_ref());
            self.event_minute = Some(minute_key);
            self.ui
                .label(cx, ids!(events_text))
                .set_text(cx, &self.cached_events);
        }

        if self.current_screen == AppScreen::Clock {
            self.refresh_clock_status(cx);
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
        if app_id == "courier" {
            self.open_courier(cx, Some(Tab::Inbox));
            return;
        }
        let status = match self.open_client_app(cx, app_id, AppScreen::Home) {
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
        if self.current_screen == AppScreen::NativeReader {
            self.power_menu_after_reader = true;
            self.close_native_app(cx);
            return;
        }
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
        self.ui.redraw(cx);
        self.request_hardware_setting(cx, "refresh", "", "");
    }

    fn request_hardware_setting(&mut self, cx: &mut Cx, action: &str, value: &str, secret: &str) {
        let message = match self.hardware_settings.request(action, value, secret) {
            Ok(()) => {
                self.hardware_refresh_requested = action == "refresh";
                "Reading hardware / applying request...".to_string()
            }
            Err(error) => {
                log!("mobile-os-shell: {error}");
                error
            }
        };
        self.ui
            .label(cx, ids!(settings_result))
            .set_text(cx, &message);
    }

    fn poll_hardware_settings(&mut self, cx: &mut Cx) {
        if let Some(result) = self.hardware_settings.poll() {
            let failed = result.is_err();
            let message = match result {
                Ok(message) => message,
                Err(error) => {
                    log!("mobile-os-shell: {error}");
                    error
                }
            };
            if self.hardware_refresh_requested {
                self.ui
                    .label(cx, ids!(hardware_status))
                    .set_text(cx, &message);
                self.ui.label(cx, ids!(settings_result)).set_text(
                    cx,
                    if failed {
                        &message
                    } else {
                        "Hardware status refreshed. Details are below."
                    },
                );
            } else {
                self.ui
                    .label(cx, ids!(settings_result))
                    .set_text(cx, &message);
            }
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
                shell_colors(cx).text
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
        #[cfg(target_os = "linux")]
        match fs::read_to_string("/run/mobile-os-power/request") {
            Ok(request) => self.power_key_request = request,
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                log!("mobile-os-shell: cannot initialize power-key request: {error}");
            }
            _ => {}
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
                    Ok(usage) => {
                        self.app_usage = Some(usage);
                        self.refresh_app_tiles(cx);
                    }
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
                #[cfg(target_os = "linux")]
                let root = store.root().to_path_buf();
                #[cfg(target_os = "linux")]
                if let Err(error) = self.onboard.start(&root.join("keyboard").join("onboard")) {
                    log!("mobile-os-shell: keyboard: {error}");
                }
                self.zephyr.load_settings(&store);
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
        self.update_font_sizes(cx);
        self.update_clock(cx);
        self.update_battery_bar(cx);
        self.refresh_clock_status(cx);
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
        if self.current_screen == AppScreen::Courier {
            self.courier.handle_actions(cx, &self.ui, actions);
            self.grant_courier_wishes(cx);
        }
        if self.ui.button(cx, ids!(battery_percentage_toggle)).clicked(actions) {
            let show = !self.show_battery_percentage;
            let result = self.store.as_ref()
                .ok_or_else(|| "Persistent app storage is unavailable.".to_string())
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
                .open_client_app(cx, "settings", AppScreen::Home)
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
                .store
                .as_ref()
                .ok_or_else(|| "Persistent app storage is unavailable.".to_string())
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
        for (id, action, input) in [
            (ids!(settings_refresh), "refresh", None),
            (ids!(wifi_on), "wifi-on", None),
            (ids!(wifi_off), "wifi-off", None),
            (ids!(wifi_scan), "wifi-scan", None),
            (ids!(wifi_disconnect), "wifi-disconnect", None),
            (
                ids!(wifi_connect),
                "wifi-connect",
                Some(ids!(settings_ssid)),
            ),
            (ids!(bluetooth_on), "bluetooth-on", None),
            (ids!(bluetooth_off), "bluetooth-off", None),
            (ids!(bluetooth_scan), "bluetooth-scan", None),
            (
                ids!(bluetooth_connect),
                "bluetooth-connect",
                Some(ids!(settings_bluetooth_address)),
            ),
            (
                ids!(bluetooth_disconnect),
                "bluetooth-disconnect",
                Some(ids!(settings_bluetooth_address)),
            ),
            (ids!(cellular_on), "cellular-on", None),
            (ids!(cellular_off), "cellular-off", None),
            (
                ids!(cellular_connect),
                "cellular-connect",
                Some(ids!(settings_apn)),
            ),
            (
                ids!(brightness_apply),
                "brightness",
                Some(ids!(settings_brightness)),
            ),
            (ids!(volume_apply), "volume", Some(ids!(settings_volume))),
            (ids!(speaker_mute), "speaker-mute", None),
            (ids!(mic_mute), "mic-mute", None),
        ] {
            if self.ui.button(cx, id).clicked(actions) {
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
        for (button, client) in [
            (ids!(system_settings), "settings"),
            (ids!(bluetooth_pairing), "bluetooth-settings"),
            (ids!(email_accounts), "online-accounts"),
        ] {
            if self.ui.button(cx, button).clicked(actions) {
                match self.open_client_app(cx, client, AppScreen::Home) {
                    Ok(_) => {
                        self.power_menu_after_reader = true;
                        self.ui
                            .button(cx, ids!(native_app_back))
                            .set_text(cx, "Back to Settings");
                    }
                    Err(error) => {
                        log!("mobile-os-shell: {error}");
                        self.ui
                            .label(cx, ids!(settings_result))
                            .set_text(cx, &error);
                    }
                }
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
                    Ok(()) => "Device power request accepted.".to_string(),
                    Err(error) => {
                        log!("mobile-os-shell: {error}");
                        error
                    }
                };
                self.ui.label(cx, ids!(power_status)).set_text(cx, &message);
            }
        }
        self.handle_keyboard_actions(cx, actions);
        if self.ui.button(cx, ids!(native_app_back)).clicked(actions) {
            self.close_native_app(cx);
        }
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
            (ids!(slate_gallery), "Gallery", "photos"),
        ] {
            if self.ui.button(cx, button).clicked(actions) {
                self.activate_utility(cx, name, app_id);
            }
        }
        if self.ui.button(cx, ids!(calendar_month)).clicked(actions) {
            self.activate_utility(cx, "Calendar", "calendar");
        } else if self.ui.button(cx, ids!(time_label)).clicked(actions) {
            self.activate_utility(cx, "Clock", "clock");
        } else if self.ui.button(cx, ids!(weather_widget)).clicked(actions) {
            self.activate_utility(cx, "Weather", "weather");
        } else if self.ui.button(cx, ids!(legacy_calendar)).clicked(actions) {
            self.show_workspace(cx, AppScreen::Calendar);
        } else if self.ui.button(cx, ids!(legacy_clock)).clicked(actions) {
            self.show_workspace(cx, AppScreen::Clock);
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
        } else if self
            .ui
            .button(cx, ids!(calendar_save_event_button))
            .clicked(actions)
        {
            self.save_calendar_event(cx);
        } else if self
            .ui
            .button(cx, ids!(clock_timer_button))
            .clicked(actions)
        {
            if self.timer_remaining.is_some() {
                match clock::request("stop-timer", None) {
                    Ok(_) => {
                        self.clock_error = None;
                        self.refresh_clock_status(cx);
                    }
                    Err(error) => {
                        self.clock_error = Some(error);
                        self.refresh_clock_status(cx);
                    }
                }
            } else {
                let duration = self
                    .ui
                    .text_input(cx, ids!(timer_seconds_input))
                    .text()
                    .trim()
                    .parse::<u64>();
                match duration {
                    Ok(seconds) if (1..=604_800).contains(&seconds) => {
                        match clock::request("start-timer", Some(&seconds.to_string())) {
                            Ok(_) => {
                                self.clock_error = None;
                                self.refresh_clock_status(cx);
                            }
                            Err(error) => {
                                self.clock_error = Some(error);
                                self.refresh_clock_status(cx);
                            }
                        }
                    }
                    _ => {
                        self.clock_error =
                            Some("Enter a timer duration from 1 to 604800 seconds.".to_string());
                        self.refresh_clock_status(cx);
                    }
                }
            }
        } else if self
            .ui
            .button(cx, ids!(clock_save_alarm_button))
            .clicked(actions)
        {
            self.save_alarm(cx);
        }

        {
            let ordered = self.app_usage.clone().unwrap_or_default().ordered();
            for (button_id, (app_id, name, _)) in home_app_slots().into_iter().zip(ordered) {
                if self.ui.button(cx, button_id).clicked(actions) {
                    self.activate_utility(cx, name, app_id);
                    break;
                }
            }
        }
        if self.ui.button(cx, ids!(connectivity_button)).clicked(actions) {
            #[cfg(target_os = "linux")]
            let status = connectivity::status_report();
            #[cfg(not(target_os = "linux"))]
            let status = "Radio checks require Linux.".to_string();
            self.ui.label(cx, ids!(utility_status)).set_text(cx, &status);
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
        if self.route_keyboard_pointer(cx, event) {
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
        let size = self.ui.window(cx, ids!(main_window)).get_inner_size(cx);
        match self.navigation_gestures.handle_event(event, size.x, size.y) {
            // Dragging along Zephyr's progress line can end up looking like a swipe.
            Some(_) if self.zephyr.scrubbing() => {}
            Some(navigation::NavigationGesture::Home) => self.navigate_home(cx),
            Some(navigation::NavigationGesture::Back) => self.navigate_back(cx),
            None => {}
        }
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
            #[cfg(target_os = "linux")]
            match fs::read_to_string("/run/mobile-os-power/request") {
                Ok(request) if request != self.power_key_request => {
                    self.power_key_request = request;
                    self.open_power_settings(cx);
                }
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                    log!("mobile-os-shell: cannot read power-key request: {error}");
                }
                _ => {}
            }
            self.poll_native_apps(cx);
            self.poll_hardware_settings(cx);
            if let Err(error) = self.hardware_settings.watch_radios() {
                log!("mobile-os-shell: {error}");
            }
            self.refresh_settings_slate(cx);
            self.poll_zephyr(cx);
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
        self.update_native_surface(cx);
        self.update_onboard(cx);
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
                for id in shell_text_inputs() {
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
            self.update_keyboard_focus(cx);
        }
    }
}

const WEEKDAYS_SHORT: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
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

#[derive(Debug, PartialEq, Eq)]
struct LocalEvent {
    timestamp: (i32, u32, u32, u32, u32),
    title: String,
}

fn calendar_week(year: i32, month: u32, day: u32) -> [(i32, u32, u32); 7] {
    let today = makepad_civil_time::from_ymd(year, month, day);
    let sunday_offset = (makepad_civil_time::weekday(today) + 1) % 7;
    let sunday = today - sunday_offset as i32;
    std::array::from_fn(|index| makepad_civil_time::to_ymd(sunday + index as i32))
}

/// Parse one local `YYYY-MM-DD HH:MM | Title` entry from events.txt.
fn parse_local_event(line: &str) -> Result<Option<LocalEvent>, String> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') {
        return Ok(None);
    }
    let (date_time, title) = line
        .split_once('|')
        .ok_or_else(|| "expected `YYYY-MM-DD HH:MM | Event title`".to_string())?;
    let title = title.trim();
    if title.is_empty() {
        return Err("event title cannot be empty".to_string());
    }
    let mut date_time = date_time.split_whitespace();
    let date = date_time
        .next()
        .ok_or_else(|| "expected a date and time before `|`".to_string())?;
    let time = date_time
        .next()
        .ok_or_else(|| "expected a date and time before `|`".to_string())?;
    if date_time.next().is_some() {
        return Err("expected date format YYYY-MM-DD HH:MM".to_string());
    }
    let mut date_parts = date.split('-');
    let year = date_parts
        .next()
        .and_then(|part| part.parse::<i32>().ok())
        .ok_or_else(|| "invalid year".to_string())?;
    let month = date_parts
        .next()
        .and_then(|part| part.parse::<u32>().ok())
        .filter(|month| (1..=12).contains(month))
        .ok_or_else(|| "month must be between 01 and 12".to_string())?;
    let day = date_parts
        .next()
        .and_then(|part| part.parse::<u32>().ok())
        .filter(|day| (1..=makepad_civil_time::days_in_month(year, month)).contains(day))
        .ok_or_else(|| "day is invalid for the selected month".to_string())?;
    if date_parts.next().is_some() {
        return Err("expected date format YYYY-MM-DD".to_string());
    }
    let (hour, minute) = time
        .split_once(':')
        .ok_or_else(|| "expected time format HH:MM".to_string())?;
    let hour = hour
        .parse::<u32>()
        .ok()
        .filter(|hour| *hour < 24)
        .ok_or_else(|| "hour must be between 00 and 23".to_string())?;
    let minute = minute
        .parse::<u32>()
        .ok()
        .filter(|minute| *minute < 60)
        .ok_or_else(|| "minute must be between 00 and 59".to_string())?;

    Ok(Some(LocalEvent {
        timestamp: (year, month, day, hour, minute),
        title: title.to_string(),
    }))
}

fn upcoming_local_events(
    contents: &str,
    now: makepad_civil_time::LocalDateTime,
) -> (Vec<LocalEvent>, Vec<String>) {
    let now_key = (now.year, now.month, now.day, now.hour, now.minute);
    let mut events = Vec::new();
    let mut errors = Vec::new();
    for (index, line) in contents.lines().enumerate() {
        match parse_local_event(line) {
            Ok(Some(event)) if event.timestamp >= now_key => events.push(event),
            Ok(Some(_)) | Ok(None) => {}
            Err(error) => errors.push(format!("line {}: {error}", index + 1)),
        }
    }
    events.sort_by_key(|event| event.timestamp);
    events.truncate(1);
    (events, errors)
}

fn format_local_event(event: &LocalEvent) -> String {
    let (year, month, day, hour, minute) = event.timestamp;
    let weekday =
        makepad_civil_time::weekday(makepad_civil_time::from_ymd(year, month, day)) as usize;
    let hour12 = match hour % 12 {
        0 => 12,
        hour => hour,
    };
    let period = if hour < 12 { "AM" } else { "PM" };
    format!(
        "{}, {} {} · {}:{:02} {} · {}",
        WEEKDAYS_SHORT[weekday],
        MONTHS[(month - 1) as usize],
        day,
        hour12,
        minute,
        period,
        event.title
    )
}

fn upcoming_events_text(
    now: makepad_civil_time::LocalDateTime,
    store: Option<&DataStore>,
) -> String {
    let path = std::env::var_os("MOBILE_HOME_EVENTS")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("events.txt"));
    let mut contents = match std::fs::read_to_string(&path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => {
            log!("mobile-home: could not read {}: {error}", path.display());
            return "Unable to read local events file.".to_string();
        }
    };
    if let Some(store) = store {
        match store.list_files() {
            Ok(files) => {
                for file in files
                    .into_iter()
                    .filter(|file| file.kind == FileKind::Calendar)
                {
                    match std::fs::read_to_string(&file.path) {
                        Ok(ics) => {
                            if let Some(event) = ical_event_as_legacy_text(&ics) {
                                contents.push_str(&event);
                                contents.push('\n');
                            }
                        }
                        Err(error) => log!(
                            "mobile-home: could not read {}: {error}",
                            file.path.display()
                        ),
                    }
                }
            }
            Err(error) => log!("mobile-home: could not list stored calendar events: {error}"),
        }
    }

    let (events, errors) = upcoming_local_events(&contents, now);
    for error in errors {
        log!("mobile-home: invalid event {error}");
    }

    let upcoming = events.iter().map(format_local_event).collect::<Vec<_>>();

    if upcoming.is_empty() {
        "No upcoming local events.".to_string()
    } else {
        upcoming.join("\n")
    }
}

fn ical_event_as_legacy_text(contents: &str) -> Option<String> {
    let start = contents
        .lines()
        .find_map(|line| line.strip_prefix("DTSTART:"))?;
    if !start.is_ascii() || start.len() < 13 || start.as_bytes().get(8) != Some(&b'T') {
        return None;
    }
    let year = start[0..4].parse::<i32>().ok()?;
    let month = start[4..6].parse::<u32>().ok()?;
    let day = start[6..8].parse::<u32>().ok()?;
    let hour = start[9..11].parse::<u32>().ok()?;
    let minute = start[11..13].parse::<u32>().ok()?;
    let title = contents
        .lines()
        .find_map(|line| line.strip_prefix("SUMMARY:"))
        .map(unescape_ical)?;
    Some(format!(
        "{year:04}-{month:02}-{day:02} {hour:02}:{minute:02} | {title}"
    ))
}

fn unescape_ical(value: &str) -> String {
    let mut result = String::with_capacity(value.len());
    let mut escaped = false;
    for character in value.chars() {
        if escaped {
            result.push(if character == 'n' { ' ' } else { character });
            escaped = false;
        } else if character == '\\' {
            escaped = true;
        } else {
            result.push(character);
        }
    }
    if escaped {
        result.push('\\');
    }
    result
}

fn escape_ical(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace(';', "\\;")
        .replace(',', "\\,")
        .replace("\r\n", "\n")
        .replace('\n', "\\n")
}

fn valid_zip(value: &str) -> bool {
    value.len() == 5 && value.bytes().all(|byte| byte.is_ascii_digit())
}

// Returns the raw scalar after `"key":`, unquoted; avoids a JSON dependency.
fn json_value(body: &str, key: &str) -> Option<String> {
    let needle = format!("\"{key}\"");
    let rest = body[body.find(&needle)? + needle.len()..].trim_start();
    let rest = rest.strip_prefix(':')?.trim_start();
    if let Some(quoted) = rest.strip_prefix('"') {
        return Some(quoted[..quoted.find('"')?].to_string());
    }
    let end = rest.find([',', '}', ']']).unwrap_or(rest.len());
    Some(rest[..end].trim().to_string())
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

// Strips whitespace outside string literals so pretty-printed JSON matches the simple key lookups.
fn compact_json(body: &str) -> String {
    let mut out = String::with_capacity(body.len());
    let (mut in_string, mut escaped) = (false, false);
    for ch in body.chars() {
        if in_string {
            out.push(ch);
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
        } else if ch == '"' {
            in_string = true;
            out.push(ch);
        } else if !ch.is_whitespace() {
            out.push(ch);
        }
    }
    out
}

fn json_string(body: &str, key: &str) -> Option<String> {
    json_value(body, key).filter(|value| value != "null")
}

// NWS icon URLs look like .../icons/land/night/tsra_hi,40?size=medium.
// Icon kinds for the weather_icon shader: 0 sun/moon, 1 partly cloudy, 2 cloud, 3 fog, 4 rain, 5 snow, 7 storm.
fn weather_icon_from_nws(icon: &str) -> (f32, bool) {
    let rest = icon.split("/icons/").nth(1).unwrap_or("");
    let mut parts = rest.split('/').skip(1);
    let night = parts.next() == Some("night");
    let condition = parts
        .next()
        .unwrap_or("")
        .split([',', '?'])
        .next()
        .unwrap_or("");
    let kind = match condition {
        "skc" | "few" | "wind_skc" | "wind_few" | "hot" | "cold" => 0.0,
        "sct" | "wind_sct" => 1.0,
        "fog" | "haze" | "smoke" | "dust" => 3.0,
        "snow" | "blizzard" | "sleet" | "fzra" | "rain_snow" | "rain_sleet" | "snow_sleet"
        | "rain_fzra" | "snow_fzra" => 5.0,
        c if c.starts_with("tsra") || c == "tornado" || c == "hurricane" => 7.0,
        c if c.starts_with("rain") => 4.0,
        _ => 2.0,
    };
    (kind, night)
}

fn valid_alarm_time(value: &str) -> bool {
    let Some((hour, minute)) = value.split_once(':') else {
        return false;
    };
    hour.len() == 2
        && minute.len() == 2
        && hour.parse::<u32>().is_ok_and(|hour| hour < 24)
        && minute.parse::<u32>().is_ok_and(|minute| minute < 60)
}

fn format_timer(seconds: u64) -> String {
    let hours = seconds / 3600;
    let minutes = (seconds % 3600) / 60;
    let seconds = seconds % 60;
    if hours > 0 {
        format!("Timer: {hours:02}:{minutes:02}:{seconds:02}")
    } else {
        format!("Timer: {minutes:02}:{seconds:02}")
    }
}

impl App {
    fn ensure_keyboard(&mut self, cx: &mut Cx) {
        #[cfg(target_os = "linux")]
        if !self.onboard.running() {
            let result = self
                .store
                .as_ref()
                .ok_or_else(|| "Keyboard storage is unavailable.".to_string())
                .and_then(|store| self.onboard.start(&store.root().join("keyboard/onboard")));
            if let Err(error) = result {
                log!("mobile-os-shell: keyboard unavailable: {error}");
                self.ui.label(cx, ids!(utility_status)).set_text(cx, &error);
            }
        }
        #[cfg(not(target_os = "linux"))]
        let _ = cx;
    }

    fn keyboard_layout(&mut self, cx: &mut Cx) {
        self.ui
            .widget(cx, ids!(keyboard_panel))
            .set_visible(cx, self.keyboard.visible && self.onboard.ready());
        self.ui
            .widget(cx, ids!(keyboard_toggle))
            .set_visible(cx, cfg!(target_os = "linux"));
        self.ui
            .widget(cx, ids!(keyboard_hide))
            .set_visible(cx, self.onboard.ready());
        self.ui.redraw(cx);
    }

    fn update_onboard(&mut self, cx: &mut Cx) {
        let was_ready = self.onboard.ready();
        if let Some(reason) = self.onboard.poll() {
            log!("mobile-os-shell: keyboard unavailable: {reason}");
        }
        if self.onboard.take_hidden() {
            self.keyboard.hide();
            self.keyboard_layout(cx);
        }
        if was_ready != self.onboard.ready() {
            self.keyboard_layout(cx);
        }
        if !self.onboard.ready() {
            return;
        }
        let area = self.ui.widget(cx, ids!(keyboard_panel)).area();
        let bounds = (self.keyboard.visible && !area.is_empty()).then(|| {
            let rect = area.rect(cx);
            let dpi = cx.get_dpi_factor_of(&area);
            (
                (rect.pos.x * dpi).round() as i32,
                (rect.pos.y * dpi).round() as i32,
                (rect.size.x * dpi).round().max(0.0) as u32,
                (rect.size.y * dpi).round().max(0.0) as u32,
            )
        });
        self.onboard.place(bounds);
    }

    fn update_keyboard_focus(&mut self, cx: &mut Cx) {
        let mut target = String::new();
        if self.current_screen == AppScreen::NativeReader {
            if let Some(path) = self.native_apps.input_path() {
                match fs::read_to_string(path) {
                    Ok(state) => match onboard::NativeInputFocus::parse(&state) {
                        Ok(focus) => {
                            if focus.editable {
                                target = format!("native-{}", focus.serial);
                            }
                        }
                        Err(error) => log!("mobile-os-shell: keyboard: {error}"),
                    },
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(error) => {
                        log!("mobile-os-shell: cannot read native keyboard focus: {error}")
                    }
                }
            }
        } else {
            for id in shell_text_inputs() {
                let widget = self.ui.widget(cx, id);
                if !widget.area().is_empty() && widget.key_focus(cx) {
                    target = format!("{:?}", widget.widget_uid());
                    if self.keyboard.visible && self.onboard.ready() {
                        let scroll = if self.ui.widget(cx, ids!(power_settings)).visible() {
                            self.ui.view(cx, ids!(apps_scroll))
                        } else {
                            self.ui.view(cx, ids!(shell_content_scroll))
                        };
                        let viewport = scroll.area().rect(cx);
                        let rect = widget.area().rect(cx);
                        if let Some(extent) = scroll.scroll_extent() {
                            let delta = if rect.pos.y + rect.size.y
                                > viewport.pos.y + viewport.size.y - 12.0
                            {
                                rect.pos.y + rect.size.y - (viewport.pos.y + viewport.size.y - 12.0)
                            } else if rect.pos.y < viewport.pos.y + 12.0 {
                                rect.pos.y - viewport.pos.y - 12.0
                            } else {
                                0.0
                            };
                            if delta.abs() > 0.5 {
                                scroll.set_scroll_pos(
                                    cx,
                                    dvec2(0.0, (extent.pos.y + delta).max(0.0)),
                                );
                            }
                        }
                    }
                    break;
                }
            }
        }
        let previous = self.keyboard.visible;
        let changed_target = self.keyboard.target != target;
        self.keyboard.follow(target);
        if self.keyboard.visible && changed_target {
            self.ensure_keyboard(cx);
        }
        if previous != self.keyboard.visible {
            if self.keyboard.visible {
                self.ensure_keyboard(cx);
            }
            self.keyboard_layout(cx);
        }
        self.update_keyboard_content_height(cx);
    }

    fn handle_keyboard_actions(&mut self, cx: &mut Cx, actions: &Actions) {
        if self.ui.button(cx, ids!(keyboard_home)).clicked(actions) {
            self.keyboard.hide();
            self.keyboard_layout(cx);
            self.navigate_home(cx);
        }
        if self.ui.button(cx, ids!(keyboard_back)).clicked(actions) {
            if self.keyboard.visible && self.onboard.ready() {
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

fn shell_text_inputs() -> [&'static [LiveId]; 23] {
    [
        ids!(calendar_event_when_input),
        ids!(calendar_event_title_input),
        ids!(timer_seconds_input),
        ids!(clock_alarm_input),
        ids!(weather_input),
        ids!(settings_ssid),
        ids!(settings_wifi_password),
        ids!(settings_bluetooth_address),
        ids!(settings_apn),
        ids!(settings_brightness),
        ids!(settings_volume),
        ids!(courier_search),
        ids!(courier_number),
        ids!(courier_text),
        ids!(courier_to),
        ids!(courier_subject),
        ids!(courier_body),
        ids!(person_name),
        ids!(person_phone),
        ids!(person_other_phone),
        ids!(person_email),
        ids!(person_other_email),
        ids!(person_note),
    ]
}

impl App {
    fn route_keyboard_pointer(&mut self, cx: &mut Cx, event: &Event) -> bool {
        let inside = |point: Vec2d, cx: &Cx| {
            [ids!(keyboard_panel), ids!(keyboard_toolbar)]
                .into_iter()
                .any(|id| {
                    if id == ids!(keyboard_panel)
                        && !(self.keyboard.visible && self.onboard.ready())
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
        if start {
            self.keyboard_pointer = over;
        }
        let routed = self.keyboard_pointer || over;
        if stop {
            self.keyboard_pointer = false;
        }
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
            && self.onboard.ready()
            && !matches!(
                self.current_screen,
                AppScreen::Home | AppScreen::NativeReader | AppScreen::Courier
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
        calendar_week, compact_json, escape_ical, first_run_needed, format_timer,
        battery_percentage_setting, format_clock_time, format_home_clock, format_slate_weather,
        home_slate_size,
        ical_event_as_legacy_text, json_value, parse_local_event, shell_colors_dark,
        upcoming_local_events, valid_alarm_time, valid_zip, weather_due, weather_icon_from_nws,
        AppUsage, LocalEvent, Vec4, HOME_APPS,
    };
    use makepad_civil_time::LocalDateTime;

    #[test]
    fn app_usage_orders_by_confirmed_launches_and_keeps_default_ties() {
        let mut usage = AppUsage::from_state(None).unwrap();
        assert_eq!(usage.ordered(), HOME_APPS.to_vec());
        usage.record("calendar").unwrap();
        usage.record("settings").unwrap();
        usage.record("settings").unwrap();
        let serialized = serde_json::to_string(&usage.0).unwrap();
        let restored = AppUsage::from_state(Some(&serialized)).unwrap();
        let ids: Vec<_> = restored.ordered().iter().map(|app| app.0).collect();
        assert_eq!(&ids[..4], &["settings", "calendar", "courier", "browser"]);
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
        {
            let colors = shell_colors_dark();
            for background in [colors.background, colors.hover, colors.toolbar] {
                let text = luminance(colors.text);
                let surface = luminance(background);
                let ratio = (text.max(surface) + 0.05) / (text.min(surface) + 0.05);
                assert!(ratio >= 4.5, "Dark text contrast: {ratio}");
            }
        }
    }

    #[test]
    fn first_run_requires_acknowledgement_and_rejects_invalid_state() {
        assert_eq!(first_run_needed(None), Ok(true));
        assert_eq!(first_run_needed(Some("complete")), Ok(false));
        assert!(first_run_needed(Some("incomplete")).is_err());
    }

    #[test]
    fn parses_weather_json_and_zip() {
        let geo = r#"{"post code": "97216", "places": [{"place name": "Portland", "longitude": "-122.5", "latitude": "45.5"}]}"#;
        assert_eq!(json_value(geo, "latitude").as_deref(), Some("45.5"));
        assert_eq!(json_value(geo, "place name").as_deref(), Some("Portland"));
        let current = r#"{"temperature_2m":58.3,"weather_code":3}"#;
        assert_eq!(
            json_value(current, "temperature_2m").as_deref(),
            Some("58.3")
        );
        assert_eq!(json_value(current, "weather_code").as_deref(), Some("3"));
        assert!(valid_zip("97216") && !valid_zip("9721") && !valid_zip("9721a"));
        assert_eq!(
            compact_json("{\n \"temperature\": {\n \"value\": 12.5 },\n \"t\": \"a b\"\n}"),
            "{\"temperature\":{\"value\":12.5},\"t\":\"a b\"}"
        );
        assert_eq!(
            weather_icon_from_nws(
                "https://api.weather.gov/icons/land/night/tsra_hi,40?size=medium"
            ),
            (7.0, true)
        );
        assert_eq!(
            weather_icon_from_nws(
                "https://api.weather.gov/icons/land/day/rain_showers,60/rain,30?size=medium"
            ),
            (4.0, false)
        );
        assert_eq!(
            weather_icon_from_nws("https://api.weather.gov/icons/land/day/few?size=medium"),
            (0.0, false)
        );
    }

    #[test]
    fn calendar_week_crosses_year_boundary() {
        let week = calendar_week(2027, 1, 1);
        assert_eq!(week[0], (2026, 12, 27));
        assert_eq!(week[5], (2027, 1, 1));
        assert_eq!(week[6], (2027, 1, 2));
    }

    #[test]
    fn calendar_handles_leap_day() {
        let week = calendar_week(2024, 2, 29);
        assert_eq!(week[4], (2024, 2, 29));
        assert_eq!(week[5], (2024, 3, 1));
    }

    #[test]
    fn local_event_parser_accepts_timestamped_titles_and_comments() {
        assert_eq!(
            parse_local_event("2026-10-26 09:30 | Dentist").unwrap(),
            Some(LocalEvent {
                timestamp: (2026, 10, 26, 9, 30),
                title: "Dentist".to_string(),
            })
        );
        assert_eq!(parse_local_event("# personal events").unwrap(), None);
    }

    #[test]
    fn local_event_parser_rejects_invalid_dates_and_times() {
        assert!(parse_local_event("2026-02-30 09:30 | Invalid date").is_err());
        assert!(parse_local_event("2026-10-26 24:00 | Invalid time").is_err());
    }

    #[test]
    fn upcoming_events_show_only_the_next_event() {
        let now = LocalDateTime {
            year: 2026,
            month: 10,
            day: 25,
            hour: 10,
            minute: 0,
            ..LocalDateTime::default()
        };
        let (events, errors) = upcoming_local_events(
            "2026-10-27 12:00 | Later\n2026-10-25 09:00 | Past\n2026-10-26 08:30 | First\n2026-10-26 13:00 | Second",
            now,
        );

        assert!(errors.is_empty());
        assert_eq!(
            events
                .into_iter()
                .map(|event| event.title)
                .collect::<Vec<_>>(),
            ["First"]
        );
    }

    #[test]
    fn saved_ical_events_are_readable_by_the_home_widget() {
        let contents = format!(
            "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nDTSTART:20261026T093000\r\nSUMMARY:{}\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n",
            escape_ical("Dentist, follow-up")
        );

        assert_eq!(
            ical_event_as_legacy_text(&contents).as_deref(),
            Some("2026-10-26 09:30 | Dentist, follow-up")
        );
        assert_eq!(
            ical_event_as_legacy_text("DTSTART:invalid\nSUMMARY:bad"),
            None
        );
    }

    #[test]
    fn clock_validates_alarm_and_formats_timer_values() {
        assert!(valid_alarm_time("07:30"));
        assert!(!valid_alarm_time("24:00"));
        assert!(!valid_alarm_time("7:30"));
        assert_eq!(format_timer(65), "Timer: 01:05");
        assert_eq!(format_timer(3661), "Timer: 01:01:01");
    }
}
