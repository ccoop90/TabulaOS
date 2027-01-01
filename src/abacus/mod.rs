//! Tabula Abacus: a pocket calculator, and behind it a graphing calculator that does algebra.
//!
//! `scripts/abacus-service.py` does the algebra. Curves, tables and statistics are worked out
//! here, and so are plain numbers where the service is missing.

mod algebra;
mod catalog;
mod eval;
mod expr;
mod keys;
mod layout;
mod line;
mod plot;
mod pocket;
mod stats;
pub mod view;

use crate::list::{choose_tab, count, pointer, shorten, show_note, Place, Row, SlateList, Style};
use crate::service::Service;
use algebra::{request, Answer};
use catalog::GROUPS;
use eval::{show, slope, Angle, Formula, Memory};
use expr::{parse, sign_of, Expr};
use keys::{of_page, Act, Page, POCKET};
use line::Line;
use makepad_widgets::*;
use plot::{color_of, grid, Kind, Look, Window};
use pocket::Pocket;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use view::{AbacusEntry, AbacusGraph, AbacusKeys, AbacusTable, AbacusTape, Finger, GraphAction, Graphs, Item, Sheet, TableAction, TapeTap};

const HELPER: &str = "abacus-service.py";
/// Digits of a decimal answer.
const DIGITS: usize = 10;
const SURE_FOR: Duration = Duration::from_secs(4);
/// A calculation that takes longer than this can be stopped.
const LONG: Duration = Duration::from_millis(700);
const MOST_HISTORY: usize = 120;
const MOST_PLOTS: usize = 12;
const MOST_POINTS: usize = 2000;
/// Curves that fit next to one another in a table.
const MOST_COLUMNS: usize = 3;
const TABLE_ROWS: i64 = 24;
/// Longer answers are kept, but not drawn in full.
const MOST_SIGNS: usize = 4000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Tab {
    #[default]
    Home,
    Plots,
    Graph,
    Table,
    Data,
}

const TABS: [(Tab, &[LiveId]); 5] = [
    (Tab::Home, ids!(abacus_tab_home)),
    (Tab::Plots, ids!(abacus_tab_plots)),
    (Tab::Graph, ids!(abacus_tab_graph)),
    (Tab::Table, ids!(abacus_tab_table)),
    (Tab::Data, ids!(abacus_tab_data)),
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Screen {
    #[default]
    Tabs,
    /// The groups of functions, or one of them.
    Catalog(Option<usize>),
    Variables,
    /// The edges of the graph.
    Window,
    /// Where a table begins, and its step.
    Range,
    About,
    Fits,
}

/// The lines that can be typed, each with its own text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Target {
    Home,
    Plot,
    Data,
    Window,
    Range,
}

/// What the small buttons above a page do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Do {
    Angle,
    Decimal,
    Variables,
    Catalog,
    Clear,
    Stop,
    New,
    Delete,
    Finger(Finger),
    Marks,
    Closer,
    Further,
    Fit,
    Standard,
    Square,
    Window,
    Solid,
    Curve,
    Step(i8),
    Range,
    About,
    Fits,
    ClearPoints,
}

const BUTTONS: [[&[LiveId]; 5]; 2] = [
    [ids!(abacus_do_0), ids!(abacus_do_1), ids!(abacus_do_2), ids!(abacus_do_3), ids!(abacus_do_4)],
    [ids!(abacus_do_5), ids!(abacus_do_6), ids!(abacus_do_7), ids!(abacus_do_8), ids!(abacus_do_9)],
];

#[derive(Clone, Debug, PartialEq)]
enum State {
    Waiting,
    Answer(Answer),
    /// A function that was stored, with its text.
    Kept(Expr),
    Failed(String),
}

/// One calculation of the tape.
#[derive(Clone, Debug, PartialEq)]
struct Done {
    id: u64,
    typed: String,
    question: Expr,
    /// Decimals were asked for.
    near: bool,
    state: State,
    /// The name that the answer is stored under.
    store: Option<String>,
}

impl Done {
    fn write(&self) -> Option<Value> {
        let state = match &self.state {
            State::Answer(Answer { exact, near, decimal }) => {
                json!({"exact": exact.to_json(), "near": near.as_ref().map(Expr::to_json), "decimal": decimal})
            }
            State::Kept(body) => json!({"kept": body.to_json()}),
            State::Failed(error) => json!({"failed": error}),
            State::Waiting => return None,
        };
        Some(json!({"typed": self.typed, "question": self.question.to_json(), "by_near": self.near, "state": state}))
    }

    fn read(saved: &Value, id: u64) -> Option<Self> {
        let state = &saved["state"];
        let state = if let Some(error) = state["failed"].as_str() {
            State::Failed(error.to_string())
        } else if !state["kept"].is_null() {
            State::Kept(Expr::from_json(&state["kept"])?)
        } else {
            State::Answer(Answer::read(state)?)
        };
        let (typed, question) = (saved["typed"].as_str()?.to_string(), Expr::from_json(&saved["question"])?);
        Some(Self { id, typed, question, near: saved["by_near"] == true, state, store: None })
    }

    fn answer(&self) -> Option<&Expr> {
        match &self.state {
            State::Answer(answer) => Some(answer.main(self.near)),
            _ => None,
        }
    }

    fn item(&self) -> Item {
        let mut item = Item { question: Some(self.question.clone()), ..Item::default() };
        match &self.state {
            State::Waiting => item.below = "…".to_string(),
            State::Failed(error) => item.error.clone_from(error),
            State::Kept(body) => item.answer = Some(body.clone()),
            State::Answer(answer) => {
                let main = answer.main(self.near);
                let text = main.to_string();
                let length = text.chars().count();
                item.answer = Some(if length > MOST_SIGNS {
                    Expr::Text(shorten(&text, 200))
                } else {
                    tidy(main, DIGITS)
                });
                let near = answer.near.as_ref().filter(|near| *near != main);
                item.below = if length > MOST_SIGNS {
                    format!("{length} signs. Tap it to use all of it.")
                } else if let Some(near) = near {
                    format!("≈ {}", shorten(&tidy(near, DIGITS).to_string(), 160))
                } else if matches!(&self.question, Expr::Call(name, parts) if name == "store" && matches!(&parts[1], Expr::Name(name) if is_common(name))) {
                    format!("{} now has this value everywhere, until it is deleted under VARIABLES.", parts_name(&self.question))
                } else {
                    String::new()
                };
            }
        }
        item
    }
}

/// Names that formulas use for what is unknown.
fn is_common(name: &str) -> bool {
    matches!(name, "x" | "y" | "z" | "t" | "n" | "θ")
}

fn parts_name(question: &Expr) -> String {
    match question {
        Expr::Call(_, parts) => parts.last().map(Expr::to_string).unwrap_or_default(),
        _ => String::new(),
    }
}

/// Why something cannot be stored under a name.
fn refused_name(name: &str) -> Option<String> {
    let taken = matches!(name, "e" | "i" | "π" | "ans" | "∞" | "u") || catalog::find(name).is_some();
    taken.then(|| format!("{name} already means something else. Choose another name."))
}

#[derive(Clone, Debug, PartialEq)]
struct Plot {
    text: String,
    on: bool,
    /// The points of the data page.
    data: bool,
}

#[derive(Default)]
pub struct Abacus {
    service: Service,
    folder: PathBuf,
    loaded: bool,
    open: bool,
    /// Something has changed since it was written down.
    changed: bool,
    /// Why there is no algebra here.
    missing: String,

    graphing: bool,
    pocket: Pocket,

    tab: Tab,
    screen: Screen,
    page: Page,
    shifted: bool,
    note: String,
    sure: Option<(Do, Instant)>,
    lines: [Line; 5],

    angle: Angle,
    decimal: bool,
    memory: Memory,
    history: Vec<Done>,
    next_id: u64,
    waiting: Option<(u64, Instant)>,
    /// What a tap on a row of the variables means.
    names: Vec<(String, bool)>,

    plots: Vec<Plot>,
    plot_chosen: Option<usize>,
    /// Surfaces are shown and not curves, where there are both.
    solid: bool,
    window: Option<Window>,
    look: Look,
    finger: Finger,
    marks: bool,
    /// The plot that is traced, and the x, n or angle where.
    traced: Option<usize>,
    at: Option<f64>,
    area: Option<(f64, f64)>,
    readout: String,

    table_start: f64,
    table_step: f64,
    table_offset: i64,
    table_chosen: Option<i64>,

    points: Vec<(f64, f64)>,
    point_chosen: Option<usize>,
    data_offset: usize,
    fits: Vec<String>,
}

/// Shortens the decimal numbers of an answer to the digits that are shown.
fn tidy(expr: &Expr, digits: usize) -> Expr {
    let all = |parts: &[Expr]| parts.iter().map(|part| tidy(part, digits)).collect();
    match expr {
        Expr::Number(text) if text.contains(['.', 'E']) => {
            let (number, exponent) = text.split_once('E').unwrap_or((text, "0"));
            // Exponents like those of 5000! are beyond every f64, so they stay as they are.
            let far = exponent.parse::<i64>().is_ok_and(|exponent| exponent.abs() > 290);
            let shown = match number.parse::<f64>() {
                Ok(number) if far => format!("{}E{exponent}", eval::show(number, digits)),
                _ => text.parse().map_or_else(|_| text.clone(), |value| eval::show(value, digits)),
            };
            Expr::Number(shown.replace('−', "-"))
        }
        Expr::List(parts) => Expr::List(all(parts)),
        Expr::Call(name, parts) => Expr::Call(name.clone(), all(parts)),
        other => other.clone(),
    }
}

