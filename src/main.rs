pub use makepad_widgets;
use makepad_widgets::*;
use std::fs;
use std::path::PathBuf;

#[cfg(target_os = "linux")]
mod connectivity;
mod file_browser;
mod native_apps;
mod onboard;
use onboard::{InputState, Onboard};
mod navigation;
mod power;
use native_apps::NativeApps;
mod battery;
mod settings;
use settings::HardwareSettings;
mod storage;
use makepad_widgets::makepad_platform::{
    event::TouchState, HttpMethod, HttpRequest, NetworkResponse,
};
use navigation::NavigationGestureTracker;
use storage::{DataStore, FileKind};

app_main!(App);

script_mod! {
    use mod.prelude.widgets.*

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
                color: #xffffff
                text_style: theme.font_regular{font_size: 13}
            }
        }
    }

    let UtilityTile = Button{
        width: Fill
        height: 68
        margin: 0
        padding: Inset{left: 2 right: 2 top: 8 bottom: 12}
        align: Align{x: 0.0 y: 0.5}
        draw_text +: {
            color: #xffffff
            color_hover: #xffffff
            color_down: #xffffff
            text_style: theme.font_regular{font_size: 10}
        }
        draw_bg +: {
            pixel: fn() {
                let sdf = Sdf2d.viewport(self.pos * self.rect_size)
                sdf.rect(0.0, 0.0, self.rect_size.x, self.rect_size.y)
                sdf.fill(mix(#x3d3d3d, #x505050, max(max(self.hover, self.focus), self.down)))
                sdf.rect(0.0, self.rect_size.y - 10.0, self.rect_size.x, 2.0)
                sdf.fill(#xffffff)
                return sdf.result
            }
        }
    }

    let PhoneActionButton = UtilityTile{
        width: Fill
        height: 46
        padding: Inset{left: 6 right: 6 top: 4 bottom: 8}
        align: Align{x: 0.5 y: 0.5}
        draw_text +: {
            color: #xffffff
            color_hover: #xffffff
            color_down: #xffffff
            text_style: theme.font_bold{font_size: 14}
        }
    }

    // Gboard-style dark keys: rounded, flat, no underline.

    let AppTextInput = TextInput{
        draw_text +: {color: #xffffff}
        draw_bg +: {
            border_radius: uniform(0.0)
            pixel: fn() {
                let sdf = Sdf2d.viewport(self.pos * self.rect_size)
                sdf.rect(0.0, 0.0, self.rect_size.x, self.rect_size.y)
                sdf.fill(mix(#x3d3d3d, #x484848, self.focus))
                sdf.rect(0.0, self.rect_size.y - 8.0, self.rect_size.x, 1.0)
                sdf.fill(mix(#xaaaaaa, #xffffff, self.focus))
                return sdf.result
            }
        }
    }

    let ClockLink = Button{
        width: Fill
        height: 54
        padding: 0
        align: Align{x: 0.0 y: 0.5}
        draw_text +: {
            color: #xffffff
            color_hover: #xffffff
            color_down: #xffffff
            text_style: theme.font_regular{font_size: 40}
        }
        draw_bg +: {
            color: uniform(#x3d3d3d)
            color_hover: uniform(#x3d3d3d)
            color_down: uniform(#x3d3d3d)
            border_size: uniform(0.0)
            border_radius: uniform(0.0)
        }
    }

    let CalendarOpenButton = Button{
        width: Fill
        height: 32
        padding: 0
        align: Align{x: 0.5 y: 0.5}
        draw_text +: {
            color: #xffffff
            color_hover: #xffffff
            color_down: #xffffff
            text_style: theme.font_bold{font_size: 16}
        }
        draw_bg +: {
            color: uniform(#x3d3d3d)
            color_hover: uniform(#x505050)
            color_down: uniform(#x555555)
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



    startup() do #(App::script_component(vm)){
        ui: Root{
            main_window := Window{
                window.title: "Mobile OS"
                window.inner_size: vec2(430, 900)
                pass.clear_color: #x3d3d3d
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
                    shell_content_scroll := ScrollYView{
                        width: Fill
                        height: Fill
                        main_content := View{
                        width: Fill
                        height: Fill
                        flow: Down
                        spacing: 14
                        padding: 24
                        show_bg: true
                        draw_bg.color: #x3d3d3d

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
                                        color: #xffffff
                                        text_style: theme.font_bold{font_size: 11}
                                    }
                                }
                                time_label := ClockLink{
                                    text: "9:41 AM"
                                    draw_text +: {
                                        color: #xffffff
                                        text_style: theme.font_regular{font_size: 40}
                                    }
                                }
                            }
                            weather_box := View{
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
                                    width: Fill
                                    height: Fill
                                    text: "Weather\nLoading..."
                                    draw_text +: {
                                        color: #xffffff
                                        color_hover: #xffffff
                                        color_down: #xffffff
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
                            draw_bg.color: #x3d3d3d
                            visible: false

                            calendar_app_panel := View{
                                width: Fill
                                height: Fill
                                flow: Down
                                spacing: 12
                                Label{
                                    height: 38
                                    text: "CALENDAR"
                                    draw_text +: {color: #xffffff text_style: theme.font_bold{font_size: 22}}
                                }
                                Label{
                                    width: Fill
                                    height: 42
                                    text: "Events are saved locally as .ics calendar files."
                                    draw_text +: {color: #xffffff text_style: theme.font_regular{font_size: 13}}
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
                                    draw_text +: {color: #xffffff text_style: theme.font_regular{font_size: 12}}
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
                                    draw_text +: {color: #xffffff text_style: theme.font_bold{font_size: 22}}
                                }
                                Label{
                                    width: Fill
                                    height: 44
                                    text: "Timer runs while the shell is open. Alarms are saved but cannot wake the device."
                                    draw_text +: {color: #xffffff text_style: theme.font_regular{font_size: 13}}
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
                                    max_lines: 4
                                    text: "No timer running. No alarm set."
                                    draw_text +: {color: #xffffff text_style: theme.font_regular{font_size: 14}}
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
                                    draw_text +: {color: #xffffff text_style: theme.font_bold{font_size: 22}}
                                }
                                Label{
                                    width: Fill
                                    height: 84
                                    max_lines: 4
                                    text: "Conditions are the latest observation from the nearest National Weather Service station (US ZIP codes). Enter a US ZIP code, or use your approximate location."
                                    draw_text +: {color: #xffffff text_style: theme.font_regular{font_size: 13}}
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
                                    draw_text +: {color: #xffffff text_style: theme.font_regular{font_size: 14}}
                                }
                            }

                        }

                        // Zone B is fixed-height and contains a tappable local calendar.
                        calendar_panel := RoundedView{
                            width: Fill
                            height: 280
                            flow: Down
                            spacing: 4
                            padding: 0
                            draw_bg +: {
                                color: #x3d3d3d
                                border_radius: 0
                                border_size: 0
                                border_color: #x161616
                            }
                            calendar_month := CalendarOpenButton{
                                text: "October 2026 · Open"
                            }
                            View{
                                width: Fill
                                height: 22
                                flow: Right
                                sunday_label := Label{width: Fill align: Align{x: 0.5 y: 0.5} text: "Su" draw_text +: {color: #xffffff text_style: theme.font_bold{font_size: 11}}}
                                monday_label := Label{width: Fill align: Align{x: 0.5 y: 0.5} text: "Mo" draw_text +: {color: #xffffff text_style: theme.font_bold{font_size: 11}}}
                                tuesday_label := Label{width: Fill align: Align{x: 0.5 y: 0.5} text: "Tu" draw_text +: {color: #xffffff text_style: theme.font_bold{font_size: 11}}}
                                wednesday_label := Label{width: Fill align: Align{x: 0.5 y: 0.5} text: "We" draw_text +: {color: #xffffff text_style: theme.font_bold{font_size: 11}}}
                                thursday_label := Label{width: Fill align: Align{x: 0.5 y: 0.5} text: "Th" draw_text +: {color: #xffffff text_style: theme.font_bold{font_size: 11}}}
                                friday_label := Label{width: Fill align: Align{x: 0.5 y: 0.5} text: "Fr" draw_text +: {color: #xffffff text_style: theme.font_bold{font_size: 11}}}
                                saturday_label := Label{width: Fill align: Align{x: 0.5 y: 0.5} text: "Sa" draw_text +: {color: #xffffff text_style: theme.font_bold{font_size: 11}}}
                            }
                            calendar_days := View{
                                width: Fill
                                height: 138
                                flow: Down
                                spacing: 0
                                View{width: Fill height: Fill flow: Right
                                    day_1 := CalendarDay{} day_2 := CalendarDay{} day_3 := CalendarDay{} day_4 := CalendarDay{} day_5 := CalendarDay{} day_6 := CalendarDay{} day_7 := CalendarDay{}
                                }
                                View{width: Fill height: Fill flow: Right
                                    day_8 := CalendarDay{} day_9 := CalendarDay{} day_10 := CalendarDay{} day_11 := CalendarDay{} day_12 := CalendarDay{} day_13 := CalendarDay{} day_14 := CalendarDay{}
                                }
                                View{width: Fill height: Fill flow: Right
                                    day_15 := CalendarDay{} day_16 := CalendarDay{} day_17 := CalendarDay{} day_18 := CalendarDay{} day_19 := CalendarDay{} day_20 := CalendarDay{} day_21 := CalendarDay{}
                                }
                                View{width: Fill height: Fill flow: Right
                                    day_22 := CalendarDay{} day_23 := CalendarDay{} day_24 := CalendarDay{} day_25 := CalendarDay{} day_26 := CalendarDay{} day_27 := CalendarDay{} day_28 := CalendarDay{}
                                }
                                View{width: Fill height: Fill flow: Right
                                    day_29 := CalendarDay{} day_30 := CalendarDay{} day_31 := CalendarDay{} day_32 := CalendarDay{} day_33 := CalendarDay{} day_34 := CalendarDay{} day_35 := CalendarDay{}
                                }
                                View{width: Fill height: Fill flow: Right
                                    day_36 := CalendarDay{} day_37 := CalendarDay{} day_38 := CalendarDay{} day_39 := CalendarDay{} day_40 := CalendarDay{} day_41 := CalendarDay{} day_42 := CalendarDay{}
                                }
                            }
                            events_title := Label{
                                height: 18
                                text: "UPCOMING"
                                draw_text +: {
                                    color: #xffffff
                                    text_style: theme.font_bold{font_size: 11}
                                }
                            }
                            events_text := Label{
                                width: Fill
                                height: 28
                                max_lines: 2
                                text: "No upcoming events. Add entries to events.txt."
                                draw_text +: {
                                    color: #xffffff
                                    text_style: theme.font_regular{font_size: 11}
                                }
                            }
                        }

                        // Zone C fills the remaining viewport and scrolls independently.
                        apps_scroll := ScrollYView{
                            width: Fill
                            height: Fill
                            flow: Down
                            spacing: 8
                            clip_y: true

                            utility_title := Label{
                                height: 16
                                text: "APPS"
                                draw_text +: {
                                    color: #xffffff
                                    text_style: theme.font_bold{font_size: 11}
                                }
                            }
                            utility_status := Label{
                                height: 24
                                max_lines: 4
                                text: ""
                                draw_text +: {
                                    color: #xffffff
                                    text_style: theme.font_regular{font_size: 10}
                                }
                            }
                                power_settings := View{
                                    visible: false
                                    width: Fill height: Fit flow: Down spacing: 8
                                    Label{width: Fill height: Fit text: "SETTINGS"}
                                    settings_refresh := PhoneActionButton{text: "Refresh hardware status"}
                                    settings_result := Label{width: Fill height: Fit max_lines: 80 text: "Actions require supported drivers and authorized system services."}
                                    Label{width: Fill height: Fit text: "WI-FI"}
                                    View{width: Fill height: 40 flow: Right spacing: 8
                                        wifi_on := PhoneActionButton{text: "On"}
                                        wifi_off := PhoneActionButton{text: "Off"}
                                        wifi_scan := PhoneActionButton{text: "Scan"}
                                    }
                                    settings_ssid := AppTextInput{width: Fill empty_text: "Network name (SSID) from Scan"}
                                    settings_wifi_password := AppTextInput{width: Fill is_password: true empty_text: "WPA password (blank for saved / open network)"}
                                    View{width: Fill height: 40 flow: Right spacing: 8
                                        wifi_connect := PhoneActionButton{text: "Connect"}
                                        wifi_disconnect := PhoneActionButton{text: "Disconnect"}
                                    }
                                    Label{width: Fill height: Fit text: "BLUETOOTH"}
                                    View{width: Fill height: 40 flow: Right spacing: 8
                                        bluetooth_on := PhoneActionButton{text: "On"}
                                        bluetooth_off := PhoneActionButton{text: "Off"}
                                        bluetooth_scan := PhoneActionButton{text: "Scan"}
                                    }
                                    settings_bluetooth_address := AppTextInput{width: Fill empty_text: "Paired device address (AA:BB:CC:DD:EE:FF)"}
                                    View{width: Fill height: 40 flow: Right spacing: 8
                                        bluetooth_connect := PhoneActionButton{text: "Connect"}
                                        bluetooth_disconnect := PhoneActionButton{text: "Disconnect"}
                                    }
                                    bluetooth_pairing := PhoneActionButton{text: "Pair devices (PIN confirmation)"}
                                    Label{width: Fill height: Fit text: "EMAIL ACCOUNTS"}
                                    email_accounts := PhoneActionButton{text: "Online accounts (browser sign-in)"}
                                    Label{width: Fill height: Fit text: "CELLULAR / SIM"}
                                    View{width: Fill height: 40 flow: Right spacing: 8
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
                                    View{width: Fill height: 40 flow: Right spacing: 8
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
                            app_tiles := View{width: Fill height: Fit flow: Down spacing: 8
                            View{width: Fill height: 68 flow: Right spacing: 12
                                phone_button := UtilityTile{text: "PHONE"}
                                messages_button := UtilityTile{text: "MESSAGES"}
                                camera_button := UtilityTile{text: "CAMERA"}
                            }
                            View{width: Fill height: 68 flow: Right spacing: 12
                                photos_button := UtilityTile{text: "PHOTOS"}
                                music_button := UtilityTile{text: "MUSIC"}
                                maps_button := UtilityTile{text: "MAPS"}
                            }
                            View{width: Fill height: 68 flow: Right spacing: 12
                                files_button := UtilityTile{text: "FILES"}
                                notes_button := UtilityTile{text: "NOTES"}
                                calculator_button := UtilityTile{text: "CALCULATOR"}
                            }
                            View{width: Fill height: 68 flow: Right spacing: 12
                                email_button := UtilityTile{text: "EMAIL"}
                                browser_button := UtilityTile{text: "BROWSER"}
                                settings_button := UtilityTile{text: "SETTINGS"}
                            }
                            View{width: Fill height: 68 flow: Right spacing: 12
                                contacts_button := UtilityTile{text: "CONTACTS"}
                                connectivity_button := UtilityTile{text: "DEVICE STATUS"}
                                View{width: Fill height: 68}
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
                            show_bg: true
                            draw_bg +: {color: #x3d3d3d}
                        }
                        native_app_back := PhoneActionButton{
                            width: Fill
                            height: 32
                            text: "Back to Home"
                        }
                        native_app_title := Label{visible: false text: ""}
                        native_app_status := Label{visible: false text: ""}
                    }

                    keyboard_panel := View{
                        width: Fill
                        height: 248
                        flow: Down
                        padding: Inset{left: 4 right: 4 top: 6 bottom: 4}
                        spacing: 2
                        visible: false
                        show_bg: true
                        draw_bg.color: #x202124

                    }
                    keyboard_toolbar := View{
                        width: Fill height: 30 flow: Right spacing: 4
                        show_bg: true
                        draw_bg.color: #x202124
                        keyboard_home := PhoneActionButton{grab_key_focus: false width: 56 text: "Home" draw_text +: {text_style: theme.font_regular{font_size: 11}}}
                        keyboard_back := PhoneActionButton{grab_key_focus: false width: 56 text: "Back" draw_text +: {text_style: theme.font_regular{font_size: 11}}}
                        keyboard_toggle := PhoneActionButton{grab_key_focus: false text: "Keyboard" draw_text +: {text_style: theme.font_regular{font_size: 11}}}
                        keyboard_hide := PhoneActionButton{grab_key_focus: false width: 54 text: "Hide" draw_text +: {text_style: theme.font_regular{font_size: 11}}}
                    }
                }
            }
        }
    }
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
    alarm_fired_minute: Option<(i32, u32, u32, u32, u32)>,
    #[rust]
    native_apps: NativeApps,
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
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum AppScreen {
    #[default]
    Home,
    Calendar,
    Clock,
    Weather,
    NativeReader,
}

impl App {
    fn show_home(&mut self, cx: &mut Cx) {
        self.pending_power = None;
        self.ui
            .widget(cx, ids!(power_settings))
            .set_visible(cx, false);
        self.ui.widget(cx, ids!(app_tiles)).set_visible(cx, true);
        self.current_screen = AppScreen::Home;
        self.restore_shell_content(cx);
        self.ui.widget(cx, ids!(header)).set_visible(cx, true);
        self.ui
            .widget(cx, ids!(calendar_panel))
            .set_visible(cx, true);
        self.ui.widget(cx, ids!(apps_scroll)).set_visible(cx, true);
        self.ui
            .widget(cx, ids!(app_workspace))
            .set_visible(cx, false);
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
        self.ui.widget(cx, ids!(apps_scroll)).set_visible(cx, false);
        self.ui
            .widget(cx, ids!(app_workspace))
            .set_visible(cx, true);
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
            AppScreen::Clock => self.refresh_clock_status(cx),
            _ => {}
        }
    }

    fn navigate_back(&mut self, cx: &mut Cx) {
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
            self.close_native_app(cx);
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
            let name = self
                .store
                .as_ref()
                .ok_or_else(|| "Persistent app storage is unavailable.".to_string())
                .and_then(|store| {
                    self.native_apps
                        .launch_client(app_id, store.root().to_path_buf())
                })?;
            let _ = origin;
            let back = "Back to Home";
            self.show_workspace(cx, AppScreen::NativeReader);
            self.ui.button(cx, ids!(native_app_back)).set_text(cx, back);
            self.ui.label(cx, ids!(native_app_title)).set_text(cx, name);
            self.ui.label(cx, ids!(native_app_status)).set_text(
                cx,
                &format!("App fills Mobile OS. Use {back} to close it safely."),
            );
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

    fn poll_native_apps(&mut self, cx: &mut Cx) {
        match self.native_apps.activity() {
            Ok(Some((title, back))) => {
                let back = if back == "Back to Home" && self.power_menu_after_reader {
                    "Back to Settings"
                } else {
                    &back
                };
                self.ui
                    .label(cx, ids!(native_app_title))
                    .set_text(cx, &title);
                self.ui.button(cx, ids!(native_app_back)).set_text(cx, back);
                self.ui.label(cx, ids!(native_app_status)).set_text(
                    cx,
                    "Links and attachments open here. Back returns to the previous app.",
                );
            }
            Err(error) => {
                log!("mobile-os-shell: {error}");
                self.ui
                    .label(cx, ids!(native_app_status))
                    .set_text(cx, &error);
            }
            Ok(None) => {}
        }
        if let Some(result) = self.native_apps.poll() {
            self.show_home(cx);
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
        let timer = self
            .timer_remaining
            .map(format_timer)
            .unwrap_or_else(|| "No timer running".to_string());
        let alarm = self
            .alarm_time
            .as_deref()
            .map(|time| format!("Daily alarm: {time}"))
            .unwrap_or_else(|| "No alarm set".to_string());
        self.ui
            .label(cx, ids!(clock_app_status))
            .set_text(cx, &format!("{timer}\n{alarm}"));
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
        }
        self.ui
            .label(cx, ids!(weather_app_status))
            .set_text(cx, status);
    }

    fn refresh_weather(&mut self, cx: &mut Cx) {
        self.weather_ticks = 0;
        let zip = self.weather_zip.clone();
        self.set_weather_status(
            cx,
            Some(&format!("Weather\n{zip}...")),
            &format!("Looking up ZIP {zip}..."),
        );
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
                        let short: String = if description.chars().count() > 20 {
                            description.chars().take(19).chain(['…']).collect()
                        } else {
                            description.clone()
                        };
                        let widget = format!(
                            "{temp:.0}°F\n{short}\nPrecip {precip:.2} in\nHumidity {humidity:.0}%\nWind {wind:.0} mph"
                        );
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
                    log!("mobile-os-shell: weather request failed: {error:?}");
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
        if value.trim().eq_ignore_ascii_case("off") {
            let result = self
                .store
                .as_ref()
                .ok_or_else(|| "Persistent app storage is unavailable.".to_string())
                .and_then(|store| {
                    store
                        .save_state("clock-alarm", "off")
                        .map_err(|error| format!("Could not save alarm setting: {error}"))
                });
            match result {
                Ok(()) => {
                    self.alarm_time = None;
                    self.alarm_fired_minute = None;
                    self.refresh_clock_status(cx);
                }
                Err(error) => {
                    log!("mobile-os-shell: {error}");
                    self.ui
                        .label(cx, ids!(clock_app_status))
                        .set_text(cx, &error);
                }
            }
            return;
        }
        if !valid_alarm_time(value.trim()) {
            self.ui
                .label(cx, ids!(clock_app_status))
                .set_text(cx, "Enter a 24-hour alarm time such as 07:30, or type off.");
            return;
        }
        let alarm = value.trim().to_string();
        let result = self
            .store
            .as_ref()
            .ok_or_else(|| "Persistent app storage is unavailable.".to_string())
            .and_then(|store| {
                store
                    .save_state("clock-alarm", &alarm)
                    .map_err(|error| format!("Could not save alarm setting: {error}"))
            });
        match result {
            Ok(()) => {
                self.alarm_time = Some(alarm.clone());
                self.alarm_fired_minute = None;
                self.ui
                    .text_input(cx, ids!(clock_alarm_input))
                    .set_text(cx, &alarm);
                self.refresh_clock_status(cx);
            }
            Err(error) => {
                log!("mobile-os-shell: {error}");
                self.ui
                    .label(cx, ids!(clock_app_status))
                    .set_text(cx, &error);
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
            draw_text.text_style.font_size: #(40.0 * scale)
        });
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
            (ids!(calendar_days.day_8), 13.0),
            (ids!(calendar_days.day_9), 13.0),
            (ids!(calendar_days.day_10), 13.0),
            (ids!(calendar_days.day_11), 13.0),
            (ids!(calendar_days.day_12), 13.0),
            (ids!(calendar_days.day_13), 13.0),
            (ids!(calendar_days.day_14), 13.0),
            (ids!(calendar_days.day_15), 13.0),
            (ids!(calendar_days.day_16), 13.0),
            (ids!(calendar_days.day_17), 13.0),
            (ids!(calendar_days.day_18), 13.0),
            (ids!(calendar_days.day_19), 13.0),
            (ids!(calendar_days.day_20), 13.0),
            (ids!(calendar_days.day_21), 13.0),
            (ids!(calendar_days.day_22), 13.0),
            (ids!(calendar_days.day_23), 13.0),
            (ids!(calendar_days.day_24), 13.0),
            (ids!(calendar_days.day_25), 13.0),
            (ids!(calendar_days.day_26), 13.0),
            (ids!(calendar_days.day_27), 13.0),
            (ids!(calendar_days.day_28), 13.0),
            (ids!(calendar_days.day_29), 13.0),
            (ids!(calendar_days.day_30), 13.0),
            (ids!(calendar_days.day_31), 13.0),
            (ids!(calendar_days.day_32), 13.0),
            (ids!(calendar_days.day_33), 13.0),
            (ids!(calendar_days.day_34), 13.0),
            (ids!(calendar_days.day_35), 13.0),
            (ids!(calendar_days.day_36), 13.0),
            (ids!(calendar_days.day_37), 13.0),
            (ids!(calendar_days.day_38), 13.0),
            (ids!(calendar_days.day_39), 13.0),
            (ids!(calendar_days.day_40), 13.0),
            (ids!(calendar_days.day_41), 13.0),
            (ids!(calendar_days.day_42), 13.0),
            (ids!(sunday_label), 11.0),
            (ids!(monday_label), 11.0),
            (ids!(tuesday_label), 11.0),
            (ids!(wednesday_label), 11.0),
            (ids!(thursday_label), 11.0),
            (ids!(friday_label), 11.0),
            (ids!(saturday_label), 11.0),
            (ids!(phone_button), 14.0),
            (ids!(calendar_save_event_button), 14.0),
            (ids!(clock_timer_button), 14.0),
            (ids!(clock_save_alarm_button), 14.0),
            (ids!(camera_button), 14.0),
            (ids!(settings_button), 14.0),
            (ids!(files_button), 14.0),
            (ids!(email_button), 14.0),
            (ids!(maps_button), 14.0),
            (ids!(music_button), 14.0),
            (ids!(weather_widget), 10.0),
            (ids!(weather_save_button), 14.0),
            (ids!(weather_locate_button), 14.0),
            (ids!(notes_button), 14.0),
            (ids!(calculator_button), 14.0),
            (ids!(browser_button), 14.0),
            (ids!(contacts_button), 14.0),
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
            ids!(phone_button),
            ids!(messages_button),
            ids!(camera_button),
            ids!(photos_button),
            ids!(music_button),
            ids!(maps_button),
            ids!(files_button),
            ids!(notes_button),
            ids!(calculator_button),
            ids!(email_button),
            ids!(browser_button),
            ids!(settings_button),
            ids!(contacts_button),
            ids!(connectivity_button),
        ] {
            let mut widget = self.ui.widget(cx, id);
            script_apply_eval!(cx, widget, {draw_text.text_style.font_size: #(grid_font)});
        }
    }

    fn update_clock(&mut self, cx: &mut Cx) {
        let now = makepad_civil_time::local_now();
        let hour = match now.hour % 12 {
            0 => 12,
            hour => hour,
        };
        let period = if now.hour < 12 { "AM" } else { "PM" };
        let time = format!("{hour}:{:02} {period}", now.minute);
        let minute_key = (now.year, now.month, now.day, now.hour, now.minute);

        if self.event_minute != Some(minute_key) {
            self.ui.button(cx, ids!(time_label)).set_text(cx, &time);
        }
        let day_key = (now.year, now.month, now.day);
        if self.calendar_day != Some(day_key) {
            self.calendar_day = Some(day_key);
            self.ui.button(cx, ids!(calendar_month)).set_text(
                cx,
                &format!("{} {} · Open", MONTHS[(now.month - 1) as usize], now.year),
            );
            let day_labels = [
                ids!(calendar_days.day_1),
                ids!(calendar_days.day_2),
                ids!(calendar_days.day_3),
                ids!(calendar_days.day_4),
                ids!(calendar_days.day_5),
                ids!(calendar_days.day_6),
                ids!(calendar_days.day_7),
                ids!(calendar_days.day_8),
                ids!(calendar_days.day_9),
                ids!(calendar_days.day_10),
                ids!(calendar_days.day_11),
                ids!(calendar_days.day_12),
                ids!(calendar_days.day_13),
                ids!(calendar_days.day_14),
                ids!(calendar_days.day_15),
                ids!(calendar_days.day_16),
                ids!(calendar_days.day_17),
                ids!(calendar_days.day_18),
                ids!(calendar_days.day_19),
                ids!(calendar_days.day_20),
                ids!(calendar_days.day_21),
                ids!(calendar_days.day_22),
                ids!(calendar_days.day_23),
                ids!(calendar_days.day_24),
                ids!(calendar_days.day_25),
                ids!(calendar_days.day_26),
                ids!(calendar_days.day_27),
                ids!(calendar_days.day_28),
                ids!(calendar_days.day_29),
                ids!(calendar_days.day_30),
                ids!(calendar_days.day_31),
                ids!(calendar_days.day_32),
                ids!(calendar_days.day_33),
                ids!(calendar_days.day_34),
                ids!(calendar_days.day_35),
                ids!(calendar_days.day_36),
                ids!(calendar_days.day_37),
                ids!(calendar_days.day_38),
                ids!(calendar_days.day_39),
                ids!(calendar_days.day_40),
                ids!(calendar_days.day_41),
                ids!(calendar_days.day_42),
            ];
            let today = now.day.to_string();
            for (label_id, text) in day_labels
                .into_iter()
                .zip(calendar_cells(now.year, now.month))
            {
                let mut cell = self.ui.widget(cx, label_id);
                let is_today = text == today;
                let (highlight, ink) = if is_today {
                    (1.0f32, vec4(0.08, 0.08, 0.08, 1.0))
                } else {
                    (0.0f32, vec4(0.9, 0.9, 0.9, 1.0))
                };
                script_apply_eval!(cx, cell, {draw_bg.today: #(highlight)});
                let mut label = cell.label(cx, ids!(text));
                label.set_text(cx, &text);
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

        let mut timer_finished = false;
        if let Some(remaining) = self.timer_remaining.as_mut() {
            if *remaining > 0 {
                *remaining -= 1;
            }
            timer_finished = *remaining == 0;
        }
        if timer_finished {
            self.timer_remaining = None;
            self.ui
                .button(cx, ids!(clock_timer_button))
                .set_text(cx, "Start timer");
            self.ui
                .label(cx, ids!(clock_app_status))
                .set_text(cx, "Timer finished. No system notification is configured.");
        } else if self.timer_remaining.is_some() {
            self.refresh_clock_status(cx);
        }
        if let Some(alarm) = self.alarm_time.as_deref() {
            let alarm_minute = format!("{:02}:{:02}", now.hour, now.minute);
            if alarm == alarm_minute && self.alarm_fired_minute != Some(minute_key) {
                self.alarm_fired_minute = Some(minute_key);
                self.ui.label(cx, ids!(clock_app_status)).set_text(
                    cx,
                    "Alarm time reached while the shell is running. System wake notifications are not configured.",
                );
            }
        }
    }

    fn activate_utility(&mut self, cx: &mut Cx, name: &str, app_id: &str) {
        if app_id == "settings" {
            self.open_power_settings(cx);
            return;
        }
        let status = self
            .open_client_app(cx, app_id, AppScreen::Home)
            .unwrap_or_else(|error| format!("{name} unavailable: {error}"));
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
                #[cfg(target_os = "linux")]
                let root = store.root().to_path_buf();
                #[cfg(target_os = "linux")]
                if let Err(error) = self.onboard.start(&root.join("keyboard").join("onboard")) {
                    log!("mobile-os-shell: keyboard: {error}");
                }
                match store.read_state("clock-alarm") {
                    Ok(Some(value)) if valid_alarm_time(value.trim()) => {
                        self.alarm_time = Some(value.trim().to_string());
                        self.ui
                            .text_input(cx, ids!(clock_alarm_input))
                            .set_text(cx, value.trim());
                    }
                    Ok(Some(_)) | Ok(None) => {}
                    Err(error) => log!("mobile-os-shell: could not read saved alarm: {error}"),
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
            }
        }
        self.update_font_sizes(cx);
        self.update_clock(cx);
        self.update_battery_bar(cx);
        self.refresh_clock_status(cx);
        self.refresh_weather(cx);
        self.clock_tick = Some(cx.start_interval(1.0));
    }

    fn handle_actions(&mut self, cx: &mut Cx, actions: &Actions) {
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
        if self.ui.button(cx, ids!(calendar_month)).clicked(actions) {
            self.show_workspace(cx, AppScreen::Calendar);
        } else if self.ui.button(cx, ids!(time_label)).clicked(actions) {
            self.show_workspace(cx, AppScreen::Clock);
        } else if self.ui.button(cx, ids!(weather_widget)).clicked(actions) {
            self.show_workspace(cx, AppScreen::Weather);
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
                self.timer_remaining = None;
                self.ui
                    .button(cx, ids!(clock_timer_button))
                    .set_text(cx, "Start timer");
                self.ui
                    .label(cx, ids!(clock_app_status))
                    .set_text(cx, "Timer stopped.");
            } else {
                let duration = self
                    .ui
                    .text_input(cx, ids!(timer_seconds_input))
                    .text()
                    .trim()
                    .parse::<u64>();
                match duration {
                    Ok(seconds) if (1..=604_800).contains(&seconds) => {
                        self.timer_remaining = Some(seconds);
                        self.ui
                            .button(cx, ids!(clock_timer_button))
                            .set_text(cx, "Stop timer");
                        self.refresh_clock_status(cx);
                    }
                    _ => self
                        .ui
                        .label(cx, ids!(clock_app_status))
                        .set_text(cx, "Enter a timer duration from 1 to 604800 seconds."),
                }
            }
        } else if self
            .ui
            .button(cx, ids!(clock_save_alarm_button))
            .clicked(actions)
        {
            self.save_alarm(cx);
        }

        let requested = [
            (ids!(phone_button), "Phone", "calls"),
            (ids!(messages_button), "Messages", "messages"),
            (ids!(camera_button), "Camera", "camera"),
            (ids!(photos_button), "Photos", "photos"),
            (ids!(music_button), "Music", "music"),
            (ids!(maps_button), "Maps", "maps"),
            (ids!(files_button), "Files", "files"),
            (ids!(notes_button), "Notes", "notes"),
            (ids!(calculator_button), "Calculator", "calculator"),
            (ids!(email_button), "Email", "email"),
            (ids!(browser_button), "Browser", "browser"),
            (ids!(settings_button), "Settings", "settings"),
            (ids!(contacts_button), "Contacts", "contacts"),
            (ids!(connectivity_button), "Device Status", "connectivity"),
        ];
        for (button_id, name, app_id) in requested {
            if self.ui.button(cx, button_id).clicked(actions) {
                if app_id == "connectivity" {
                    #[cfg(target_os = "linux")]
                    let status = connectivity::status_report();
                    #[cfg(not(target_os = "linux"))]
                    let status = "Radio checks require Linux.".to_string();
                    self.ui
                        .label(cx, ids!(utility_status))
                        .set_text(cx, &status);
                } else {
                    self.activate_utility(cx, name, app_id);
                }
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
            if self.battery_ticks >= 10 {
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
            self.weather_ticks += 1;
            if self.weather_ticks >= 1800 {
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
        }
        self.ui.handle_event(cx, event, &mut Scope::empty());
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
            self.update_keyboard_focus(cx);
        }
    }
}

const WEEKDAYS_SHORT: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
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

fn calendar_cells(year: i32, month: u32) -> Vec<String> {
    let first_day = makepad_civil_time::from_ymd(year, month, 1);
    let sunday_offset = (makepad_civil_time::weekday(first_day) + 1) % 7;
    let days_in_month = makepad_civil_time::days_in_month(year, month);
    let mut cells = vec![String::new(); 42];

    for day in 1..=days_in_month {
        cells[sunday_offset as usize + day as usize - 1] = day.to_string();
    }
    cells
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
    events.truncate(2);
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
            if let Some(store) = &self.store {
                let path = store
                    .root()
                    .join("native-apps")
                    .join(format!("surface-{}.input", std::process::id()));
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
                        let scroll = self.ui.view(cx, ids!(shell_content_scroll));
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

fn shell_text_inputs() -> [&'static [LiveId]; 11] {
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
                AppScreen::Home | AppScreen::NativeReader
            );
        let height = if preserve_form {
            Size::Fixed(
                (self.ui.window(cx, ids!(main_window)).get_inner_size(cx).y - 30.0).max(1.0),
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
        calendar_cells, compact_json, escape_ical, format_timer, ical_event_as_legacy_text,
        json_value, parse_local_event, upcoming_local_events, valid_alarm_time, valid_zip,
        weather_icon_from_nws, LocalEvent,
    };
    use makepad_civil_time::LocalDateTime;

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
    fn calendar_places_days_in_sunday_first_columns() {
        let cells = calendar_cells(2026, 10);

        assert_eq!(cells.len(), 42);
        assert!(cells[..4].iter().all(String::is_empty));
        assert_eq!(cells[4], "1");
        assert_eq!(cells[28], "25");
        assert_eq!(cells[34], "31");
    }

    #[test]
    fn calendar_handles_leap_day() {
        let cells = calendar_cells(2024, 2);

        assert_eq!(cells[32], "29");
        assert_eq!(cells.iter().filter(|day| !day.is_empty()).count(), 29);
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
    fn upcoming_events_are_filtered_sorted_and_limited_to_two() {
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
            ["First", "Second"]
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
