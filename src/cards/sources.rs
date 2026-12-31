//! The data that a card asks for, in its `driftglass` part.

use super::value::Value;
use crate::http;
use crate::start::extensions;
use crate::widgets::{self, Widgets};
use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// How many values the graphs show.
const HISTORY: usize = 60;

pub struct Source {
    pub name: String,
    from: From,
    every: Duration,
    /// When to get it again. Nothing while it's on its way.
    due: Option<Instant>,
}

enum From {
    System(Box<System>),
    Web(String),
    /// The ids of an extension and of one of its providers.
    Provider(String, String),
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
            "system" => {
                let (widgets, cpu, memory) = (Widgets::new(), VecDeque::new(), VecDeque::new());
                (From::System(Box::new(System { widgets, cpu, memory })), 1.0)
            }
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
        Ok(Source { name: name.clone(), from, every, due: Some(Instant::now()) })
    };
    sources.iter().map(read).collect()
}

impl Source {
    /// Gets new data if it's time: right away, or later through `send` from another thread.
    pub fn refresh(&mut self, send: impl FnOnce(Value) + Send + 'static) -> Option<Value> {
        if self.due.is_none_or(|due| Instant::now() < due) {
            return None;
        }
        match &mut self.from {
            From::System(system) => {
                self.due = Some(Instant::now() + self.every);
                Some(system.refresh())
            }
            From::Web(url) => {
                self.due = None;
                let url = url.clone();
                std::thread::spawn(move || send(data(http::get_data(&url).map_err(|error| error.message()))));
                None
            }
            From::Provider(extension, provider) => {
                self.due = None;
                let (extension, provider) = (extension.clone(), provider.clone());
                // Looked up again each time, because it may have been turned off or updated.
                let get = move || extensions::provider(&extension, &provider)?.data();
                std::thread::spawn(move || send(data(get())));
                None
            }
        }
    }

    pub fn arrived(&mut self) {
        self.due = Some(Instant::now() + self.every);
    }
}

fn data(reply: Result<String, String>) -> Value {
    let data = reply.and_then(|json| Value::parse(&json).ok_or("The reply isn’t JSON.".into()));
    data.unwrap_or_else(|error| Value::object([("error", Value::Text(error))]))
}

impl System {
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