fn kind_name(kind: &Kind) -> String {
    match kind {
        Kind::Curve(_) => "Curve",
        Kind::Polar(_) => "Polar curve, r from θ",
        Kind::Path(..) => "Curve from t",
        Kind::Steps { .. } => "Sequence",
        Kind::Flow(_, begins) if begins.is_empty() => "Directions. Add y(0)=1 for a solution",
        Kind::Flow(..) => "Differential equation",
        Kind::Region { filled: true, .. } => "Region",
        Kind::Region { .. } => "Equation in x and y",
        Kind::Points(points) => return count(points.len(), "point"),
        Kind::Surface(_) => "Surface",
    }
    .to_string()
}

/// The point of a curve for an x, an n or an angle.
fn point_of(kind: &Kind, at: f64) -> Option<(f64, f64)> {
    let point = match kind {
        Kind::Curve(formula) => (at, formula.at(&[at])),
        Kind::Polar(formula) => {
            let r = formula.at(&[at]);
            (r * at.cos(), r * at.sin())
        }
        Kind::Path(x, y) => (x.at(&[at]), y.at(&[at])),
        Kind::Steps { formula, back, begin, first } => {
            let n = (at.round() as i64).max(*begin);
            *plot::steps(formula, *back, *begin, first, n).last()?
        }
        Kind::Points(points) => *points.get(at as usize)?,
        Kind::Flow(..) | Kind::Region { .. } | Kind::Surface(_) => return None,
    };
    Some(point)
}

fn can_be_traced(kind: &Kind) -> bool {
    !matches!(kind, Kind::Flow(..) | Kind::Region { .. } | Kind::Surface(_))
}

/// The x, n or angle whose point is closest to a finger.
fn nearest(kind: &Kind, window: Window, (x, y): (f64, f64)) -> f64 {
    let step = grid(window.wide(), 8.0) / 20.0;
    let far = |(px, py): (f64, f64)| {
        let far = ((px - x) / window.wide()).hypot((py - y) / window.high());
        if far.is_nan() { f64::INFINITY } else { far }
    };
    let best = |places: &mut dyn Iterator<Item = f64>| {
        places
            .map(|at| (at, point_of(kind, at).map_or(f64::INFINITY, far)))
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map_or(0.0, |(at, _)| at)
    };
    match kind {
        Kind::Curve(_) => (x / step).round() * step,
        Kind::Steps { begin, .. } => x.round().max(*begin as f64),
        Kind::Points(points) => best(&mut (0..points.len()).map(|place| place as f64)),
        _ => best(&mut (0..=720).map(|part| f64::from(part).to_radians())),
    }
}

/// Numbers with commas between them. Each can be a calculation.
fn numbers(text: &str, memory: &Memory, angle: Angle) -> Result<Vec<f64>, String> {
    let parts = match parse(&format!("{{{text}}}"), &|name: &str| memory.functions.contains_key(name))? {
        Expr::List(parts) => parts,
        _ => Vec::new(),
    };
    parts
        .iter()
        .map(|part| match Formula::new(part, &[], memory, angle)?.at(&[]) {
            value if value.is_finite() => Ok(value),
            _ => Err(format!("{part} has no value.")),
        })
        .collect()
}

/// Reads points: "1, 2", or several as "1, 2; 3, 4". A lone number is the next y.
fn read_points(text: &str, next: f64, memory: &Memory, angle: Angle) -> Result<Vec<(f64, f64)>, String> {
    let mut next = next;
    text.split(';')
        .map(|point| match numbers(point, memory, angle)?.as_slice() {
            [y] => {
                next += 1.0;
                Ok((next - 1.0, *y))
            }
            [x, y] => Ok((*x, *y)),
            _ => Err("A point is written as x, y. Several are written as 1, 2; 3, 4.".to_string()),
        })
        .collect()
}

fn with_widget<W: 'static + Widget, R>(ui: &WidgetRef, cx: &mut Cx, id: &[LiveId], work: impl FnOnce(&mut W, &mut Cx) -> R) -> Option<R> {
    ui.widget(cx, id).borrow_mut::<W>().map(|mut widget| work(&mut widget, cx))
}

impl Abacus {
    fn load(&mut self, data: &Path) {
        self.loaded = true;
        self.folder = data.join("abacus");
        let saved = std::fs::read_to_string(self.folder.join("abacus.json")).ok();
        let saved = saved.and_then(|text| serde_json::from_str(&text).ok()).unwrap_or(Value::Null);
        self.read(&saved);
    }

    fn read(&mut self, saved: &Value) {
        let number = |value: &Value| value.as_f64().filter(|value| value.is_finite());
        let pair = |value: &Value| Some((number(&value[0])?, number(&value[1])?));
        let all = |name: &str| saved[name].as_array().into_iter().flatten();
        self.graphing = saved["graphing"] == true;
        self.pocket = Pocket::read_saved(&saved["pocket"]);
        self.angle = if saved["degrees"] == true { Angle::Degree } else { Angle::Radian };
        self.decimal = saved["decimal"] == true;
        self.history = all("history").zip(1..).filter_map(|(done, id)| Done::read(done, id)).collect();
        self.next_id = self.history.len() as u64 + 1;
        for (name, value) in saved["values"].as_object().into_iter().flatten() {
            if let Some(value) = Expr::from_json(value) {
                self.memory.values.insert(name.clone(), value);
            }
        }
        for (name, function) in saved["functions"].as_object().into_iter().flatten() {
            let names = serde_json::from_value(function[0].clone()).ok();
            if let (Some(names), Some(body)) = (names, Expr::from_json(&function[1])) {
                self.memory.functions.insert(name.clone(), (names, body));
            }
        }
        self.plots = all("plots")
            .filter_map(|plot| Some(Plot { text: plot["text"].as_str()?.to_string(), on: plot["on"] == true, data: plot["data"] == true }))
            .collect();
        let window = pair(&saved["window"][0]).zip(pair(&saved["window"][1])).map(|(x, y)| Window { x, y });
        self.window = window.filter(Window::is_sound);
        if let Some(reach) = number(&saved["reach"]).filter(|reach| *reach > 0.0) {
            self.look.reach = reach;
        }
        self.marks = saved["marks"] != false;
        self.table_start = number(&saved["table"][0]).unwrap_or(0.0);
        self.table_step = number(&saved["table"][1]).filter(|step| *step != 0.0).unwrap_or(1.0);
        self.points = all("points").filter_map(pair).collect();
    }

    fn write(&self) -> Value {
        let values: serde_json::Map<_, _> = self.memory.values.iter().map(|(name, value)| (name.clone(), value.to_json())).collect();
        let functions = self.memory.functions.iter().map(|(name, (names, body))| (name.clone(), json!([names, body.to_json()])));
        let plots: Vec<_> = self.plots.iter().map(|plot| json!({"text": plot.text, "on": plot.on, "data": plot.data})).collect();
        json!({
            "graphing": self.graphing, "pocket": self.pocket.write(),
            "degrees": self.angle == Angle::Degree, "decimal": self.decimal,
            "history": self.history.iter().filter_map(Done::write).collect::<Vec<_>>(),
            "values": values, "functions": functions.collect::<serde_json::Map<_, _>>(),
            "plots": plots, "window": self.window.map(|window| [window.x, window.y]), "reach": self.look.reach,
            "marks": self.marks, "table": [self.table_start, self.table_step], "points": self.points,
        })
    }

    fn keep(&mut self) {
        if !std::mem::take(&mut self.changed) {
            return;
        }
        let path = self.folder.join("abacus.json");
        let temporary = self.folder.join("abacus.tmp");
        let written = std::fs::create_dir_all(&self.folder)
            .and_then(|()| std::fs::write(&temporary, self.write().to_string()))
            .and_then(|()| std::fs::rename(&temporary, &path));
        if let Err(error) = written {
            log!("mobile-os-shell: Abacus: {}: {error}", path.display());
            self.note = format!("This could not be saved: {error}");
        }
    }

    // Calculations

    fn keep_running(&mut self) {
        if self.graphing && self.missing.is_empty() {
            if let Err(error) = self.service.keep_running(HELPER, &[]) {
                log!("mobile-os-shell: {error}");
                self.missing = error;
            }
        }
    }

    fn parse(&self, text: &str) -> Result<Expr, String> {
        parse(text, &|name: &str| self.memory.functions.contains_key(name))
    }

    /// Puts a calculation on the tape. Returns why it cannot be read.
    fn submit(&mut self, typed: &str, near: bool) -> Result<(), String> {
        let question = self.parse(typed)?;
        if question.has("ans") && self.history.is_empty() {
            return Err("There is no answer yet.".to_string());
        }
        if self.history.len() >= MOST_HISTORY {
            self.history.drain(..MOST_HISTORY / 4);
        }
        let near = near || self.decimal;
        self.history.push(Done { id: self.next_id, typed: typed.to_string(), question, near, state: State::Waiting, store: None });
        self.next_id += 1;
        self.changed = true;
        self.work();
        Ok(())
    }

