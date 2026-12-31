//! The process that runs the script of a widget, and the talk with it.
//!
//! Both ways it's messages of UTF-8 text with their length before them. First comes the
//! script. Then every request is JSON with the data, and every answer has the view.

use super::super::value::Value;
use super::sandbox::{self, Sandbox};
use crate::AnyResult;
use rquickjs::{CatchResultExt, Context, Function, Module, Object, Runtime};
use std::io::{Read, Write};
use std::sync::mpsc::{Sender, channel};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const LIBRARY: &str = include_str!("library.js");
/// Leaves some of the memory of the process for the engine itself.
const MEMORY: usize = 48 << 20;
const STACK: usize = 256 << 10;
pub const LONGEST_SCRIPT: usize = 1 << 20;
const LONGEST_REQUEST: usize = 4 << 20;
/// Room for a canvas full of shapes.
const LONGEST_ANSWER: usize = 1 << 20;

/// For the first answer, which includes starting the process.
const LONGEST_START: Duration = Duration::from_secs(5);
const LONGEST: Duration = Duration::from_secs(1);

fn write(to: &mut impl Write, text: &str) -> std::io::Result<()> {
    to.write_all(&(text.len() as u32).to_le_bytes())?;
    to.write_all(text.as_bytes())?;
    to.flush()
}

/// Nothing if there's no more, or something that isn't a message.
fn read(from: &mut impl Read, longest: usize) -> Option<String> {
    let mut length = [0; 4];
    from.read_exact(&mut length).ok()?;
    let length = u32::from_le_bytes(length) as usize;
    if length > longest {
        return None;
    }
    let mut text = vec![0; length];
    from.read_exact(&mut text).ok()?;
    String::from_utf8(text).ok()
}

// ------------------------------------------------- in the process of the script

/// Answers until there are no more requests.
pub fn run() {
    let (mut input, mut output) = (std::io::stdin().lock(), std::io::stdout().lock());
    let Some(script) = read(&mut input, LONGEST_SCRIPT) else { return };
    let mut requests = || read(&mut input, LONGEST_REQUEST);
    let mut answer = |text: &str| write(&mut output, text).is_ok();
    if let Err(error) = answer_all(&script, &mut requests, &mut answer) {
        // Also when it can't be loaded, there's a request waiting for this.
        let error = Value::object([("error", Value::Text(error))]).json();
        while requests().is_some() && answer(&error) {}
    }
}

/// An error is about the script itself. Those in a view are answers.
fn answer_all(
    script: &str,
    requests: &mut dyn FnMut() -> Option<String>,
    answer: &mut dyn FnMut(&str) -> bool,
) -> Result<(), String> {
    let show = |error: rquickjs::Error| error.to_string();
    let runtime = Runtime::new().map_err(show)?;
    runtime.set_memory_limit(MEMORY);
    runtime.set_max_stack_size(STACK);
    let context = Context::full(&runtime).map_err(show)?;
    context.with(|ctx| {
        let load = |name: &str, code: &str| {
            let module = Module::declare(ctx.clone(), name, code).catch(&ctx).map_err(|error| error.to_string())?;
            let (module, done) = module.eval().catch(&ctx).map_err(|error| error.to_string())?;
            done.finish::<()>().catch(&ctx).map_err(|error| error.to_string())?;
            Ok::<_, String>(module)
        };
        let library = load("driftglass", LIBRARY)?;
        let host: Function = library.get("host").map_err(show)?;
        let widget: Object = load("widget", script)?.get("default").map_err(|_| "The script has no widget.")?;
        let view: Function = host.call((widget,)).catch(&ctx).map_err(|error| error.to_string())?;
        while let Some(request) = requests() {
            let view: Result<String, _> = view.call((request,)).catch(&ctx);
            let view = view.unwrap_or_else(|error| {
                Value::object([("error", Value::Text(error.to_string().trim().into()))]).json()
            });
            if !answer(&view) {
                break;
            }
        }
        Ok(())
    })
}

// ------------------------------------------------- in the process of the widget

pub type Answer = Result<Value, String>;

/// A script that's running. It stops when this is dropped.
pub struct Worker {
    sandbox: Sandbox,
    requests: Sender<String>,
    /// Since when it's been busy with a request, and how long that may take.
    busy: Arc<Mutex<Option<(Instant, Duration)>>>,
    has_answered: bool,
    /// Until the answer is used. A click in between would be on a view from too long ago.
    is_waiting: bool,
    /// It stopped, or said something that isn't an answer.
    is_broken: Arc<AtomicBool>,
}

