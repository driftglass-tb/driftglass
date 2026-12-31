//! The data that a card asks for, in its `driftglass` part.

use super::script::saved::Saved;
use super::script::web::{Got, Images};
use super::script::{self, Need, files, shape};
use super::value::Value;
use crate::http;
use crate::start::extensions;
use crate::widgets::{self, Widgets};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// How many values the graphs show.
const HISTORY: usize = 60;
const FASTEST_WEB: Duration = Duration::from_secs(5);

pub struct Source {
    pub name: String,
    from: From,
    every: Duration,
    /// When to get it again. Nothing while it's on its way.
    due: Option<Instant>,
    /// When it was last asked for, and whether the settings changed since.
    asked: Option<Instant>,
    is_old: bool,
    /// Those from the web that are there now, with their longest side.
    pub images: Vec<(String, u32)>,
}

/// From another thread.
pub enum Arrival {
    /// And whether there are images after it.
    Data(Value, bool),
    Images(Images),
}

enum From {
    System(Box<System>),
    Web(String),
    /// The ids of an extension and of one of its providers.
    Provider(String, String),
    /// For a widget with a script, with what it has of the system.
    Need(Arc<Mutex<Need>>, Option<Box<System>>),
}

struct System {
    widgets: Widgets,
    cpu: VecDeque<f32>,
    memory: VecDeque<f32>,
}

/// `extension` is the id of the one that the card is from.
pub fn read(card: &Value, extension: Option<&str>) -> Result<Vec<Source>, String> {
    let Value::Object(sources) = card.get("driftglass").get("sources") else { return Ok(Vec::new()) };
    let read = |(name, source): &(String, Value)| {
        let (from, fastest) = match source.get("type").text() {
            "system" => (From::System(Box::new(System::new())), 1.0),
            "http" => (From::Web(source.get("url").text().to_string()), 5.0),
            "provider" => {
                let provider = source.get("id").text();
                let extension = extension.ok_or("Only the widgets of extensions can use a provider.")?;
                extensions::provider(extension, provider)?;
                (From::Provider(extension.into(), provider.into()), 5.0)
            }
            other => return Err(format!("There’s no “{other}” data for “{name}”.")),
        };
        // At most a day, which also keeps it within what a `Duration` can be.
        let every = source.get("every").number().unwrap_or(60.0).clamp(fastest, 86_400.0);
        let every = Duration::from_secs_f64(every);
        Ok(Source { name: name.clone(), from, every, due: Some(Instant::now()), asked: None, is_old: false, images: Vec::new() })
    };
    sources.iter().map(read).collect()
}

/// What a widget with a script needs.
pub fn read_needs(needs: &Value) -> Result<Vec<Source>, String> {
    script::check(needs)?;
    let Value::Object(needs) = needs else { return Ok(Vec::new()) };
    let read = |(name, need): &(String, Value)| {
        let (need, every) = Need::read(need).map_err(|error| format!("“{name}”: {error}"))?;
        let system = matches!(need, Need::Cpu | Need::Memory | Need::Disks).then(|| Box::new(System::new()));
        let from = From::Need(Arc::new(Mutex::new(need)), system);
        Ok(Source { name: name.clone(), from, every, due: Some(Instant::now()), asked: None, is_old: false, images: Vec::new() })
    };
    if needs.len() > script::MOST_NEEDS {
        return Err("The widget needs too many things.".into());
    }
    needs.iter().filter(|(_, need)| Need::is_fetched(need)).map(read).collect()
}