    /// Begins the next calculation that waits, one at a time: it may need the answer before.
    fn work(&mut self) {
        while self.waiting.is_none() {
            let Some(place) = self.history.iter().position(|done| done.state == State::Waiting) else {
                return;
            };
            match self.begin(place) {
                Ok(None) => self.waiting = Some((self.history[place].id, Instant::now())),
                Ok(Some(state)) => self.history[place].state = state,
                Err(error) => self.history[place].state = State::Failed(error),
            }
        }
    }

    /// Returns what came out, or nothing if the service has to find it.
    fn begin(&mut self, place: usize) -> Result<Option<State>, String> {
        let Done { id, question, .. } = self.history[place].clone();
        let mut expr = question;
        if expr.has("ans") {
            let before = self.history[..place].iter().rev().find_map(Done::answer);
            let answer = before.cloned().ok_or("There is no answer yet.")?;
            expr = expr.with_names(&[("ans".to_string(), answer)]);
        }
        if let Expr::Call(call, parts) = &expr {
            if let ("store", [value, target]) = (call.as_str(), parts.as_slice()) {
                let value = value.clone();
                match target {
                    Expr::Name(name) => {
                        if let Some(refused) = refused_name(name) {
                            return Err(refused);
                        }
                        self.history[place].store = Some(name.clone());
                    }
                    Expr::Call(name, names) => return self.keep_function(name, names, value).map(Some),
                    _ => return Err("This is not a name.".to_string()),
                }
                expr = value;
            }
        }
        if self.missing.is_empty() {
            self.keep_running();
            let asked = request(id, &expr, &self.memory, self.angle);
            self.service.ask(asked)?;
            return Ok(None);
        }
        let value = Formula::new(&expr, &[], &self.memory, self.angle).map_err(|error| format!("{error} {}", self.missing))?.at(&[]);
        if !value.is_finite() {
            return Err("There is no value.".to_string());
        }
        let exact = Expr::Number(show(value, 15).replace('−', "-"));
        let answer = Answer { exact, near: None, decimal: true };
        self.store_answer(place, &answer);
        Ok(Some(State::Answer(answer)))
    }

    fn keep_function(&mut self, name: &str, names: &[Expr], body: Expr) -> Result<State, String> {
        if let Some(refused) = refused_name(name) {
            return Err(refused);
        }
        let all: Option<Vec<String>> = names
            .iter()
            .map(|name| match name {
                Expr::Name(name) => Some(name.clone()),
                _ => None,
            })
            .collect();
        let names = all.filter(|names| !names.is_empty()).ok_or("A function is stored as x^2→f(x) or f(x):=x^2.")?;
        if body.has(name) {
            return Err(format!("{name} cannot be made of itself."));
        }
        self.memory.values.remove(name);
        self.memory.functions.insert(name.to_string(), (names, body.clone()));
        Ok(State::Kept(body))
    }

    fn store_answer(&mut self, place: usize, answer: &Answer) {
        if let Some(name) = self.history[place].store.take() {
            self.memory.functions.remove(&name);
            self.memory.values.insert(name, answer.main(self.history[place].near).clone());
        }
    }

    fn finish(&mut self, id: u64, result: Result<Answer, String>) {
        if self.waiting.is_some_and(|(waiting, _)| waiting == id) {
            self.waiting = None;
        }
        let Some(place) = self.history.iter().position(|done| done.id == id) else {
            return;
        };
        if let Ok(answer) = &result {
            self.store_answer(place, answer);
        }
        self.history[place].state = result.map_or_else(State::Failed, State::Answer);
        self.changed = true;
    }

    /// Returns true if something happened.
    fn follow_service(&mut self) -> bool {
        let (events, stopped) = self.service.events();
        for event in &events {
            let message = || event["message"].as_str().unwrap_or("This did not work.").to_string();
            let id = event["id"].as_u64().unwrap_or(0);
            match event["event"].as_str().unwrap_or_default() {
                "done" => self.finish(id, Answer::read(event).ok_or_else(|| "The answer cannot be read.".to_string())),
                "failed" => self.finish(id, Err(message())),
                "missing" => {
                    self.missing = message();
                    // Numbers can be worked out without it, so what waits is begun again.
                    self.waiting = None;
                }
                _ => {}
            }
        }
        if let Some((id, _)) = self.waiting.filter(|_| stopped) {
            self.finish(id, Err("The calculation has stopped.".to_string()));
        }
        if !events.is_empty() || stopped {
            self.work();
            return true;
        }
        false
    }

    fn is_slow(&self) -> bool {
        self.waiting.is_some_and(|(_, since)| since.elapsed() > LONG)
    }

    // Plots

    fn kinds(&self) -> Vec<(usize, Kind)> {
        let read = |(place, plot): (usize, &Plot)| Some((place, plot::read(&plot.text, &self.memory, self.angle).ok()?));
        self.plots.iter().enumerate().filter(|(_, plot)| plot.on).filter_map(read).collect()
    }

    fn kind(&self, place: usize) -> Option<Kind> {
        plot::read(&self.plots.get(place)?.text, &self.memory, self.angle).ok()
    }

    /// Whether the graph page shows surfaces, and whether it could show both.
    fn depth(&self) -> (bool, bool) {
        let kinds = self.kinds();
        let solid = kinds.iter().any(|(_, kind)| kind.is_surface());
        let flat = kinds.iter().any(|(_, kind)| !kind.is_surface());
        (solid && (self.solid || !flat), solid && flat)
    }

    /// Moves on to the next curve that can be traced, or keeps the one that is.
    fn choose_curve(&mut self, next: bool) {
        let area = self.finger == Finger::Area;
        let good: Vec<usize> = self
            .kinds()
            .into_iter()
            .filter(|(_, kind)| if area { matches!(kind, Kind::Curve(_)) } else { can_be_traced(kind) })
            .map(|(place, _)| place)
            .collect();
        let now = self.traced.and_then(|traced| good.iter().position(|place| *place == traced));
        let wanted = match now {
            Some(now) if next => (now + 1) % good.len(),
            Some(now) => now,
            None => 0,
        };
        let chosen = good.get(wanted).copied();
        if chosen != self.traced {
            let same = chosen.and_then(|place| self.kind(place)).is_some_and(|kind| matches!(kind, Kind::Curve(_)));
            self.at = self.at.filter(|_| same);
            self.traced = chosen;
        }
    }

    fn submit_plot(&mut self, text: &str) -> Result<(), String> {
        plot::read(text, &self.memory, self.angle)?;
        let plot = Plot { text: text.to_string(), on: true, data: false };
        match self.plot_chosen.take().filter(|chosen| *chosen < self.plots.len()) {
            Some(chosen) => self.plots[chosen] = plot,
            None if self.plots.len() >= MOST_PLOTS => return Err(format!("There is room for {MOST_PLOTS}. Delete one first.")),
            None => self.plots.push(plot),
        }
        self.solid = plot::read(text, &self.memory, self.angle).is_ok_and(|kind| kind.is_surface());
        Ok(())
    }

    fn data_text(&self) -> String {
        let points: Vec<_> = self.points.iter().map(|(x, y)| format!("({},{})", show(*x, 15), show(*y, 15))).collect();
        format!("{{{}}}", points.join(","))
    }

    /// The points have changed, so their plot does too.
    fn follow_points(&mut self) {
        let text = self.data_text();
        let empty = self.points.is_empty();
        self.plots.retain(|plot| !(plot.data && empty));
        if let Some(plot) = self.plots.iter_mut().find(|plot| plot.data) {
            plot.text = text;
        }
        self.changed = true;
    }

    fn submit_points(&mut self, text: &str) -> Result<(), String> {
        let next = self.points.last().map_or(1.0, |(x, _)| x + 1.0);
        let points = read_points(text, next, &self.memory, self.angle)?;
        if self.points.len() + points.len() > MOST_POINTS {
            return Err(format!("There is room for {MOST_POINTS} points."));
        }
        match self.point_chosen.take().filter(|chosen| *chosen < self.points.len()) {
            Some(chosen) => drop(self.points.splice(chosen..=chosen, points)),
            None => {
                self.points.extend(points);
                self.data_offset = self.points.len();
            }
        }
        self.follow_points();
        Ok(())
    }

    /// Draws a fitted curve with the points.
    fn plot_fit(&mut self, text: &str) {
        self.plots.retain(|plot| !plot.data);
        self.plots.truncate(MOST_PLOTS - 2);
        self.plots.push(Plot { text: self.data_text(), on: true, data: true });
        self.plots.push(Plot { text: text.to_string(), on: true, data: false });
        let points = Kind::Points(self.points.clone());
        self.window = Some(plot::fitted(&[&points], Window::default()));
        (self.solid, self.tab, self.screen) = (false, Tab::Graph, Screen::Tabs);
        self.forget_trace();
    }

    fn forget_trace(&mut self) {
        (self.at, self.area) = (None, None);
        self.readout.clear();
    }

