//! What the service reports, in the shape the screens need.

use serde_json::{json, Value};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Call {
    pub path: String,
    pub number: String,
    pub name: String,
    pub state: String,
    pub answered: Option<f64>,
    pub muted: bool,
    pub speaker: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PastCall {
    pub number: String,
    pub name: String,
    pub incoming: bool,
    pub answered: bool,
    pub seconds: u64,
    pub seen: bool,
    pub at: f64,
    pub when: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Thread {
    pub key: String,
    pub number: String,
    pub name: String,
    pub body: String,
    pub incoming: bool,
    pub status: String,
    pub unread: u64,
    /// Own texts that failed since the conversation was last on screen.
    pub unsent: u64,
    pub at: f64,
    pub when: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Mail {
    pub id: u64,
    pub account: String,
    pub name: String,
    pub address: String,
    pub subject: String,
    pub seen: bool,
    pub at: f64,
    pub when: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Person {
    pub id: String,
    pub name: String,
    pub phones: Vec<Address>,
    pub emails: Vec<Address>,
    pub note: String,
    /// Some accounts keep their contacts to themselves.
    pub editable: bool,
}

/// A phone number or an email address.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Address {
    pub value: String,
    pub label: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Text {
    pub id: u64,
    pub body: String,
    pub incoming: bool,
    pub status: String,
    pub when: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct State {
    pub call_problem: String,
    /// There is a modem that may take an emergency number even so.
    pub tries_emergencies: bool,
    pub text_problem: String,
    pub mail_problem: String,
    /// Email waits, since signing in would open the keyring's prompt over everything.
    pub keyring_locked: bool,
    /// `None` until Online accounts has answered.
    pub accounts: Option<Vec<(String, String)>>,
    pub call: Option<Call>,
    pub calls: Vec<PastCall>,
    pub threads: Vec<Thread>,
    pub mails: Vec<Mail>,
}

pub fn text(value: &Value, key: &str) -> String {
    value[key].as_str().unwrap_or_default().to_string()
}

/// SQLite has no booleans, so they arrive as numbers too.
fn flag(value: &Value, key: &str) -> bool {
    value[key].as_bool().unwrap_or_else(|| value[key].as_i64().unwrap_or(0) != 0)
}

fn list<T>(value: &Value, key: &str, read: impl Fn(&Value) -> T) -> Vec<T> {
    value[key].as_array().map(|items| items.iter().map(read).collect()).unwrap_or_default()
}

impl State {
    pub fn read(value: &Value) -> Self {
        Self {
            call_problem: text(value, "call_problem"),
            tries_emergencies: flag(value, "tries_emergencies"),
            text_problem: text(value, "text_problem"),
            mail_problem: text(value, "mail_problem"),
            keyring_locked: flag(value, "keyring_locked"),
            accounts: value["accounts"].as_array().map(|accounts| {
                accounts.iter().map(|one| (text(one, "id"), text(one, "address"))).collect()
            }),
            call: value["call"].is_object().then(|| {
                let call = &value["call"];
                Call {
                    path: text(call, "path"),
                    number: text(call, "number"),
                    name: text(call, "name"),
                    state: text(call, "state"),
                    answered: call["answered"].as_f64(),
                    muted: flag(call, "muted"),
                    speaker: flag(call, "speaker"),
                }
            }),
            calls: list(value, "calls", |call| PastCall {
                number: text(call, "number"),
                name: text(call, "name"),
                incoming: flag(call, "incoming"),
                answered: flag(call, "answered"),
                seconds: call["seconds"].as_u64().unwrap_or(0),
                seen: flag(call, "seen"),
                at: call["at"].as_f64().unwrap_or(0.0),
                when: text(call, "when"),
            }),
            threads: read_threads(value),
            mails: list(value, "mails", |mail| Mail {
                id: mail["id"].as_u64().unwrap_or(0),
                account: text(mail, "account"),
                name: text(mail, "name"),
                address: text(mail, "address"),
                subject: text(mail, "subject"),
                seen: flag(mail, "seen"),
                at: mail["at"].as_f64().unwrap_or(0.0),
                when: text(mail, "when"),
            }),
        }
    }

    pub fn missed(&self) -> usize {
        self.calls.iter().filter(|call| !call.seen).count()
    }

    pub fn unread_texts(&self) -> u64 {
        self.threads.iter().map(|thread| thread.unread).sum()
    }

    pub fn unsent_texts(&self) -> u64 {
        self.threads.iter().map(|thread| thread.unsent).sum()
    }

    pub fn unread_mails(&self) -> usize {
        self.mails.iter().filter(|mail| !mail.seen).count()
    }
}

pub fn read_threads(value: &Value) -> Vec<Thread> {
    list(value, "threads", |thread| Thread {
        key: text(thread, "key"),
        number: text(thread, "number"),
        name: text(thread, "name"),
        body: text(thread, "body"),
        incoming: flag(thread, "incoming"),
        status: text(thread, "status"),
        unread: thread["unread"].as_u64().unwrap_or(0),
        unsent: thread["unsent"].as_u64().unwrap_or(0),
        at: thread["at"].as_f64().unwrap_or(0.0),
        when: text(thread, "when"),
    })
}

pub fn read_people(value: &Value) -> Vec<Person> {
    let addresses = |person: &Value, key: &str| {
        list(person, key, |one| Address { value: text(one, "value"), label: text(one, "label") })
    };
    list(value, "people", |person| Person {
        id: text(person, "id"),
        name: text(person, "name"),
        phones: addresses(person, "phones"),
        emails: addresses(person, "emails"),
        note: text(person, "note"),
        editable: flag(person, "editable"),
    })
}

/// Names and sizes of the files attached to an email.
pub fn read_files(value: &Value) -> Vec<(String, u64)> {
    list(value, "files", |file| (text(file, "name"), file["size"].as_u64().unwrap_or(0)))
}

pub fn read_texts(value: &Value) -> Vec<Text> {
    list(value, "texts", |one| Text {
        id: one["id"].as_u64().unwrap_or(0),
        body: text(one, "body"),
        incoming: flag(one, "incoming"),
        status: text(one, "status"),
        when: text(one, "when"),
    })
}

/// The name if the address book has one, and otherwise the number.
pub fn person<'a>(name: &'a str, number: &'a str) -> &'a str {
    if name.is_empty() { number } else { name }
}

/// Numbers are written with and without spaces, so only their last ten digits count.
pub fn number_key(number: &str) -> String {
    let digits: Vec<char> = number.chars().filter(char::is_ascii_digit).collect();
    digits[digits.len().saturating_sub(10)..].iter().collect()
}

/// Whether calls and texts can go there. Some texts come from a name.
pub fn is_dialable(number: &str) -> bool {
    let cleaned: String =
        number.chars().filter(|one| !one.is_whitespace() && !"().-/".contains(*one)).collect();
    let digits = cleaned.strip_prefix('+').unwrap_or(&cleaned);
    (1..=40).contains(&digits.len()) && digits.chars().all(|one| one.is_ascii_digit() || "*#".contains(one))
}

/// New texts that were left before they were sent: to whom, and what. The newest is the last.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NewTexts(Vec<(String, String)>);

impl NewTexts {
    pub fn read(drafts: &Value) -> Self {
        let mut texts = Self::default();
        for one in drafts["older"].as_array().into_iter().flatten().chain([&drafts["new"]]) {
            texts.keep(text(one, "to"), text(one, "body"));
        }
        texts
    }

    /// The newest one, which is all that older versions of Courier know, and the others.
    pub fn split(&self) -> (Value, Value) {
        let mut texts: Vec<_> =
            self.0.iter().map(|(to, body)| json!({"to": to, "body": body})).collect();
        (texts.pop().unwrap_or(Value::Null), texts.into())
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn keep(&mut self, to: String, body: String) {
        self.forget(&to, &body);
        if !body.trim().is_empty() {
            self.0.push((to, body));
        }
    }

    pub fn forget(&mut self, to: &str, body: &str) {
        self.0.retain(|(number, text)| number_key(number) != number_key(to) || text != body);
    }

    /// Takes out the newest one, to go on with it.
    pub fn take(&mut self) -> Option<(String, String)> {
        self.0.pop()
    }

    /// Takes out what was last written to this number.
    pub fn take_for(&mut self, number: &str) -> Option<String> {
        let key = number_key(number);
        let place = self.0.iter().rposition(|(to, _)| !key.is_empty() && number_key(to) == key)?;
        Some(self.0.remove(place).1)
    }
}

impl Address {
    /// `words` are in lower case.
    fn contains(&self, words: &str) -> bool {
        let is_number = words.chars().all(|one| one.is_ascii_digit() || " +-().".contains(one));
        let digits = |text: &str| text.chars().filter(char::is_ascii_digit).collect::<String>();
        self.value.to_lowercase().contains(words)
            || is_number && !digits(words).is_empty() && digits(&self.value).contains(&digits(words))
    }
}

impl Person {
    pub fn contains(&self, words: &str) -> bool {
        self.name.to_lowercase().contains(words)
            || self.phones.iter().chain(&self.emails).any(|one| one.contains(words))
    }
}

/// Numbers or email addresses to offer for what has been typed.
pub fn matching<'a>(
    people: &'a [Person],
    typed: &str,
    phones: bool,
) -> impl Iterator<Item = (&'a Person, &'a Address)> {
    let typed = typed.trim().to_lowercase();
    people
        .iter()
        .flat_map(move |person| {
            let addresses = if phones { &person.phones } else { &person.emails };
            addresses.iter().map(move |one| (person, one))
        })
        .filter(move |(person, one)| {
            one.value.to_lowercase() != typed
                && (person.name.to_lowercase().contains(&typed) || one.contains(&typed))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_is_read_and_counted() {
        let state = State::read(&json!({
            "call_problem": "", "accounts": [{"id": "a", "address": "me@x"}],
            "call": {"path": "/1", "number": "5", "state": "active", "answered": 3.5, "muted": true},
            "calls": [{"number": "1", "seen": 0, "answered": 0, "incoming": 1},
                      {"number": "2", "seen": 1, "answered": 1, "seconds": 61}],
            "threads": [{"key": "1", "unread": 2}, {"key": "2", "unread": 1, "unsent": 4}],
            "mails": [{"id": 7, "seen": 0}, {"id": 8, "seen": 1}]
        }));
        assert_eq!((state.missed(), state.unread_texts(), state.unread_mails()), (1, 3, 1));
        assert_eq!(state.unsent_texts(), 4);
        assert_eq!(state.accounts, Some(vec![("a".into(), "me@x".into())]));
        let call = state.call.unwrap();
        assert!(call.muted && !call.speaker && call.answered == Some(3.5));
    }

    #[test]
    fn an_incomplete_state_is_empty_rather_than_wrong() {
        let state = State::read(&json!({"call": null, "accounts": null}));
        assert_eq!(state, State::default());
        assert!(read_texts(&json!({})).is_empty());
    }

    #[test]
    fn no_unsent_text_takes_the_place_of_another() {
        let mut texts = NewTexts::default();
        for (to, body) in [("555 0100", "One"), ("", "To whom?"), ("555-0101", "Two"), ("555-0101", "  ")] {
            texts.keep(to.into(), body.into());
        }
        let (newest, older) = texts.split();
        assert_eq!(newest, json!({"to": "555-0101", "body": "Two"}));
        assert_eq!(older.as_array().unwrap().len(), 2);
        assert_eq!(NewTexts::read(&json!({"new": newest, "older": older})), texts);
        // An older version of Courier wrote only the newest one, or nothing.
        assert_eq!(NewTexts::read(&json!({"new": newest})).split(), (newest, json!([])));
        assert!(NewTexts::read(&json!({"new": null})).is_empty());

        assert_eq!(texts.take_for("5550100"), Some("One".into()));
        assert_eq!((texts.take_for("5550100"), texts.take_for("")), (None, None));
        texts.forget("5550101", "Something else");
        texts.keep(String::new(), "To whom?".into());
        assert_eq!(texts.take(), Some((String::new(), "To whom?".into())));
        texts.forget("5550101", "Two");
        assert_eq!(texts.take(), None);
    }

    #[test]
    fn numbers_that_can_be_answered_are_told_from_names() {
        for number in ["+1 (555) 010-0100", "911", "*100#", "555.0100/2"] {
            assert!(is_dialable(number), "{number}");
        }
        for name in ["", "+", "Example Bank", "BANK24", "Unknown", "+1+2", &"1".repeat(41)] {
            assert!(!is_dialable(name), "{name}");
        }
    }

    #[test]
    fn people_are_found_by_name_and_number_but_not_once_chosen() {
        let people = read_people(&json!({"people": [
            {"id": "b 1", "name": "Dana", "phones": [{"value": "555-0100", "label": "Work"}],
             "emails": [{"value": "d@x"}], "editable": true},
            {"id": "b 2", "name": "Lee", "phones": [{"value": "5550177"}]}]}));
        assert!(people[0].editable && people[0].phones[0].label == "Work" && !people[1].editable);
        let found = |typed, phones| matching(&people, typed, phones).count();
        assert_eq!((found("da", true), found("555", true), found("DAN", false)), (1, 2, 1));
        assert_eq!((found("", true), found("555-0100", true), found("5550100", true)), (2, 0, 1));
        assert!(people[0].contains("5550100") && people[0].contains("d@x") && !people[1].contains("d@x"));
        // Without a digit there is nothing to compare numbers with.
        assert!(!people[1].contains("-"));
    }
}
