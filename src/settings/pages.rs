//! What each page of Settings says and offers. It only reads, so that it can be tried without a screen.

use super::{Act, Field, Page, Settings};
use crate::list::{size_text, Row, Style};
use crate::power::PowerAction;
use serde_json::{json, Value};

/// A page as it should be on screen.
#[derive(Debug, Default)]
pub struct Layout {
    pub title: String,
    pub rows: Vec<(Row, Option<Act>)>,
    /// Up to two lines for a finger: what they ask for, their name, and where they are.
    pub sliders: Vec<(&'static str, &'static str, f64)>,
    pub fields: Vec<(Field, &'static str)>,
    pub primary: Option<(String, Act)>,
    pub second: Option<(String, Act)>,
    /// What the page explains, unless something has just happened.
    pub about: String,
}

fn row(title: impl Into<String>, detail: impl Into<String>) -> Row {
    Row { title: title.into(), detail: detail.into(), ..Row::default() }
}

fn link(title: &str, detail: impl Into<String>, page: Page) -> (Row, Option<Act>) {
    (Row { side: "›".to_string(), ..row(title, detail) }, Some(Act::Go(page)))
}

fn switch(title: &str, detail: impl Into<String>, on: bool, act: Act) -> (Row, Option<Act>) {
    let (side, style) = if on { ("ON", Style::Marked) } else { ("OFF", Style::Plain) };
    (Row { side: side.to_string(), style, ..row(title, detail) }, Some(act))
}

fn fact(title: &str, detail: impl Into<String>) -> (Row, Option<Act>) {
    (row(title, detail), None)
}

fn words(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_string()
}

fn list(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

fn joined(parts: &[&str]) -> String {
    parts.iter().filter(|part| !part.is_empty()).copied().collect::<Vec<_>>().join("  ·  ")
}

pub fn zone_offset(minutes: i64) -> String {
    let (sign, minutes) = (if minutes < 0 { '-' } else { '+' }, minutes.abs());
    match minutes % 60 {
        0 => format!("UTC{sign}{}", minutes / 60),
        rest => format!("UTC{sign}{}:{rest:02}", minutes / 60),
    }
}

pub fn zone_name(zone: &str) -> String {
    zone.replace('_', " ").replace('/', "  ·  ")
}

fn span(minutes: i64) -> String {
    match (minutes / 1440, minutes / 60 % 24, minutes % 60) {
        (0, 0, minutes) => format!("{minutes} min"),
        (0, hours, minutes) => format!("{hours} h {minutes} min"),
        (days, hours, _) => format!("{} {hours} h", crate::list::count(days as usize, "day")),
    }
}

impl Settings {
    fn part(&self, name: &str) -> &Value {
        self.parts.get(name).unwrap_or(&Value::Null)
    }

    /// Whether a page has to wait for its part, and what it says until then.
    fn missing(&self, name: &str) -> Option<String> {
        match self.parts.get(name) {
            None => Some("One moment…".to_string()),
            Some(Value::Null) => Some("This phone does not tell that right now.".to_string()),
            _ => None,
        }
    }

    fn network(&self, id: &str) -> &Value {
        list(&self.part("wifi")["networks"]).iter().find(|one| one["id"] == id).unwrap_or(&Value::Null)
    }

    fn gadget(&self, id: &str) -> &Value {
        list(&self.part("bluetooth")["devices"]).iter().find(|one| one["id"] == id).unwrap_or(&Value::Null)
    }

    fn account(&self, id: &str) -> &Value {
        list(self.part("accounts")).iter().find(|one| one["id"] == id).unwrap_or(&Value::Null)
    }

    pub fn layout(&self) -> Layout {
        if let Some(question) = &self.question {
            return pairing(question);
        }
        match self.page() {
            Page::Main => self.main_page(),
            Page::Wifi => self.wifi_page(),
            Page::Network(id) => self.network_page(id),
            Page::Hidden => Layout {
                title: "Join a hidden network".to_string(),
                fields: vec![(Field::Plain, "Name of the network"), (Field::Secret, "Password, if it has one")],
                primary: Some(("JOIN".to_string(), Act::JoinHidden)),
                ..Layout::default()
            },
            Page::Bluetooth => self.bluetooth_page(),
            Page::Device(id) => self.device_page(id),
            Page::Mobile => self.mobile_page(),
            Page::AccessPoint => Layout {
                title: "Access point".to_string(),
                fields: vec![(Field::Plain, "Access point (APN)")],
                primary: Some(("USE THIS ONE".to_string(), Act::AccessPoint)),
                second: Some(("LEAVE IT TO THE MODEM".to_string(), Act::Ask(json!({"do": "data", "value": self.part("mobile")["data"] == true, "apn": "auto"})))),
                about: "Your carrier names it. It is only needed if mobile data does not work.".to_string(),
                ..Layout::default()
            },
            Page::Sound => self.sound_page(),
            Page::Display => self.display_page(),
            Page::Battery => self.battery_page(),
            Page::Accounts => self.accounts_page(),
            Page::Account(id) => self.account_page(id),
            Page::AddAccount => Layout {
                title: "Add an account".to_string(),
                rows: vec![
                    link("Google", "Email, calendar and contacts", Page::Google(String::new())),
                    link("Email", "Any provider with IMAP", Page::Email),
                    link("Nextcloud", "Calendar and contacts", Page::Nextcloud),
                    link("Calendar server", "Calendar and contacts with CalDAV", Page::Dav),
                    link("Microsoft", "Cannot be added right now", Page::Microsoft),
                ],
                ..Layout::default()
            },
            Page::Google(again) => self.google_page(again),
            Page::AccountPassword(id) => Layout {
                title: "Sign in again".to_string(),
                rows: vec![fact("Account", words(&self.account(id)["name"]))],
                fields: vec![(Field::Secret, "Password")],
                primary: Some(("SIGN IN".to_string(), Act::AccountPassword(id.clone()))),
                about: "The password is kept in the phone's keyring.".to_string(),
                ..Layout::default()
            },
            Page::Microsoft => Layout {
                title: "Microsoft".to_string(),
                about: "Microsoft takes no passwords from other apps any more, and has closed the service that told this phone whose account it signs in to. So email of Outlook, Hotmail and Microsoft 365 is read in the browser for now.".to_string(),
                ..Layout::default()
            },
            Page::Email => {
                let mut fields = vec![(Field::Address, "Email address"), (Field::Secret, "Password"), (Field::Name, "Your name")];
                if self.servers {
                    fields.extend([(Field::Server, "IMAP server, such as imap.example.org"), (Field::Other, "SMTP server, such as smtp.example.org")]);
                }
                Layout {
                    title: "Email".to_string(),
                    fields,
                    primary: Some(("SIGN IN".to_string(), Act::AddEmail)),
                    about: "The password is kept in the phone's keyring. To find the servers, only the part after the @ is looked up.".to_string(),
                    ..Layout::default()
                }
            }
            Page::Nextcloud => Layout {
                title: "Nextcloud".to_string(),
                fields: vec![(Field::Server, "Server, such as cloud.example.org"), (Field::Plain, "Your name there"), (Field::Secret, "Password")],
                primary: Some(("SIGN IN".to_string(), Act::AddServer("account-nextcloud"))),
                about: "With sign-in in two steps, Nextcloud makes a password for apps in its own settings.".to_string(),
                ..Layout::default()
            },
            Page::Dav => Layout {
                title: "Calendar server".to_string(),
                fields: vec![(Field::Server, "Server, such as caldav.example.org"), (Field::Plain, "Your name there"), (Field::Secret, "Password")],
                primary: Some(("SIGN IN".to_string(), Act::AddServer("account-dav"))),
                about: "For Fastmail, iCloud, mailbox.org, Radicale and others. Many of them want a password made for apps.".to_string(),
                ..Layout::default()
            },
            Page::Clock => Layout {
                title: "Date and time".to_string(),
                rows: vec![
                    fact("Now", self.now.clone()),
                    link("Time zone", zone_name(&self.zone), Page::Zones),
                ],
                about: "The clock sets itself from the internet.".to_string(),
                ..Layout::default()
            },
            Page::Zones => self.zones_page(),
            Page::Storage => self.storage_page(),
            Page::About => self.about_page(),
            Page::Power => self.power_page(),
        }
    }

    fn main_page(&self) -> Layout {
        let wait = |name: &str, text: String| self.missing(name).unwrap_or(text);
        let wifi = self.part("wifi");
        let wifi_text = match wifi["state"].as_str() {
            _ if wifi["there"] != true => "Not there right now".to_string(),
            _ if wifi["on"] != true => "Off".to_string(),
            Some("connected") => list(&wifi["networks"]).iter().find(|one| one["state"] == "connected").map_or("Connected".to_string(), |one| words(&one["name"])),
            Some("connecting") => "Connecting".to_string(),
            _ => "No network".to_string(),
        };
        let bluetooth = self.part("bluetooth");
        let bluetooth_text = match list(&bluetooth["devices"]).iter().find(|one| one["connected"] == true) {
            _ if bluetooth["there"] != true => "Not there right now".to_string(),
            _ if bluetooth["on"] != true => "Off".to_string(),
            Some(device) => words(&device["name"]),
            None => "On".to_string(),
        };
        let mobile = self.part("mobile");
        let mobile_text = if mobile["there"] == true {
            joined(&[mobile["carrier"].as_str().unwrap_or_default(), mobile["signal"].as_str().unwrap_or_default(), if mobile["data"] == true { "data on" } else { "data off" }])
        } else {
            "Modem off".to_string()
        };
        let speaker = &self.part("sound")["speaker"];
        let sound = match speaker["level"].as_i64() {
            Some(_) if speaker["muted"] == true => "Silent".to_string(),
            Some(level) => format!("{level}%"),
            None => "No speaker right now".to_string(),
        };
        let display = self.part("display");
        let battery = self.part("battery");
        let accounts = list(self.part("accounts")).len();
        let home = &self.part("storage")["home"];
        let space = |name: &str| size_text(home[name].as_u64().unwrap_or(0));
        let nfc = self.part("nfc");
        let tags = nfc["on"] == true;
        let tags = switch("NFC", "Reads tags held to the back of the phone", tags, Act::Ask(json!({"do": "nfc", "value": !tags})));
        Layout {
            rows: vec![
                link("Wi-Fi", wait("wifi", wifi_text), Page::Wifi),
                link("Bluetooth", wait("bluetooth", bluetooth_text), Page::Bluetooth),
                link("Mobile network", wait("mobile", mobile_text), Page::Mobile),
                link("Sound", wait("sound", sound), Page::Sound),
                link("Display", wait("display", if display["there"] == true { format!("Brightness {}%", display["level"]) } else { "No control of the brightness".to_string() }), Page::Display),
                link("Battery", wait("battery", match battery["level"].as_i64() {
                    Some(level) => joined(&[&format!("{level}%"), battery["status"].as_str().unwrap_or_default()]),
                    None => "None was found".to_string(),
                }), Page::Battery),
                link("Accounts", wait("accounts", if accounts == 0 { "Email, calendar and contacts".to_string() } else { crate::list::count(accounts, "account") }), Page::Accounts),
                link("Date and time", zone_name(&self.zone), Page::Clock),
                link("Storage", wait("storage", format!("{} of {} free", space("free"), space("all"))), Page::Storage),
                link("About this phone", concat!("TabulaOS ", env!("CARGO_PKG_VERSION")), Page::About),
                link("Restart or switch off", "", Page::Power),
            ].into_iter().chain((nfc["there"] == true).then_some(tags)).collect(),
            ..Layout::default()
        }
    }

    fn wifi_page(&self) -> Layout {
        let title = "Wi-Fi".to_string();
        let wifi = self.part("wifi");
        if let Some(about) = self.missing("wifi") {
            return Layout { title, about, ..Layout::default() };
        }
        if wifi["there"] != true {
            return Layout { title, about: "This phone has no Wi-Fi right now.".to_string(), ..Layout::default() };
        }
        let on = wifi["on"] == true;
        let mut rows = vec![switch("Wi-Fi", "", on, Act::Ask(json!({"do": "wifi-switch", "value": !on})))];
        for one in list(&wifi["networks"]).iter().filter(|one| one["near"] == true || one["saved"] == true) {
            let state = match one["state"].as_str() {
                Some("connected") => "Connected",
                Some("connecting") => "Connecting…",
                _ if one["saved"] == true => "Saved",
                _ => match one["lock"].as_str() {
                    Some("open" | "owe") => "Open to everyone",
                    Some("password") => "Needs its password",
                    _ => "Cannot be joined",
                },
            };
            let quality = if one["near"] == true { words(&one["quality"]) } else { "Not near".to_string() };
            let style = if one["state"] == "connected" { Style::Marked } else { Style::Plain };
            let row = Row { side: "›".to_string(), style, ..row(words(&one["name"]), joined(&[state, &quality])) };
            rows.push((row, Some(Act::Go(Page::Network(words(&one["id"]))))));
        }
        if on {
            rows.push(link("Another network", "One that hides its name", Page::Hidden));
        }
        Layout { title, rows, ..Layout::default() }
    }

    fn network_page(&self, id: &str) -> Layout {
        let network = self.network(id);
        if network.is_null() {
            return Layout { title: "Wi-Fi".to_string(), about: "This network is not near any more.".to_string(), ..Layout::default() };
        }
        let mut layout = Layout { title: words(&network["name"]), ..Layout::default() };
        let saved = network["saved"] == true;
        let lock = network["lock"].as_str().unwrap_or_default();
        layout.rows.push(fact("Protection", match lock {
            "open" => "None: others can listen in",
            "owe" => "Encrypted, without a password",
            "company" => "With a name and a password for each user",
            "old" => "Of a kind that anyone can break",
            _ => "Password",
        }));
        if network["near"] == true {
            layout.rows.push(fact("Signal", words(&network["quality"])));
        }
        if saved {
            layout.second = Some((self.twice("FORGET THIS NETWORK"), Act::Sure(json!({"do": "wifi-forget", "id": id}))));
        }
        if network["state"] == "connected" {
            layout.rows.push(fact("Address", words(&self.part("wifi")["address"])));
            layout.primary = Some(("LEAVE".to_string(), Act::Ask(json!({"do": "wifi-leave"}))));
            return layout;
        }
        if network["near"] != true {
            layout.about = "The phone joins this network by itself when it is near.".to_string();
            return layout;
        }
        match lock {
            "company" => layout.about = "Tabula cannot join networks of companies and schools yet.".to_string(),
            "old" => layout.about = "Tabula does not join such networks.".to_string(),
            "password" if !saved || self.retype => {
                layout.fields.push((Field::Secret, "Password"));
                layout.primary = Some(("JOIN".to_string(), Act::Join(id.to_string())));
            }
            _ => layout.primary = Some(("JOIN".to_string(), Act::Join(id.to_string()))),
        }
        if saved && lock == "password" && !self.retype {
            layout.rows.push((Row { side: "›".to_string(), ..row("Type the password again", "If it has changed") }, Some(Act::Retype)));
        }
        layout
    }

    fn bluetooth_page(&self) -> Layout {
        let title = "Bluetooth".to_string();
        let bluetooth = self.part("bluetooth");
        if let Some(about) = self.missing("bluetooth") {
            return Layout { title, about, ..Layout::default() };
        }
        if bluetooth["there"] != true {
            return Layout { title, about: "This phone has no Bluetooth right now.".to_string(), ..Layout::default() };
        }
        let on = bluetooth["on"] == true;
        let mut rows = vec![switch("Bluetooth", if on { words(&bluetooth["name"]) } else { String::new() }, on, Act::Ask(json!({"do": "bluetooth-switch", "value": !on})))];
        let devices = list(&bluetooth["devices"]);
        for one in devices {
            let state = match (one["connected"] == true, one["paired"] == true) {
                (true, _) => "Connected",
                (_, true) => "Paired",
                _ => "New",
            };
            let battery = one["battery"].as_i64().map_or(String::new(), |level| format!("battery {level}%"));
            let style = if one["connected"] == true { Style::Marked } else { Style::Plain };
            rows.push((Row { side: "›".to_string(), style, ..row(words(&one["name"]), joined(&[state, &battery])) }, Some(Act::Go(Page::Device(words(&one["id"]))))));
        }
        let about = if on { "Looking for devices. Make the other one visible." } else { "" };
        Layout { title, rows, about: about.to_string(), ..Layout::default() }
    }

    fn device_page(&self, id: &str) -> Layout {
        let device = self.gadget(id);
        if device.is_null() {
            return Layout { title: "Bluetooth".to_string(), about: "This device is not near any more.".to_string(), ..Layout::default() };
        }
        let (connected, paired) = (device["connected"] == true, device["paired"] == true);
        let mut rows = vec![fact("State", if connected { "Connected" } else if paired { "Paired" } else { "New" })];
        if let Some(level) = device["battery"].as_i64() {
            rows.push(fact("Battery", format!("{level}%")));
        }
        let (text, act) = if connected { ("DISCONNECT", "bluetooth-disconnect") } else if paired { ("CONNECT", "bluetooth-connect") } else { ("PAIR", "bluetooth-connect") };
        Layout {
            title: words(&device["name"]),
            rows,
            primary: Some((text.to_string(), Act::Ask(json!({"do": act, "id": id})))),
            second: paired.then(|| (self.twice("FORGET THIS DEVICE"), Act::Sure(json!({"do": "bluetooth-forget", "id": id})))),
            ..Layout::default()
        }
    }

    fn mobile_page(&self) -> Layout {
        let title = "Mobile network".to_string();
        if let Some(about) = self.missing("mobile") {
            return Layout { title, about, ..Layout::default() };
        }
        let mobile = self.part("mobile");
        if mobile["there"] != true {
            return Layout { title, about: "The modem does not run right now.".to_string(), ..Layout::default() };
        }
        let data = mobile["data"] == true;
        let mut rows = vec![fact("Signal", joined(&[
            mobile["carrier"].as_str().unwrap_or_default(),
            mobile["signal"].as_str().unwrap_or_default(),
            if mobile["roaming"] == true { "roaming" } else { "" },
        ]))];
        let mut about = String::new();
        if mobile["data_there"] == true {
            rows.push(switch("Mobile data", words(&mobile["data_text"]), data, Act::Ask(json!({"do": "data", "value": !data}))));
            let apn = mobile["apn"].as_str().filter(|apn| !apn.is_empty()).unwrap_or("The modem chooses it");
            rows.push(link("Access point", apn, Page::AccessPoint));
            about = "Mobile data is used only without Wi-Fi, and never while roaming. Your carrier may charge for it.".to_string();
        }
        let radio = mobile["radio"] == true;
        rows.push(switch("Mobile radio", "Calls and texts need it", radio, Act::Sure(json!({"do": "radio", "value": !radio}))));
        Layout { title, rows, about, ..Layout::default() }
    }

    fn sound_page(&self) -> Layout {
        let title = "Sound".to_string();
        if let Some(about) = self.missing("sound") {
            return Layout { title, about, ..Layout::default() };
        }
        let mut layout = Layout { title, ..Layout::default() };
        for (name, label, switched, mute) in [
            ("speaker", "Volume", "Silent", "speaker-mute"),
            ("microphone", "Microphone", "Microphone off", "microphone-mute"),
        ] {
            let part = &self.part("sound")[name];
            let Some(level) = part["level"].as_f64() else { continue };
            layout.sliders.push((name, label, level));
            let muted = part["muted"] == true;
            layout.rows.push(switch(switched, "", muted, Act::Ask(json!({"do": mute, "value": !muted}))));
        }
        if layout.sliders.is_empty() {
            layout.about = "No speaker and no microphone was found.".to_string();
        }
        layout
    }

    fn display_page(&self) -> Layout {
        let title = "Display".to_string();
        if let Some(about) = self.missing("display") {
            return Layout { title, about, ..Layout::default() };
        }
        let display = self.part("display");
        let level = display["level"].as_f64().filter(|_| display["there"] == true);
        let mut rows = vec![self.percentage_row()];
        if let Some(automatic) = display["automatic"].as_bool() {
            let act = Act::Ask(json!({"do": "automatic-brightness", "value": !automatic}));
            rows.insert(0, switch("Automatic brightness", "Follows the light. The slider makes it brighter or darker", automatic, act));
        }
        Layout {
            title,
            sliders: level.map(|level| ("brightness", "Brightness", level)).into_iter().collect(),
            about: if level.is_none() { "The brightness of this display cannot be changed.".to_string() } else { String::new() },
            rows,
            ..Layout::default()
        }
    }

    fn percentage_row(&self) -> (Row, Option<Act>) {
        switch("Battery percentage", "Shown at the top of every page", self.percentage, Act::Percentage)
    }

    fn battery_page(&self) -> Layout {
        let title = "Battery".to_string();
        if let Some(about) = self.missing("battery") {
            return Layout { title, about, ..Layout::default() };
        }
        let battery = self.part("battery");
        let mut rows = Vec::new();
        let mut tell = |name: &str, text: Option<String>| rows.extend(text.filter(|text| !text.is_empty()).map(|text| fact(name, text)));
        let number = |name: &str| battery[name].as_f64();
        tell("Charge", number("level").map(|level| format!("{level:.0}%")));
        tell("State", Some(words(&battery["status"])));
        let charging = battery["status"] == "Charging";
        tell(if charging { "Charging with" } else { "In use" }, number("watts").map(|watts| format!("{watts:.1} W")));
        tell("Temperature", number("warm").map(|warm| format!("{warm:.0} °C  ·  {:.0} °F", warm * 1.8 + 32.0)));
        tell("Of its first capacity", number("capacity").map(|share| format!("{share:.0}%")));
        tell("Charged", number("cycles").filter(|cycles| *cycles > 0.0).map(|cycles| crate::list::count(cycles as usize, "time")));
        rows.push(self.percentage_row());
        Layout { title, rows, ..Layout::default() }
    }

    fn accounts_page(&self) -> Layout {
        let title = "Accounts".to_string();
        if let Some(about) = self.missing("accounts") {
            return Layout { title, about, ..Layout::default() };
        }
        let accounts = list(self.part("accounts"));
        let rows = accounts.iter().map(|one| {
            let attention = one["attention"] == true;
            let state = if attention { "Needs to be signed in again" } else { "" };
            let style = if attention { Style::Marked } else { Style::Plain };
            let row = Row { side: "›".to_string(), style, ..row(words(&one["name"]), joined(&[one["provider"].as_str().unwrap_or_default(), state])) };
            (row, Some(Act::Go(Page::Account(words(&one["id"])))))
        });
        Layout {
            title,
            rows: rows.collect(),
            primary: Some(("ADD AN ACCOUNT".to_string(), Act::Go(Page::AddAccount))),
            about: if accounts.is_empty() { "Accounts bring email to Courier and events to Chronos.".to_string() } else { String::new() },
            ..Layout::default()
        }
    }

    fn google_page(&self, again: &str) -> Layout {
        let mut layout = Layout { title: "Google".to_string(), ..Layout::default() };
        if let Some(who) = self.account(again)["name"].as_str() {
            layout.rows.push(fact("Account", who));
        }
        let begin = Act::Ask(json!({"do": "account-page", "provider": "google", "id": again}));
        if self.signing.is_some() {
            layout.about = "Sign in on Google's page. This page goes on by itself afterwards.".to_string();
            layout.primary = Some(("OPEN THE PAGE AGAIN".to_string(), begin));
            layout.second = Some(("GIVE UP".to_string(), Act::GiveUp));
        } else {
            layout.about = "Google's own page opens in the browser, and Tabula does not see your password. Google names GNOME as the one that asks: that is the part of this phone that keeps your accounts.".to_string();
            layout.primary = Some(("SIGN IN AT GOOGLE".to_string(), begin));
        }
        layout
    }

    fn account_page(&self, id: &str) -> Layout {
        let account = self.account(id);
        if account.is_null() {
            return Layout { title: "Accounts".to_string(), about: "This account is not there any more.".to_string(), ..Layout::default() };
        }
        let mut rows = vec![fact("Provider", words(&account["provider"]))];
        for one in list(&account["uses"]) {
            let on = one["on"] == true;
            rows.push(switch(one["label"].as_str().unwrap_or_default(), "", on, Act::Ask(json!({"do": "account-use", "id": id, "name": one["name"], "value": !on}))));
        }
        let attention = account["attention"] == true;
        let again = match account["again"].as_str() {
            Some("page") => Some(Page::Google(id.to_string())),
            Some("password") => Some(Page::AccountPassword(id.to_string())),
            _ => None,
        };
        Layout {
            title: words(&account["name"]),
            rows,
            primary: again.filter(|_| attention).map(|page| ("SIGN IN AGAIN".to_string(), Act::Go(page))),
            second: Some((self.twice("REMOVE THIS ACCOUNT"), Act::Sure(json!({"do": "account-remove", "id": id})))),
            about: if attention { "The provider has refused the last sign-in, or could not be reached.".to_string() } else { String::new() },
            ..Layout::default()
        }
    }

    fn zones_page(&self) -> Layout {
        let rows = self.zones.iter().map(|one| {
            let zone = words(&one["zone"]);
            let chosen = zone == self.zone;
            let row = Row {
                side: zone_offset(one["minutes"].as_i64().unwrap_or(0)),
                style: if chosen { Style::Marked } else { Style::Plain },
                ..row(zone.rsplit('/').next().unwrap_or(&zone).replace('_', " "), zone.split('/').next().unwrap_or_default())
            };
            (row, Some(Act::Zone(zone)))
        });
        Layout { title: "Time zone".to_string(), rows: rows.collect(), fields: vec![(Field::Words, "City or region")], ..Layout::default() }
    }

    fn storage_page(&self) -> Layout {
        let title = "Storage".to_string();
        if let Some(about) = self.missing("storage") {
            return Layout { title, about, ..Layout::default() };
        }
        let storage = self.part("storage");
        let room = |name: &str| {
            let space = |which: &str| size_text(storage[name][which].as_u64().unwrap_or(0));
            format!("{} of {} free", space("free"), space("all"))
        };
        let mut rows = vec![fact(if storage["one"] == true { "Whole phone" } else { "Your files and apps" }, room("home"))];
        if storage["one"] != true {
            rows.push(fact("System", room("system")));
        }
        for one in list(self.part("folders")) {
            rows.push(fact(one["name"].as_str().unwrap_or_default(), size_text(one["bytes"].as_u64().unwrap_or(0))));
        }
        let about = if self.parts.contains_key("folders") { "" } else { "Measuring the folders…" };
        Layout { title, rows, about: about.to_string(), primary: Some(("LOOK AT THE FILES".to_string(), Act::Files)), ..Layout::default() }
    }

    fn about_page(&self) -> Layout {
        let title = "About this phone".to_string();
        if let Some(about) = self.missing("about") {
            return Layout { title, about, ..Layout::default() };
        }
        let about = self.part("about");
        let mut rows = vec![fact("TabulaOS", env!("CARGO_PKG_VERSION"))];
        for (name, text) in [
            ("Device", words(&about["model"])),
            ("Built on", words(&about["system"])),
            ("Kernel", words(&about["kernel"])),
            ("Processor", format!("{}  ·  {} cores", words(&about["processor"]), about["cores"])),
            ("Memory", size_text(about["memory"].as_u64().unwrap_or(0))),
            ("Running for", span(about["minutes"].as_i64().unwrap_or(0))),
        ] {
            if !text.is_empty() {
                rows.push(fact(name, text));
            }
        }
        Layout { title, rows, ..Layout::default() }
    }

    fn power_page(&self) -> Layout {
        let mut layout = Layout { title: "Restart or switch off".to_string(), ..Layout::default() };
        let text = match self.power {
            None => {
                layout.rows = vec![
                    (row("Restart", "Takes about a minute"), Some(Act::Power(PowerAction::Restart))),
                    (row("Switch off", ""), Some(Act::Power(PowerAction::Shutdown))),
                ];
                layout.about = "What is not saved yet may be lost.".to_string();
                return layout;
            }
            Some(PowerAction::Restart) => "RESTART NOW",
            Some(PowerAction::Shutdown) => "SWITCH OFF NOW",
        };
        layout.about = "Is everything saved?".to_string();
        layout.primary = Some((text.to_string(), Act::PowerNow));
        layout.second = Some(("CANCEL".to_string(), Act::Back));
        layout
    }

    fn twice(&self, text: &str) -> String {
        if self.sure.is_some() { "TAP AGAIN".to_string() } else { text.to_string() }
    }
}

/// What another device asks during pairing.
fn pairing(question: &Value) -> Layout {
    let (device, code) = (words(&question["device"]), words(&question["code"]));
    let mut layout = Layout {
        title: "Pairing".to_string(),
        second: Some(("REFUSE".to_string(), Act::Answer(false))),
        ..Layout::default()
    };
    match question["kind"].as_str() {
        Some("compare") => {
            layout.about = format!("Does “{device}” show the same number?");
            layout.rows.push(fact(&code, ""));
            layout.primary = Some(("YES, PAIR".to_string(), Act::Answer(true)));
        }
        Some("enter") => {
            layout.about = format!("Type the code of “{device}”. It is often 0000 or 1234.");
            layout.fields.push((Field::Plain, "Code"));
            layout.primary = Some(("PAIR".to_string(), Act::Answer(true)));
        }
        Some("allow") => {
            layout.about = format!("“{device}” wants to connect.");
            layout.primary = Some(("ALLOW".to_string(), Act::Answer(true)));
        }
        _ => {
            layout.about = format!("Type this code on “{device}”.");
            layout.rows.push(fact(&code, ""));
        }
    }
    layout
}