    /// Writes what is at the traced point, and returns it with its colour.
    fn read_out(&mut self) -> Option<(f64, f64, [u8; 3])> {
        let (place, at) = (self.traced?, self.at?);
        let kind = self.kind(place)?;
        let (x, y) = point_of(&kind, at)?;
        let n = |value: f64| show(value, 8);
        let turn = show(if self.angle == Angle::Degree { at.to_degrees() } else { at }, 5);
        let values = match &kind {
            Kind::Curve(formula) => {
                let steep = slope(&mut |x| formula.at(&[x]), x, 1);
                format!("x = {}   y = {}   slope {}", n(x), n(y), show(steep, 6))
            }
            Kind::Polar(formula) => format!("θ = {turn}   r = {}   x = {}   y = {}", show(formula.at(&[at]), 5), show(x, 5), show(y, 5)),
            Kind::Path(..) => format!("t = {turn}   x = {}   y = {}", show(x, 6), show(y, 6)),
            Kind::Steps { .. } => format!("n = {}   u = {}", n(x), n(y)),
            _ => format!("x = {}   y = {}", n(x), n(y)),
        };
        self.readout = format!("{}\n{values}", self.plot_title(place));
        Some((x, y, color_of(place, false)))
    }

    fn plot_title(&self, place: usize) -> String {
        match self.plots.get(place) {
            Some(plot) if plot.data || plot.text.starts_with('{') => "Points".to_string(),
            Some(plot) => shorten(&plot.text, 44),
            None => String::new(),
        }
    }

    fn act_on_graph(&mut self, action: GraphAction) {
        let window = self.window.unwrap_or_default();
        match action {
            GraphAction::Moved => {}
            GraphAction::At(x, y) => {
                self.choose_curve(false);
                if let Some(kind) = self.traced.and_then(|place| self.kind(place)) {
                    self.at = Some(nearest(&kind, window, (x, y)));
                }
            }
            GraphAction::Between(from, to) => {
                self.choose_curve(false);
                let step = grid(window.wide(), 8.0) / 20.0;
                let (from, to) = ((from / step).round() * step, (to / step).round() * step);
                let Some((place, Kind::Curve(formula))) = self.traced.and_then(|place| Some((place, self.kind(place)?))) else {
                    self.readout = "There is no curve y from x to measure.".to_string();
                    return;
                };
                self.area = Some((from.min(to), from.max(to)));
                let value = plot::area(&formula, from.min(to), from.max(to));
                let value = if value.is_nan() { "undefined".to_string() } else { show(value, 8) };
                let (from, to) = (show(from.min(to), 6), show(from.max(to), 6));
                self.readout = format!("{}\nfrom {from} to {to}   area {value}", self.plot_title(place));
            }
            GraphAction::Tapped(mark) => {
                let (x, y) = (show(mark.x, 9), show(mark.y, 9));
                self.forget_trace();
                self.readout = format!("{}\n{}   x = {x}   y = {y}", self.plot_title(mark.curve), mark.name());
            }
        }
    }

    // What is typed

    fn target(&self) -> Option<Target> {
        match (self.graphing, self.screen, self.tab) {
            (false, ..) => None,
            (_, Screen::Window, _) => Some(Target::Window),
            (_, Screen::Range, _) => Some(Target::Range),
            (_, Screen::Tabs, Tab::Home) => Some(Target::Home),
            (_, Screen::Tabs, Tab::Plots) => Some(Target::Plot),
            (_, Screen::Tabs, Tab::Data) => Some(Target::Data),
            _ => None,
        }
    }

    /// The line that functions and names from a list go to.
    fn line_of_tab(&mut self) -> &mut Line {
        let target = match self.tab {
            Tab::Plots => Target::Plot,
            Tab::Data => Target::Data,
            _ => Target::Home,
        };
        &mut self.lines[target as usize]
    }

    fn enter(&mut self, near: bool) {
        let Some(target) = self.target() else {
            return;
        };
        let mut text = self.lines[target as usize].text().trim().to_string();
        if text.is_empty() {
            match (target, self.history.last()) {
                // Once more the same, as on every calculator.
                (Target::Home, Some(last)) => text.clone_from(&last.typed),
                _ => return,
            }
        }
        let (memory, angle) = (&self.memory, self.angle);
        let result = match target {
            Target::Home => self.submit(&text, near),
            Target::Plot => self.submit_plot(&text),
            Target::Data => self.submit_points(&text),
            Target::Range => match numbers(&text, memory, angle).as_deref() {
                Ok([start, step]) if *step != 0.0 => {
                    (self.table_start, self.table_step, self.table_offset) = (*start, *step, 0);
                    self.table_chosen = None;
                    Ok(())
                }
                Ok(_) => Err("This needs two numbers, the first x and the step.".to_string()),
                Err(error) => Err(error.clone()),
            },
            Target::Window => match numbers(&text, memory, angle).as_deref() {
                Ok([reach]) if self.depth().0 && *reach > 0.0 => {
                    self.look.reach = *reach;
                    Ok(())
                }
                Ok([a, b, c, d]) if !self.depth().0 && a < b && c < d => {
                    let window = Window { x: (*a, *b), y: (*c, *d) };
                    if window.is_sound() {
                        self.window = Some(window);
                        Ok(())
                    } else {
                        Err("These edges are too close together or too far away.".to_string())
                    }
                }
                Ok(_) if self.depth().0 => Err("This needs one number above 0.".to_string()),
                Ok(_) => Err("This needs left, right, bottom and top.".to_string()),
                Err(error) => Err(error.clone()),
            },
        };
        match result {
            Ok(()) => {
                self.note.clear();
                self.lines[target as usize].clear();
                if matches!(target, Target::Window | Target::Range) {
                    self.screen = Screen::Tabs;
                }
            }
            Err(error) => self.note = error,
        }
    }

    fn act(&mut self, act: Act) {
        self.changed = true;
        self.sure = None;
        if let Act::Pocket(key) = act {
            self.pocket.press(key);
            return;
        }
        let Some(target) = self.target() else {
            return;
        };
        let goes_on = target == Target::Home && !self.history.is_empty();
        let line = &mut self.lines[target as usize];
        if !matches!(act, Act::Page(_) | Act::Left | Act::Right | Act::Shift | Act::Enter | Act::Near) {
            self.note.clear();
        }
        match act {
            Act::Put(text) => {
                let one_letter = text.chars().count() == 1 && text.chars().all(char::is_alphabetic) && text != "θ";
                let upper = text.to_uppercase();
                let text = if std::mem::take(&mut self.shifted) && one_letter { &upper } else { text };
                if goes_on { line.put_after_answer(text) } else { line.put(text) }
            }
            Act::Back => line.back(),
            Act::Left => line.step(-1),
            Act::Right => line.step(1),
            Act::Clear => line.clear(),
            Act::Shift => self.shifted = !self.shifted,
            Act::Page(page) => (self.page, self.shifted) = (page, false),
            Act::Catalog => self.screen = Screen::Catalog(None),
            Act::Enter => self.enter(false),
            Act::Near => self.enter(true),
            Act::Pocket(_) => {}
        }
    }

    // The small buttons

    /// Which buttons a page has, what they say, and whether they are lit.
    fn buttons(&self) -> [Vec<(Do, String, bool)>; 2] {
        let plain = |what: Do, text: &str| (what, text.to_string(), false);
        let lit = |what: Do, text: &str, on: bool| (what, text.to_string(), on);
        if !self.graphing || self.screen != Screen::Tabs {
            return [Vec::new(), Vec::new()];
        }
        match self.tab {
            Tab::Home => {
                let line = &self.lines[Target::Home as usize];
                let last = if self.is_slow() {
                    lit(Do::Stop, "STOP", true)
                } else {
                    plain(Do::Clear, if line.is_empty() { "CLEAR TAPE" } else { "CLEAR" })
                };
                let angle = if self.angle == Angle::Degree { "DEGREES" } else { "RADIANS" };
                let row = vec![
                    plain(Do::Angle, angle),
                    plain(Do::Decimal, if self.decimal { "DECIMAL" } else { "EXACT" }),
                    plain(Do::Variables, "VARIABLES"),
                    plain(Do::Catalog, "CATALOG"),
                    last,
                ];
                [row, Vec::new()]
            }
            Tab::Plots => {
                let mut row = vec![plain(Do::Variables, "VARIABLES"), plain(Do::Catalog, "CATALOG")];
                if self.plot_chosen.is_some() {
                    row.extend([plain(Do::New, "NEW"), plain(Do::Delete, "DELETE")]);
                }
                [row, Vec::new()]
            }
            Tab::Graph => {
                let (solid, both) = self.depth();
                let mut first = Vec::new();
                let mut second = vec![plain(Do::Further, "ZOOM −"), plain(Do::Closer, "ZOOM +")];
                if solid {
                    second.extend([plain(Do::Standard, "RESET"), plain(Do::Window, "WINDOW")]);
                } else {
                    let finger = |finger: Finger, text: &str| lit(Do::Finger(finger), text, self.finger == finger);
                    first.extend([finger(Finger::Move, "MOVE"), finger(Finger::Trace, "TRACE"), finger(Finger::Area, "AREA")]);
                    match self.finger {
                        Finger::Move => {
                            first.push(lit(Do::Marks, "POINTS", self.marks));
                            second.extend([plain(Do::Fit, "FIT"), plain(Do::Standard, "STANDARD"), plain(Do::Window, "WINDOW")]);
                        }
                        Finger::Trace => {
                            first.push(plain(Do::Curve, "NEXT CURVE"));
                            second = vec![plain(Do::Step(-1), "LEFT"), plain(Do::Step(1), "RIGHT")];
                        }
                        Finger::Area => {
                            first.push(plain(Do::Curve, "NEXT CURVE"));
                        }
                    }
                }
                if both && (solid || self.finger == Finger::Move) {
                    first.push(plain(Do::Solid, if solid { "CURVES" } else { "SURFACES" }));
                }
                if !solid && self.finger == Finger::Move && !both {
                    first.push(plain(Do::Square, "SQUARE"));
                }
                [first, second]
            }
            Tab::Table => {
                let text = format!("FROM {}   STEP {}", show(self.table_start, 6), show(self.table_step, 6));
                [vec![plain(Do::Range, &text)], Vec::new()]
            }
            Tab::Data => {
                let mut row = vec![plain(Do::About, "STATISTICS"), plain(Do::Fits, "FIT A CURVE")];
                if self.point_chosen.is_some() {
                    row.extend([plain(Do::New, "NEW"), plain(Do::Delete, "DELETE")]);
                } else if !self.points.is_empty() {
                    row.push(plain(Do::ClearPoints, "CLEAR ALL"));
                }
                [row, Vec::new()]
            }
        }
    }