impl Source {
    /// Gets new data if it's time: right away, or later through `send` from another thread.
    /// `saved` is what a widget with a script has in its settings.
    pub fn refresh(&mut self, saved: Option<&Saved>, send: impl Fn(Arrival) + Send + 'static) -> Option<Value> {
        // Frames aren't exactly as long, and one that's a little early still counts.
        let early = if self.is_fast() { self.every / 4 } else { Duration::ZERO };
        let now = Instant::now();
        let due = self.due.filter(|due| now + early >= *due)?;
        // Without losing the time that it was late, unless it was much.
        let next = (due + self.every).max(now);
        match &mut self.from {
            From::System(system) => {
                self.due = Some(Instant::now() + self.every);
                Some(system.refresh())
            }
            From::Web(url) => {
                self.due = None;
                let url = url.clone();
                std::thread::spawn(move || send(Arrival::Data(data(http::get_data(&url).map_err(|error| error.message())), false)));
                None
            }
            From::Provider(extension, provider) => {
                self.due = None;
                let (extension, provider) = (extension.clone(), provider.clone());
                // Looked up again each time, because it may have been turned off or updated.
                let get = move || extensions::provider(&extension, &provider)?.data();
                std::thread::spawn(move || send(Arrival::Data(data(get()), false)));
                None
            }
            From::Need(need, system) => {
                let system = system.as_mut().map(|system| system.refresh());
                let field = |name: &str| system.as_ref().map_or(Value::Null, |system| system.get(name).clone());
                let now = match &*need.lock().unwrap() {
                    Need::Clock => Some(Value::Number(shape::now())),
                    Need::Cpu => Some(Value::object([("now", field("cpu")), ("history", field("cpuHistory"))])),
                    Need::Memory => Some(Value::object([
                        ("now", field("memory")),
                        ("history", field("memoryHistory")),
                        ("text", field("memoryText")),
                    ])),
                    Need::Disks => Some(field("disks")),
                    Need::Json(..) | Need::Newest(_) => None,
                    Need::Web(request) => {
                        let images_after = request.images_after();
                        match saved.ok_or(String::new()).and_then(|saved| request.filled(saved)) {
                        Ok(request) => {
                            (self.due, self.asked, self.is_old) = (None, Some(Instant::now()), false);
                            let known = self.images.clone();
                            std::thread::spawn(move || {
                                request.get(&known, |got| {
                                    send(match got {
                                        Got::Data(data) => {
                                            let more = images_after && data.is_ok();
                                            Arrival::Data(script::state(data), more)
                                        }
                                        Got::Images(images) => Arrival::Images(images),
                                    })
                                })
                            });
                            return None;
                        }
                        Err(error) => Some(script::state(Err(error))),
                        }
                    }
                };
                self.due = now.is_some().then_some(next);
                if now.is_none() {
                    let need = need.clone();
                    std::thread::spawn(move || {
                        let data = script::state(match &mut *need.lock().unwrap() {
                            Need::Json(pattern, shape) => files::json(pattern, shape, &files::folders),
                            Need::Newest(newest) => newest.find(&files::folders),
                            _ => Err("That isn’t in a file.".into()),
                        });
                        send(Arrival::Data(data, false))
                    });
                }
                now
            }
        }
    }

    /// To get it again if it depends on one of those settings. Whether it does.
    pub fn settings_changed(&mut self, changed: &[String]) -> bool {
        let From::Need(need, _) = &self.from else { return false };
        let is_web = need.try_lock().is_ok_and(
            |need| matches!(&*need, Need::Web(request) if request.holes().iter().any(|hole| changed.contains(hole))),
        );
        if is_web && self.due.is_none() {
            self.is_old = true; // it's still on its way, with the old ones
        } else if is_web {
            self.due = Some(self.soonest());
        }
        is_web
    }

    /// Never faster than it could be anyway.
    fn soonest(&self) -> Instant {
        let now = Instant::now();
        self.asked.map_or(now, |asked| (asked + FASTEST_WEB).max(now))
    }

    /// Of a clock for something that moves.
    pub fn is_fast(&self) -> bool {
        self.every < Duration::from_secs(1)
    }

    pub fn has_images_after(&self) -> bool {
        matches!(&self.from, From::Need(need, _) if need.try_lock().is_ok_and(|need| matches!(&*need, Need::Web(request) if request.images_after())))
    }

    /// Whether what arrives now was asked for with other settings.
    pub fn is_old(&self) -> bool {
        self.is_old
    }

    /// Whether what arrived is still wanted.
    pub fn arrived(&mut self) -> bool {
        self.due = Some(if self.is_old { self.soonest() } else { Instant::now() + self.every });
        !std::mem::take(&mut self.is_old)
    }
}

fn data(reply: Result<String, String>) -> Value {
    let data = reply.and_then(|json| Value::parse(&json).ok_or("The reply isn’t JSON.".into()));
    data.unwrap_or_else(|error| Value::object([("error", Value::Text(error))]))
}

impl System {
    fn new() -> Self {
        Self { widgets: Widgets::new(), cpu: VecDeque::new(), memory: VecDeque::new() }
    }

    fn refresh(&mut self) -> Value {
        let Self { widgets, cpu, memory } = self;
        widgets.refresh();
        for (history, value) in [(&mut *cpu, widgets.cpu), (&mut *memory, widgets.memory)] {
            history.push_back(value);
            if history.len() > HISTORY {
                history.pop_front();
            }
        }
        let number = |value: f32| Value::Number(value as f64);
        let list = |history: &VecDeque<f32>| Value::List(history.iter().copied().map(number).collect());
        let disks = widgets::disks().into_iter().map(|(name, used, total)| {
            Value::object([
                ("name", Value::Text(name)),
                ("used", Value::Number(used as f64)),
                ("free", Value::Number((total - used) as f64)),
                ("total", Value::Number(total as f64)),
            ])
        });
        Value::object([
            ("cpu", number(widgets.cpu)),
            ("cpuHistory", list(cpu)),
            ("memory", number(widgets.memory)),
            ("memoryHistory", list(memory)),
            ("memoryText", Value::Text(widgets.memory_text.clone())),
            ("disks", Value::List(disks.collect())),
        ])
    }
}