impl Worker {
    /// Calls `send` from another thread for every answer.
    pub fn start(name: &str, script: String, send: impl Fn(Answer) + Send + 'static) -> AnyResult<Self> {
        let (sandbox, mut output, mut input) = sandbox::start(name, "--script")?;
        let (requests, waiting) = channel::<String>();
        let busy = Arc::new(Mutex::new(None));
        let is_busy = busy.clone();
        let is_broken = Arc::new(AtomicBool::new(false));
        let broke = is_broken.clone();
        std::thread::spawn(move || {
            let mut is_fine = write(&mut output, &script).is_ok();
            while let Ok(request) = waiting.recv() {
                let answer = (is_fine && request.len() <= LONGEST_REQUEST)
                    .then(|| write(&mut output, &request).ok().and_then(|()| read(&mut input, LONGEST_ANSWER)))
                    .flatten()
                    .and_then(|answer| Value::parse(&answer));
                is_fine = answer.is_some();
                broke.store(!is_fine, Ordering::Relaxed);
                *is_busy.lock().unwrap() = None;
                send(match answer {
                    Some(answer) => match answer.get("error") {
                        Value::Text(error) => Err(error.clone()),
                        _ => Ok(answer),
                    },
                    None => Err("The widget was stopped, because it asked for too much time or memory.".into()),
                });
            }
        });
        Ok(Self { sandbox, requests, busy, has_answered: false, is_waiting: false, is_broken })
    }

    /// Not if the last one wasn't answered yet.
    pub fn ask(&mut self, request: &Value) -> bool {
        if self.is_waiting {
            return false;
        }
        let mut busy = self.busy.lock().unwrap();
        let longest = if self.has_answered { LONGEST } else { LONGEST_START };
        *busy = Some((Instant::now(), longest));
        self.is_waiting = self.requests.send(request.json()).is_ok();
        self.is_waiting
    }

    pub fn answered(&mut self) {
        (self.has_answered, self.is_waiting) = (true, false);
    }

    /// Stops it if it takes too long. That's also an answer.
    pub fn check(&self) {
        let is_late = self.busy.lock().unwrap().is_some_and(|(since, longest)| since.elapsed() > longest);
        if is_late || self.is_broken.load(Ordering::Relaxed) {
            self.sandbox.stop();
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.sandbox.stop();
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// What a script answers, without the process around it.
    pub fn answers(script: &str, requests: &[&str]) -> Result<Vec<Value>, String> {
        let mut requests = requests.iter().map(|request| request.to_string());
        let mut answers = Vec::new();
        answer_all(script, &mut || requests.next(), &mut |answer| {
            answers.push(Value::parse(answer).unwrap());
            true
        })?;
        Ok(answers)
    }

    const EMPTY: &str = r#"{"data":{},"events":[]}"#;

    fn view(body: &str) -> Value {
        let script = format!("import * as d from 'driftglass'; export default d.widget({{ view: () => {body} }});");
        answers(&script, &[EMPTY]).unwrap().remove(0)
    }

    #[test]
    fn messages_have_a_limit() {
        let mut bytes = Vec::new();
        write(&mut bytes, "één").unwrap();
        assert_eq!(read(&mut bytes.as_slice(), 5).as_deref(), Some("één"));
        assert_eq!(read(&mut bytes.as_slice(), 4), None);
        assert_eq!(read(&mut &bytes[..6], 5), None);
    }

    #[test]
    fn a_view_keeps_its_state_between_requests() {
        let script = "import { text, clock, widget } from 'driftglass'; let n = 0;
            export default widget({ needs: { a: clock() }, view: ({ a }) => text(`${a} ${++n}`) });";
        let answers = answers(script, &[r#"{"data":{"a":"x"},"events":[]}"#, r#"{"data":{"a":"y"},"events":[]}"#]).unwrap();
        let text = |answer: &Value| answer.get("view").list()[0].get("text").text().to_string();
        assert_eq!(answers.iter().map(text).collect::<Vec<_>>(), ["x 1", "y 2"]);
    }

    #[test]
    fn mistakes_are_answers() {
        assert!(view("null.a").get("error").text().contains("cannot read property"));
        assert!(view("(() => { while (true) d.array.push(1) })()").get("error").text().contains("Error"));
        assert!(view("(function f() { return f() })()").get("error").text().contains("stack"));
        assert!(view("'x'.repeat(100 << 20)").get("error") != &Value::Null);
        assert!(answers("nonsense(", &[EMPTY]).is_err());
        assert!(answers("import 'fs';", &[EMPTY]).is_err());
        assert!(answers("export const a = 1;", &[EMPTY]).is_err());
    }

    #[test]
    fn a_script_only_has_the_language() {
        let nothing = "['os','std','fetch','require','process','setTimeout','console','performance']
            .filter((name) => name in globalThis).join()";
        assert_eq!(view(&format!("d.text({nothing})")).get("view").list()[0].get("text").text(), "");
        for time in ["Date.now()", "new Date()", "Date()", "new (new Date(0).constructor)()"] {
            assert!(view(&format!("d.text(`${{{time}}}`)")).get("error").text().contains("clock"), "{time}");
        }
        assert_eq!(view("d.text(`${new Date(5).getTime()}`)").get("view").list()[0].get("text").text(), "5");
    }
}