    /// Whether this was the second of two taps. The first one only asks.
    fn is_sure(&mut self, what: Do, question: &str) -> bool {
        let sure = self.sure.take().is_some_and(|(asked, since)| asked == what && since.elapsed() < SURE_FOR);
        if sure {
            self.note.clear();
        } else {
            self.sure = Some((what, Instant::now()));
            self.note = question.to_string();
        }
        sure
    }

    fn press(&mut self, cx: &mut Cx, ui: &WidgetRef, what: Do) {
        self.changed = true;
        if self.sure.is_some_and(|(asked, _)| asked != what) {
            self.sure = None;
            self.note.clear();
        }
        let window = self.window.unwrap_or_default();
        let middle = ((window.x.0 + window.x.1) / 2.0, (window.y.0 + window.y.1) / 2.0);
        let solid = self.depth().0;
        match what {
            Do::Angle => self.angle = if self.angle == Angle::Degree { Angle::Radian } else { Angle::Degree },
            Do::Decimal => self.decimal = !self.decimal,
            Do::Variables => self.screen = Screen::Variables,
            Do::Catalog => self.screen = Screen::Catalog(None),
            Do::Clear => {
                let line = &mut self.lines[Target::Home as usize];
                if !line.is_empty() {
                    line.clear();
                    self.note.clear();
                } else if !self.history.is_empty() && self.is_sure(what, "Tap again to clear the tape. Variables stay.") {
                    self.history.retain(|done| done.state == State::Waiting);
                }
            }
            Do::Stop => {
                for done in self.history.iter_mut().filter(|done| done.state == State::Waiting) {
                    if self.waiting.is_none_or(|(id, _)| id != done.id) {
                        done.state = State::Failed("Stopped.".to_string());
                    }
                }
                if let Err(error) = self.service.ask(json!({"do": "stop"})) {
                    self.note = error;
                }
            }
            Do::New | Do::Delete => {
                if self.tab == Tab::Plots {
                    if let Some(chosen) = self.plot_chosen.take().filter(|chosen| what == Do::Delete && *chosen < self.plots.len()) {
                        self.plots.remove(chosen);
                        self.traced = None;
                    }
                    self.lines[Target::Plot as usize].clear();
                } else {
                    if let Some(chosen) = self.point_chosen.take().filter(|chosen| what == Do::Delete && *chosen < self.points.len()) {
                        self.points.remove(chosen);
                        self.follow_points();
                    }
                    self.lines[Target::Data as usize].clear();
                }
                self.note.clear();
            }
            Do::Finger(finger) => {
                self.finger = finger;
                self.forget_trace();
                self.choose_curve(false);
                if finger == Finger::Trace {
                    self.at = self.traced.and_then(|place| self.kind(place)).map(|kind| nearest(&kind, window, middle));
                } else if finger == Finger::Area {
                    self.readout = "Draw from one x to another to measure the area below the curve.".to_string();
                }
            }
            Do::Marks => self.marks = !self.marks,
            Do::Closer | Do::Further => {
                let by = if what == Do::Closer { 0.5 } else { 2.0 };
                if solid {
                    self.look.reach = (self.look.reach * by).clamp(1e-6, 1e6);
                } else {
                    self.window = Some(window.zoomed(by, middle)).filter(Window::is_sound).or(self.window);
                }
            }
            Do::Fit => {
                let kinds = self.kinds();
                self.window = Some(plot::fitted(&kinds.iter().map(|(_, kind)| kind).collect::<Vec<_>>(), window));
            }
            Do::Standard if solid => self.look = Look::default(),
            Do::Standard => {
                self.window = Some(Window::default());
                with_widget(ui, cx, ids!(abacus_graph), |graph: &mut AbacusGraph, cx| {
                    graph.set_window(cx, Window::default());
                    graph.make_square(cx);
                });
            }
            Do::Square => {
                with_widget(ui, cx, ids!(abacus_graph), |graph: &mut AbacusGraph, cx| graph.make_square(cx));
            }
            Do::Window => {
                let n = |value: f64| show(value, 5);
                let text = if solid {
                    n(self.look.reach)
                } else {
                    format!("{}, {}, {}, {}", n(window.x.0), n(window.x.1), n(window.y.0), n(window.y.1))
                };
                self.lines[Target::Window as usize] = Line::new(&text);
                (self.screen, self.page) = (Screen::Window, Page::Numbers);
            }
            Do::Solid => self.solid = !solid,
            Do::Curve => {
                self.choose_curve(true);
                self.area = None;
                if self.finger == Finger::Trace && self.at.is_none() {
                    self.at = self.traced.and_then(|place| self.kind(place)).map(|kind| nearest(&kind, window, middle));
                }
                if self.finger == Finger::Area {
                    self.readout = self.traced.map_or_else(|| "There is no curve y from x to measure.".to_string(), |place| self.plot_title(place));
                }
            }
            Do::Step(way) => {
                if let (Some(at), Some(kind)) = (self.at, self.traced.and_then(|place| self.kind(place))) {
                    let way = f64::from(way);
                    self.at = Some(match &kind {
                        Kind::Curve(_) => {
                            let step = grid(window.wide(), 8.0) / 20.0;
                            ((at / step).round() + way) * step
                        }
                        Kind::Steps { begin, .. } => (at + way).max(*begin as f64),
                        Kind::Points(points) => (at + way).clamp(0.0, points.len().saturating_sub(1) as f64),
                        _ => at + way * 1f64.to_radians(),
                    });
                }
            }
            Do::Range => {
                let text = format!("{}, {}", show(self.table_start, 10), show(self.table_step, 10));
                self.lines[Target::Range as usize] = Line::new(&text);
                (self.screen, self.page) = (Screen::Range, Page::Numbers);
            }
            Do::About | Do::Fits if self.points.is_empty() => self.note = "Enter some points first, as x, y.".to_string(),
            Do::About => self.screen = Screen::About,
            Do::Fits => self.screen = Screen::Fits,
            Do::ClearPoints => {
                if self.is_sure(what, &format!("Tap again to delete {}.", count(self.points.len(), "point"))) {
                    self.points.clear();
                    self.data_offset = 0;
                    self.follow_points();
                }
            }
        }
    }

    // Lists

    fn rows(&mut self) -> Vec<Row> {
        let row = |title: String, detail: String, side: &str| Row { title, detail, side: side.to_string(), style: Style::Plain };
        match self.screen {
            Screen::Catalog(None) => GROUPS
                .iter()
                .map(|(name, entries)| {
                    let names: Vec<_> = entries.iter().map(|entry| entry.name).collect();
                    row(name.to_string(), names.join("  "), "")
                })
                .collect(),
            Screen::Catalog(Some(group)) => {
                GROUPS[group].1.iter().map(|entry| row(format!("{}({})", entry.name, entry.parts), entry.help.to_string(), "")).collect()
            }
            Screen::Variables => {
                let values = self.memory.values.iter().map(|(name, value)| {
                    let text = shorten(&tidy(value, DIGITS).to_string(), 60);
                    ((name.clone(), false), row(format!("{name} = {text}"), "Value".to_string(), "DELETE"))
                });
                let functions = self.memory.functions.iter().map(|(name, (names, body))| {
                    let text = shorten(&tidy(body, DIGITS).to_string(), 60);
                    ((name.clone(), true), row(format!("{name}({}) = {text}", names.join(", ")), "Function".to_string(), "DELETE"))
                });
                let (names, rows) = values.chain(functions).unzip();
                self.names = names;
                rows
            }
            Screen::About => {
                let mut rows = Vec::new();
                let columns: [(&str, Vec<f64>); 2] =
                    [("x", self.points.iter().map(|point| point.0).collect()), ("y", self.points.iter().map(|point| point.1).collect())];
                if self.points.len() > 1 {
                    rows.push(row("Correlation".to_string(), "Of x and y, from −1 to 1".to_string(), &show(stats::correlation(&self.points), 6)));
                }
                for (name, values) in columns.iter().rev() {
                    for (what, value) in stats::about(values) {
                        rows.push(row(what.to_string(), format!("Of {name}"), &show(value, 7)));
                    }
                }
                rows
            }
            Screen::Fits => {
                self.fits.clear();
                let mut rows = Vec::new();
                for (kind, name) in stats::FITS {
                    let (detail, side, text) = match stats::fit(kind, &self.points) {
                        Ok(fitted) => (format!("y = {}", fitted.text), format!("R² {}", show(fitted.quality, 4)), fitted.text),
                        Err(error) => (error, String::new(), String::new()),
                    };
                    rows.push(row(name.to_string(), detail, &side));
                    self.fits.push(text);
                }
                rows
            }
            Screen::Tabs | Screen::Window | Screen::Range => Vec::new(),
        }
    }

    fn tap_row(&mut self, at: usize, side: bool) {
        self.changed = true;
        match self.screen {
            Screen::Catalog(None) => self.screen = Screen::Catalog(Some(at.min(GROUPS.len() - 1))),
            Screen::Catalog(Some(group)) => {
                if let Some(entry) = GROUPS[group].1.get(at) {
                    self.line_of_tab().put(&format!("{}({}", entry.name, if entry.parts.is_empty() { ")" } else { "" }));
                    self.screen = Screen::Tabs;
                }
            }
            Screen::Variables => {
                let Some((name, is_function)) = self.names.get(at).cloned() else {
                    return;
                };
                if !side {
                    self.line_of_tab().put(&format!("{name}{}", if is_function { "(" } else { "" }));
                    self.screen = Screen::Tabs;
                } else if is_function {
                    self.memory.functions.remove(&name);
                } else {
                    self.memory.values.remove(&name);
                }
            }
            Screen::Fits => {
                if let Some(text) = self.fits.get(at).filter(|text| !text.is_empty()).cloned() {
                    self.plot_fit(&text);
                }
            }
            Screen::Tabs | Screen::Window | Screen::Range | Screen::About => {}
        }
    }

    fn tap_tape(&mut self, TapeTap { item, right }: TapeTap) {
        self.changed = true;
        self.note.clear();
        if !self.graphing {
            if let Some((_, value)) = self.pocket.tape.get(item).cloned() {
                self.pocket.take(value);
            }
        } else if self.tab == Tab::Home {
            let Some(done) = self.history.get(item) else {
                return;
            };
            let (answer, typed) = (done.answer().cloned(), done.typed.clone());
            let line = &mut self.lines[Target::Home as usize];
            match answer.filter(|_| right) {
                Some(answer) => {
                    let joined = matches!(&answer, Expr::Call(name, _) if sign_of(name).is_some() || name == "neg");
                    let text = answer.to_string();
                    line.put(&if joined && !line.is_empty() { format!("({text})") } else { text });
                }
                None => line.put(&typed),
            }
        } else if let Some(plot) = self.plots.get_mut(item) {
            if right {
                plot.on = !plot.on;
                self.traced = None;
                self.forget_trace();
            } else if plot.data {
                self.tab = Tab::Data;
            } else {
                self.lines[Target::Plot as usize] = Line::new(&plot.text);
                self.plot_chosen = Some(item);
            }
        }
    }

    // What is on screen

    pub fn open(&mut self, cx: &mut Cx, ui: &WidgetRef, data: &Path) {
        if !self.loaded {
            self.load(data);
        }
        self.open = true;
        self.sure = None;
        // It may have been installed since.
        self.missing.clear();
        self.keep_running();
        self.show(cx, ui, Place::Keep);
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    /// The shell shows something else. A calculation that runs goes on.
    pub fn leave(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        self.open = false;
        self.sure = None;
        self.keep();
        with_widget(ui, cx, ids!(abacus_graph), |graph: &mut AbacusGraph, cx| graph.rest(cx));
        self.rest();
    }

    /// Ends the service, which has a good deal of memory, when it has nothing to do.
    fn rest(&mut self) {
        if !self.open && self.waiting.is_none() {
            self.service.stop();
        }
    }

    /// Goes back one page. Returns false if there was none to leave.
    pub fn back(&mut self, cx: &mut Cx, ui: &WidgetRef) -> bool {
        self.screen = match self.screen {
            _ if !self.graphing => return false,
            Screen::Tabs => return false,
            Screen::Catalog(Some(_)) => Screen::Catalog(None),
            _ => Screen::Tabs,
        };
        self.note.clear();
        self.show(cx, ui, Place::Top);
        true
    }

    pub fn poll(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        if !self.loaded {
            return;
        }
        if self.follow_service() {
            if self.open {
                self.show(cx, ui, Place::Keep);
            } else {
                self.keep();
                self.rest();
            }
        }
        if self.open && self.graphing {
            let shown = self.screen == Screen::Tabs && self.tab == Tab::Graph;
            let pinched = with_widget(ui, cx, ids!(abacus_graph), |graph: &mut AbacusGraph, cx| {
                graph.take_picture(cx);
                if !shown {
                    graph.forget_fingers();
                }
                (shown && graph.follow_fingers(cx)).then_some((graph.window, graph.look))
            });
            if let Some((window, look)) = pinched.flatten() {
                (self.window, self.look, self.changed) = (Some(window), look, true);
            }
        }
    }

    /// Once a second.
    pub fn tick(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        if !self.open {
            return;
        }
        self.keep_running();
        self.keep();
        if self.sure.is_some_and(|(_, since)| since.elapsed() >= SURE_FOR) {
            self.sure = None;
            self.note.clear();
            self.show(cx, ui, Place::Keep);
        } else if self.is_slow() {
            self.show(cx, ui, Place::Keep);
        }
    }

    pub fn handle_actions(&mut self, cx: &mut Cx, ui: &WidgetRef, actions: &Actions) {
        let clicked = |cx: &mut Cx, id: &[LiveId]| ui.button(cx, id).clicked(actions);
        let mut place = Place::Keep;
        if clicked(cx, ids!(abacus_mode)) {
            self.graphing = !self.graphing;
            self.changed = true;
            self.note.clear();
            self.keep_running();
        } else if clicked(cx, ids!(abacus_back)) {
            self.back(cx, ui);
            return;
        } else if let Some((tab, _)) = TABS.into_iter().find(|(_, id)| clicked(cx, id)) {
            if tab != self.tab {
                self.note.clear();
                self.sure = None;
            }
            (self.tab, self.screen) = (tab, Screen::Tabs);
        } else {
            let buttons = self.buttons();
            let pressed = buttons.iter().zip(BUTTONS).flat_map(|(row, ids)| row.iter().zip(ids)).find(|(_, id)| clicked(cx, id));
            let Some(((what, ..), _)) = pressed else {
                return;
            };
            let (what, before) = (*what, self.screen);
            self.press(cx, ui, what);
            if self.screen != before {
                place = Place::Top;
            }
        }
        self.show(cx, ui, place);
    }

    pub fn handle_event(&mut self, cx: &mut Cx, ui: &WidgetRef, event: &Event) {
        let keys = !self.graphing || self.target().is_some();
        if keys {
            let held = with_widget(ui, cx, ids!(abacus_keys), |keys: &mut AbacusKeys, cx| keys.pass_time(cx, event)).flatten();
            if let Some(act) = held {
                self.act(act);
                self.show(cx, ui, Place::Keep);
            }
        }
        let Some(pointer) = pointer(event) else {
            return;
        };
        let (before, mut changed) = (self.screen, false);
        let tabs = self.screen == Screen::Tabs;
        let tapped = ui.widget(cx, ids!(abacus_list)).borrow_mut::<SlateList>().and_then(|mut list| list.take_tap_at());
        if let Some((row, side)) = tapped.filter(|_| self.graphing && !tabs) {
            self.tap_row(row, side);
            changed = true;
        }
        if !self.graphing || tabs && matches!(self.tab, Tab::Home | Tab::Plots) {
            if let Some(tap) = with_widget(ui, cx, ids!(abacus_tape), |tape: &mut AbacusTape, cx| tape.follow(cx, pointer)).flatten() {
                self.tap_tape(tap);
                changed = true;
            }
        }
        if self.graphing && tabs && self.tab == Tab::Graph {
            let done = with_widget(ui, cx, ids!(abacus_graph), |graph: &mut AbacusGraph, cx| {
                graph.follow(cx, pointer).map(|action| (action, graph.window, graph.look))
            });
            if let Some((action, window, look)) = done.flatten() {
                (self.window, self.look) = (Some(window), look);
                self.changed = true;
                self.act_on_graph(action);
                changed = action != GraphAction::Moved;
            }
        }
        if self.graphing && tabs && matches!(self.tab, Tab::Table | Tab::Data) {
            let done = with_widget(ui, cx, ids!(abacus_table), |table: &mut AbacusTable, cx| table.follow(cx, pointer).map(|action| (action, table.seen(cx))));
            if let Some((action, seen)) = done.flatten() {
                self.act_on_table(action, seen);
                changed = true;
            }
        }
        if keys {
            if let Some(place) = with_widget(ui, cx, ids!(abacus_entry), |entry: &mut AbacusEntry, cx| entry.follow(cx, pointer)).flatten() {
                if let Some(target) = self.target() {
                    self.lines[target as usize].go_to(place);
                    changed = true;
                }
            }
            if let Some(act) = with_widget(ui, cx, ids!(abacus_keys), |keys: &mut AbacusKeys, cx| keys.follow(cx, pointer)).flatten() {
                self.act(act);
                changed = true;
            }
        }
        if changed {
            self.show(cx, ui, if before == self.screen { Place::Keep } else { Place::Top });
        }
    }

    fn act_on_table(&mut self, action: TableAction, seen: usize) {
        match (self.tab, action) {
            (Tab::Table, TableAction::Row(row)) => {
                let row = self.table_offset + row as i64;
                self.table_chosen = if self.table_chosen == Some(row) { None } else { Some(row) };
            }
            (Tab::Table, TableAction::Pulled(rows)) => self.table_offset += rows,
            (_, TableAction::Row(row)) => {
                let first = self.first_point(seen);
                if let Some((x, y)) = self.points.get(first + row) {
                    self.lines[Target::Data as usize] = Line::new(&format!("{}, {}", show(*x, 15), show(*y, 15)));
                    self.point_chosen = Some(first + row);
                }
            }
            (_, TableAction::Pulled(rows)) => {
                let first = self.first_point(seen);
                self.data_offset = first.saturating_add_signed(rows as isize);
            }
        }
    }

    /// The first point that the data page shows.
    fn first_point(&self, seen: usize) -> usize {
        self.data_offset.min(self.points.len().saturating_sub(seen.saturating_sub(1).max(1)))
    }

    fn table(&self) -> Sheet {
        let kinds: Vec<_> = self.kinds().into_iter().filter(|(_, kind)| matches!(kind, Kind::Curve(_) | Kind::Steps { .. })).take(MOST_COLUMNS).collect();
        if kinds.is_empty() {
            return Sheet::default();
        }
        let mut heads = vec![("x".to_string(), None)];
        heads.extend(kinds.iter().map(|(place, _)| (self.plots[*place].text.clone(), Some(color_of(*place, false)))));
        let digits = if kinds.len() > 2 { 6 } else { 8 };
        let rows = (self.table_offset..self.table_offset + TABLE_ROWS)
            .map(|row| {
                let x = self.table_start + row as f64 * self.table_step;
                let mut values = vec![show(x, 8)];
                values.extend(kinds.iter().map(|(_, kind)| self.table_value(kind, x).map_or("–".to_string(), |y| show(y, digits))));
                values
            })
            .collect();
        let marked = self.table_chosen.and_then(|chosen| usize::try_from(chosen - self.table_offset).ok());
        Sheet { heads, rows, marked }
    }

    fn table_value(&self, kind: &Kind, x: f64) -> Option<f64> {
        match kind {
            // A sequence has values for its whole numbers only.
            Kind::Steps { begin, .. } if x.fract() != 0.0 || x < *begin as f64 || x > 5000.0 => None,
            kind => point_of(kind, x).map(|(_, y)| y),
        }
    }

    fn table_readout(&self) -> String {
        let Some(row) = self.table_chosen else {
            return "Pull the table up or down. Tap a row for all its digits.".to_string();
        };
        let x = self.table_start + row as f64 * self.table_step;
        let mut text = format!("x = {}", show(x, 14));
        for (_, kind) in self.kinds().iter().filter(|(_, kind)| matches!(kind, Kind::Curve(_) | Kind::Steps { .. })).take(MOST_COLUMNS) {
            if let Some(y) = self.table_value(kind, x) {
                text.push_str(&format!("   {}", show(y, 14)));
            }
        }
        text
    }

    fn data(&self, seen: usize) -> Sheet {
        let first = self.first_point(seen);
        let rows = self.points.iter().enumerate().skip(first).take(TABLE_ROWS as usize);
        Sheet {
            heads: ["NUMBER", "X", "Y"].map(|head| (head.to_string(), None)).to_vec(),
            rows: rows.map(|(place, (x, y))| vec![(place + 1).to_string(), show(*x, 9), show(*y, 9)]).collect(),
            marked: self.point_chosen.and_then(|chosen| chosen.checked_sub(first)),
        }
    }

    fn items(&self) -> Vec<Item> {
        if !self.graphing {
            let number = |value: f64| Expr::Text(pocket::grouped(&show(value, pocket::DIGITS)));
            return self.pocket.tape.iter().map(|(line, value)| Item { plain: line.clone(), answer: Some(number(*value)), ..Item::default() }).collect();
        }
        if self.tab == Tab::Home {
            return self.history.iter().map(Done::item).collect();
        }
        let known = |name: &str| self.memory.functions.contains_key(name);
        self.plots
            .iter()
            .enumerate()
            .map(|(place, plot)| {
                let kind = plot::read(&plot.text, &self.memory, self.angle);
                let points = matches!(kind, Ok(Kind::Points(_)));
                let (below, error) = match &kind {
                    Ok(_) if plot.data => (String::new(), String::new()),
                    Ok(kind) => (kind_name(kind), String::new()),
                    Err(error) => (String::new(), error.clone()),
                };
                Item {
                    question: parse(&plot.text, &known).ok().filter(|_| !points && kind.is_ok()),
                    plain: match &kind {
                        Ok(kind) if plot.data => format!("{} of DATA", kind_name(kind)),
                        _ => shorten(&plot.text, 60),
                    },
                    answer: None,
                    below,
                    error,
                    color: Some(color_of(place, false)),
                    marked: self.plot_chosen == Some(place),
                    pale: !plot.on,
                }
            })
            .collect()
    }

    fn hint(&self, target: Target) -> String {
        let line = &self.lines[target as usize];
        if let Some(entry) = line.function() {
            return format!("{}({}): {}", entry.name, entry.parts, entry.help);
        }
        match target {
            Target::Home if !self.missing.is_empty() => format!("Only numbers can be worked out. {}", self.missing),
            Target::Window if self.depth().0 => "How far x and y go to each side of 0".to_string(),
            Target::Window => "Left, right, bottom, top".to_string(),
            Target::Range => "First x, step".to_string(),
            Target::Plot if line.is_empty() && self.plots.is_empty() => {
                "x^2   ·   r=1+cos(θ)   ·   (cos(t), sin(t))   ·   x^2+y^2=9   ·   x*y".to_string()
            }
            _ => String::new(),
        }
    }

    pub fn show(&mut self, cx: &mut Cx, ui: &WidgetRef, place: Place) {
        let (graphing, tabs) = (self.graphing, self.screen == Screen::Tabs);
        let target = self.target();
        ui.button(cx, ids!(abacus_mode)).set_text(cx, if graphing { "POCKET" } else { "GRAPHING" });
        ui.widget(cx, ids!(abacus_tabs)).set_visible(cx, graphing && tabs);
        for (tab, id) in TABS {
            choose_tab(cx, ui, id, tab == self.tab);
        }
        let back = match self.screen {
            Screen::Tabs => "",
            Screen::Catalog(None) => "CATALOG",
            Screen::Catalog(Some(group)) => GROUPS[group].0,
            Screen::Variables => "VARIABLES",
            Screen::Window => "WINDOW",
            Screen::Range => "TABLE",
            Screen::About => "STATISTICS",
            Screen::Fits => "FIT A CURVE",
        };
        ui.button(cx, ids!(abacus_back)).set_text(cx, &format!("←  {back}"));
        ui.widget(cx, ids!(abacus_back)).set_visible(cx, graphing && !tabs);
        show_note(cx, ui, ids!(abacus_note), if graphing { &self.note } else { "" });

        for ((buttons, ids), row) in self.buttons().iter().zip(BUTTONS).zip([ids!(abacus_first), ids!(abacus_second)]) {
            ui.widget(cx, row).set_visible(cx, !buttons.is_empty());
            for (place, id) in ids.into_iter().enumerate() {
                let button = buttons.get(place);
                ui.widget(cx, id).set_visible(cx, button.is_some());
                if let Some((_, text, lit)) = button {
                    ui.button(cx, id).set_text(cx, text);
                    choose_tab(cx, ui, id, *lit);
                }
            }
        }

        let tape = !graphing || tabs && matches!(self.tab, Tab::Home | Tab::Plots);
        ui.widget(cx, ids!(abacus_tape_box)).set_visible(cx, tape);
        if tape {
            let (items, from_bottom) = (self.items(), !graphing || self.tab == Tab::Home);
            with_widget(ui, cx, ids!(abacus_tape), |tape: &mut AbacusTape, cx| tape.show(cx, items, from_bottom));
        }

        let graph = graphing && tabs && self.tab == Tab::Graph;
        let mut readout = String::new();
        ui.widget(cx, ids!(abacus_graph_box)).set_visible(cx, graph);
        if graph {
            self.show_graph(cx, ui);
            if !self.depth().0 {
                readout.clone_from(&self.readout);
            }
            if self.kinds().is_empty() {
                readout = "There is nothing to draw. Write something such as x^2 under Y=.".to_string();
            }
        }

        let table = graphing && tabs && matches!(self.tab, Tab::Table | Tab::Data);
        ui.widget(cx, ids!(abacus_table_box)).set_visible(cx, table);
        if table {
            let values = self.tab == Tab::Table;
            with_widget(ui, cx, ids!(abacus_table), |table: &mut AbacusTable, cx| {
                let sheet = if values { self.table() } else { self.data(table.seen(cx)) };
                if values {
                    readout = if sheet.heads.is_empty() {
                        "A table needs a curve such as x^2 or a sequence under Y=.".to_string()
                    } else {
                        self.table_readout()
                    };
                }
                table.show(cx, sheet);
            });
        }
        ui.widget(cx, ids!(abacus_readout)).set_visible(cx, graph || table && self.tab == Tab::Table);
        ui.label(cx, ids!(abacus_readout_text)).set_text(cx, &readout);

        let listed = graphing && matches!(self.screen, Screen::Catalog(_) | Screen::Variables | Screen::About | Screen::Fits);
        ui.widget(cx, ids!(abacus_list)).set_visible(cx, listed);
        let rows = if listed { self.rows() } else { Vec::new() };
        let empty = self.screen == Screen::Variables && rows.is_empty();
        ui.widget(cx, ids!(abacus_empty)).set_visible(cx, graphing && (empty || matches!(self.screen, Screen::Window | Screen::Range)));
        ui.label(cx, ids!(abacus_empty_text)).set_text(cx, if empty { "Nothing is stored. 3→a stores a value, and x^2→f(x) a function." } else { "" });
        if let Some(mut list) = ui.widget(cx, ids!(abacus_list)).borrow_mut::<SlateList>() {
            list.set_rows(cx, rows, place);
        }

        ui.widget(cx, ids!(abacus_shown)).set_visible(cx, !graphing);
        ui.label(cx, ids!(abacus_running)).set_text(cx, &shorten_front(self.pocket.line(), 46));
        ui.label(cx, ids!(abacus_display)).set_text(cx, &self.pocket.display());
        ui.widget(cx, ids!(abacus_memory)).set_visible(cx, self.pocket.has_memory());

        ui.widget(cx, ids!(abacus_entry_box)).set_visible(cx, target.is_some());
        if let Some(target) = target {
            let line = &self.lines[target as usize];
            let (text, cursor) = (line.text(), line.cursor());
            let empty = match target {
                Target::Home => "Such as solve(x^2=2,x)",
                Target::Plot => "Something to draw",
                Target::Data => "x, y",
                Target::Window | Target::Range => "",
            };
            with_widget(ui, cx, ids!(abacus_entry), |entry: &mut AbacusEntry, cx| entry.show(cx, &text, cursor, empty));
            ui.label(cx, ids!(abacus_hint)).set_text(cx, &self.hint(target));
        }
        let keys = !graphing || target.is_some();
        ui.widget(cx, ids!(abacus_keys_box)).set_visible(cx, keys);
        if keys {
            let (rows, open, high) = if graphing { (of_page(self.page), Some(Act::Page(self.page)), 330.0) } else { (POCKET, None, 440.0) };
            let enter = match target {
                Some(Target::Plot) => if self.plot_chosen.is_some() { "CHANGE" } else { "ADD" },
                Some(Target::Data) => if self.point_chosen.is_some() { "CHANGE" } else { "ADD" },
                _ => "ENTER",
            };
            let shifted = self.shifted;
            with_widget(ui, cx, ids!(abacus_keys), |keys: &mut AbacusKeys, cx| keys.show(cx, rows, open, shifted, enter, high));
        }
    }

    fn show_graph(&mut self, cx: &mut Cx, ui: &WidgetRef) {
        let solid = self.depth().0;
        let point = if self.finger == Finger::Trace && !solid { self.read_out() } else { None };
        let lines = self.plots.iter().enumerate().filter(|(_, plot)| plot.on).map(|(place, plot)| (place, plot.text.clone())).collect();
        let graphs = Graphs { lines, memory: self.memory.clone(), angle: self.angle, solid };
        let area = self.traced.zip(self.area).map(|(place, (from, to))| (place, from, to));
        let (window, look, finger, marks) = (self.window, self.look, self.finger, self.marks);
        with_widget(ui, cx, ids!(abacus_graph), |graph: &mut AbacusGraph, cx| {
            match window {
                Some(window) => graph.set_window(cx, window),
                None => graph.make_square(cx),
            }
            graph.set_look(cx, look);
            graph.show(cx, graphs, finger, marks);
            graph.set_point(cx, point);
            graph.shade(cx, area);
        });
    }
}

/// Keeps the end of a long line, which is what was typed last.
fn shorten_front(text: &str, limit: usize) -> String {
    let length = text.chars().count();
    if length <= limit {
        return text.to_string();
    }
    format!("…{}", text.chars().skip(length + 1 - limit).collect::<String>())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One that works by itself, without the service.
    fn abacus() -> Abacus {
        let mut abacus = Abacus { missing: "No algebra.".to_string(), graphing: true, ..Abacus::default() };
        abacus.read(&Value::Null);
        abacus.graphing = true;
        abacus
    }

    fn type_in(abacus: &mut Abacus, text: &str) {
        let target = abacus.target().unwrap();
        abacus.lines[target as usize] = Line::new(text);
        abacus.enter(false);
    }

    fn last(abacus: &Abacus) -> String {
        let item = abacus.history.last().unwrap().item();
        item.answer.map_or(item.error, |answer| answer.to_string())
    }

    #[test]
    fn answers_go_on_to_the_next_calculation() {
        let mut abacus = abacus();
        for (typed, answer) in [("2+3", "5"), ("ans×4", "20"), ("", "80"), ("7→a", "7"), ("a+ans", "14"), ("x^2→f(x)", "x^2"), ("f(a)", "49"), ("g(t):=f(t)+1", "f(t)+1"), ("g(2)", "5")] {
            type_in(&mut abacus, typed);
            assert_eq!(last(&abacus), answer, "{typed}");
        }
        for wrong in ["3→sin", "3→π", "h(x)+1→h(x)", "3→f(2)", "1/0"] {
            type_in(&mut abacus, wrong);
            assert!(matches!(abacus.history.last().unwrap().state, State::Failed(_)), "{wrong}");
        }
        type_in(&mut abacus, "2+");
        assert!(!abacus.note.is_empty());
        assert_eq!(abacus.lines[0].text(), "2+");
    }

    #[test]
    fn everything_is_kept() {
        let mut abacus = abacus();
        for typed in ["2/3", "7→a", "x^2→f(x)", "1/0"] {
            type_in(&mut abacus, typed);
        }
        abacus.tab = Tab::Plots;
        type_in(&mut abacus, "f(x)+a");
        abacus.tab = Tab::Data;
        type_in(&mut abacus, "1, 2; 3, 4");
        abacus.window = Some(Window { x: (-1.0, 2.0), y: (0.0, 5.0) });
        let saved: Value = serde_json::from_str(&abacus.write().to_string()).unwrap();
        let mut again = Abacus::default();
        again.read(&saved);
        assert_eq!(again.write(), abacus.write());
        assert_eq!(again.history.len(), 4);
        assert_eq!(again.points, [(1.0, 2.0), (3.0, 4.0)]);
        assert_eq!(again.window, abacus.window);
        // Nonsense in the file is no reason to fail.
        again.read(&json!({"history": [1, {"typed": "x"}], "window": [[1, 1], [0, 0]], "table": [0, 0], "plots": 3}));
        assert!(again.history.is_empty() && again.window.is_none() && again.table_step == 1.0);
    }

    #[test]
    fn plots_are_added_changed_and_traced() {
        let mut abacus = abacus();
        abacus.tab = Tab::Plots;
        type_in(&mut abacus, "x^2-4");
        type_in(&mut abacus, "r=2");
        type_in(&mut abacus, "x+*");
        assert_eq!((abacus.plots.len(), abacus.note.is_empty()), (2, false));
        abacus.tap_tape(TapeTap { item: 0, right: false });
        assert_eq!(abacus.lines[Target::Plot as usize].text(), "x^2-4");
        type_in(&mut abacus, "x^2-9");
        assert_eq!(abacus.plots[0].text, "x^2-9");
        abacus.finger = Finger::Trace;
        abacus.window = Some(Window::default());
        abacus.act_on_graph(GraphAction::At(3.02, 1.0));
        let (x, y, _) = abacus.read_out().unwrap();
        assert!((x - 3.0).abs() < 1e-9 && y.abs() < 1e-9);
        assert!(abacus.readout.contains("slope 6"), "{}", abacus.readout);
        abacus.choose_curve(true);
        abacus.act_on_graph(GraphAction::At(0.1, 1.9));
        let (x, y, _) = abacus.read_out().unwrap();
        assert!((x.hypot(y) - 2.0).abs() < 1e-9 && y > 1.9);
        abacus.finger = Finger::Area;
        abacus.act_on_graph(GraphAction::Between(3.0, 0.0));
        assert!(abacus.readout.ends_with("from 0 to 3   area −18"), "{}", abacus.readout);
        assert!(!abacus.depth().0);
        abacus.tab = Tab::Plots;
        type_in(&mut abacus, "x*y");
        assert_eq!(abacus.depth(), (true, true));
    }

    #[test]
    fn points_become_a_fitted_curve() {
        let mut abacus = abacus();
        abacus.tab = Tab::Data;
        for text in ["1, 3", "2, 5", "7", "4, 2×4.5"] {
            type_in(&mut abacus, text);
        }
        assert_eq!(abacus.points, [(1.0, 3.0), (2.0, 5.0), (3.0, 7.0), (4.0, 9.0)]);
        type_in(&mut abacus, "1, 2, 3");
        assert!(!abacus.note.is_empty());
        abacus.screen = Screen::Fits;
        let rows = abacus.rows();
        assert_eq!((rows[0].detail.as_str(), rows[0].side.as_str()), ("y = 2x+1", "R² 1"));
        abacus.tap_row(0, false);
        assert_eq!((abacus.tab, abacus.plots.len()), (Tab::Graph, 2));
        abacus.tab = Tab::Data;
        type_in(&mut abacus, "5, 11");
        assert!(abacus.plots[0].text.ends_with("(5,11)}"));
        // A table of the curve.
        let table = abacus.table();
        assert_eq!(table.heads.len(), 2);
        assert_eq!(table.rows[3], ["3", "7"]);
    }

    #[test]
    fn the_end_of_a_long_line_stays() {
        assert_eq!(shorten_front("1 + 2 + 3", 20), "1 + 2 + 3");
        assert_eq!(shorten_front("123456789", 5), "…6789");
    }
}
