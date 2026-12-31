//! Adding widgets: the ones there are, and making your own with a form.

use super::saved::{Custom, Size, new_id, read_custom, write_custom};
use super::{Message, Panel, ready_made};
use crate::cards::value::Value;
use crate::panel::calendar;
use crate::panel::dates::Day;
use crate::ui::host::Ui;
use crate::ui::*;

/// Something to fill in: its name in the file, what it's called, and an example.
type Field = (&'static str, &'static str, &'static str);

struct Kind {
    id: &'static str,
    name: &'static str,
    about: &'static str,
    fields: &'static [Field],
}

const KINDS: [Kind; 4] = [
    Kind {
        id: "links",
        name: "Links",
        about: "Buttons that open websites",
        fields: &[("links", "One link per line, as: name, address", "Example, https://example.com")],
    },
    Kind {
        id: "countdown",
        name: "Countdown",
        about: "Days until a date",
        fields: &[("text", "What it’s for", "Holiday"), ("date", "Date", "")],
    },
    Kind {
        id: "text",
        name: "Text",
        about: "A fixed message or reminder",
        fields: &[("text", "Text", "Drink some water")],
    },
    Kind {
        id: "value",
        name: "Value from the web",
        about: "One figure from a JSON address",
        fields: &[
            ("url", "JSON address", "https://api.example.com/data"),
            ("path", "Where the value is", "prices.gbp or items[0].name"),
            ("unit", "Text after it (optional)", "%"),
            ("minutes", "Refresh every (minutes)", "15"),
        ],
    },
];

const GUIDE: &str = "https://github.com/driftglass-tb/driftglass/blob/main/docs/widgets.md";

/// What's open in front of the grid.
pub enum Dialog {
    Gallery {
        /// The one to be deleted, once that's certain.
        sure: Option<String>,
    },
    Form(Form),
    /// For which clock, and what's typed.
    Zones(String, String),
}

pub struct Form {
    /// What's filled in. Its id is empty if it's new.
    custom: Custom,
    month: i64,
    error: String,
}

#[derive(Clone)]
pub enum FormMessage {
    Kind(&'static str),
    Name(String),
    Size(Size),
    Field(&'static str, String),
    Month(i64),
    Store,
}

pub fn is_web(address: &str) -> bool {
    let rest = address.strip_prefix("https://").or_else(|| address.strip_prefix("http://"));
    rest.is_some_and(|rest| !rest.is_empty() && !rest.contains(char::is_whitespace))
}

/// What's wrong with it, if something is.
fn check(custom: &Custom) -> Result<(), &'static str> {
    match custom.kind.as_str() {
        "links" if !ready_made::lines_of(custom.get("links")).all(|(_, address)| is_web(address)) => {
            Err("Each line needs an address starting with https://")
        }
        "countdown" if Day::parse(custom.get("date")).is_none() => Err("Choose a date."),
        "value" if !(is_web(custom.get("url")) && custom.get("url").starts_with("https://")) => {
            Err("The address must start with https://")
        }
        _ => Ok(()),
    }
}

/// From a file that someone shared.
fn read_file(text: &str) -> Result<Custom, String> {
    let not_one = "That isn’t a widget file.".to_string();
    let json = Value::parse(text).ok_or(not_one.clone())?;
    let mut custom = read_custom(&json).filter(|_| json.get("taskbarWidget").number() == Some(1.0)).ok_or(not_one.clone())?;
    if custom.kind == "code" || custom.kind == "page" {
        return Err("That one is made for the web, which Driftglass doesn’t show anymore.".into());
    }
    let kind = KINDS.iter().find(|kind| kind.id == custom.kind).ok_or(not_one)?;
    custom.config.retain(|(name, _)| kind.fields.iter().any(|(field, ..)| field == name));
    if custom.name.is_empty() {
        custom.name = "Imported".into();
    }
    Ok(Custom { id: String::new(), html: None, json: Value::Null, ..custom })
}

/// A name for its file, and what's in it.
pub fn write_file(custom: &Custom) -> (String, String) {
    let is_fine = |c: &char| c.is_alphanumeric() || " _-".contains(*c);
    let name: String = custom.name.chars().filter(is_fine).collect();
    let mut fields = vec![("taskbarWidget".to_string(), Value::Number(1.0))];
    if let Value::Object(own) = write_custom(custom) {
        fields.extend(own.into_iter().filter(|(name, _)| name != "id"));
    }
    (format!("{}.widget.json", name.trim()), Value::Object(fields).json())
}

impl Panel {
    pub fn open_dialog(&mut self, dialog: Dialog, ui: &mut Ui<Message>) {
        self.dialog = Some(dialog);
        ui.set_busy(true); // something is being made, so clicking elsewhere shouldn't close this
    }

    pub fn close_dialog(&mut self, ui: &mut Ui<Message>) {
        self.dialog = None;
        ui.set_busy(false);
    }

    /// Of a new one, or one to change.
    pub fn open_form(&mut self, custom: Option<Custom>, ui: &mut Ui<Message>) {
        let custom = custom.unwrap_or_else(|| Custom {
            id: String::new(),
            name: String::new(),
            size: Size::Small,
            kind: KINDS[0].id.into(),
            config: Vec::new(),
            html: None,
            json: Value::Null,
        });
        let today = Day::today().parts();
        let month = Day::parse(custom.get("date")).map_or(0, |day| {
            let (year, month, _) = day.parts();
            (year - today.0) * 12 + month - today.1
        });
        self.open_dialog(Dialog::Form(Form { custom, month, error: String::new() }), ui);
    }

    pub fn import(&mut self, text: Result<String, String>, ui: &mut Ui<Message>) {
        // Shown for a look before anything is added.
        if let Some(custom) = ui.check(text.and_then(|text| read_file(&text))) {
            self.open_form(Some(custom), ui);
        }
    }

    pub fn update_form(&mut self, message: FormMessage, ui: &mut Ui<Message>) {
        let Some(Dialog::Form(form)) = &mut self.dialog else { return };
        form.error.clear();
        match message {
            FormMessage::Kind(kind) => form.custom.kind = kind.into(),
            FormMessage::Name(name) => form.custom.name = name,
            FormMessage::Size(size) => form.custom.size = size,
            FormMessage::Month(month) => form.month = month,
            FormMessage::Field(field, value) => {
                form.custom.config.retain(|(name, _)| name != field);
                form.custom.config.push((field.into(), value));
            }
            FormMessage::Store => {
                let mut custom = form.custom.clone();
                let kind = KINDS.iter().find(|kind| kind.id == custom.kind).unwrap_or(&KINDS[0]);
                custom.config.retain(|(name, _)| kind.fields.iter().any(|(field, ..)| field == name));
                custom.config.iter_mut().for_each(|(_, value)| *value = value.trim().into());
                custom.name = if custom.name.trim().is_empty() { kind.name.into() } else { custom.name.trim().into() };
                if let Err(error) = check(&custom) {
                    form.error = error.into();
                    return;
                }
                self.close_dialog(ui);
                match self.state.custom.iter_mut().find(|other| other.id == custom.id) {
                    Some(old) => {
                        *old = custom;
                        self.values.clear();
                        self.changed(ui);
                        self.start(ui);
                    }
                    None => {
                        custom.id = new_id();
                        let (kind, size) = (format!("custom:{}", custom.id), custom.size);
                        self.state.custom.push(custom);
                        self.add(&kind, size, ui);
                    }
                }
            }
        }
    }

    pub fn dialog(&self, ui: &Ui<Message>) -> Option<Element<Message>> {
        let room = ui.size.1 - 40.0;
        Some(match self.dialog.as_ref()? {
            Dialog::Gallery { sure } => dialog("Add a widget", 680.0, room, Message::CloseDialog, vec![self.gallery(sure.as_deref())]),
            Dialog::Form(form) => {
                let title = if form.custom.id.is_empty() { "New widget" } else { "Edit widget" };
                dialog(title, 640.0, room, Message::CloseDialog, form.view())
            }
            Dialog::Zones(id, typed) => dialog("Add a place", 360.0, room, Message::CloseDialog, self.zones(id, typed)),
        })
    }

    fn gallery(&self, sure: Option<&str>) -> Element<Message> {
        let option = |icon: &str, name: &str, about: &str, buttons: Vec<Element<Message>>| {
            let about = column([text(name), text(about).dim().tip(about)]).gap(1.0).grow();
            let parts: Vec<_> = [text(icon).font_size(22.0), about].into_iter().chain(buttons).collect();
            row(parts).gap(10.0).pad(12.0, 10.0).round(10.0).back(rgb(0x29, 0x29, 0x29)).line(theme().line)
        };
        let title = |name: &str| heading(name, 13.0);
        let ready = ready_made::KINDS.iter().map(|kind| {
            let add = main_button("Add", Message::Add(kind.id.into(), kind.size)).label(format!("Add {}", kind.name));
            option(kind.icon, kind.name, kind.about, vec![add])
        });
        // These open in a window of their own.
        let installed = self.installed.iter().map(|(card, name, about)| {
            let open = main_button("Open", Message::OpenCard(card.clone())).label(format!("Open {name}"));
            option("🧩", name, about, vec![open])
        });
        let installed = (!self.installed.is_empty()).then(|| {
            column([title("Installed"), grid(2, installed.collect::<Vec<_>>())]).gap(12.0)
        });
        let own = self.state.custom.iter().map(|custom| {
            let id = &custom.id;
            let used = self.state.widgets.iter().filter(|widget| self.state.custom_of(widget).is_some_and(|own| own.id == *id)).count();
            let delete = match (sure == Some(id), used) {
                (false, _) => "Delete".to_string(),
                (true, 0) => "Sure?".into(),
                (true, used) => format!("Delete, and remove {used}?"),
            };
            let kind = KINDS.iter().find(|kind| kind.id == custom.kind);
            let is_old = kind.is_none();
            let name = kind.map_or("Made for the web, which isn’t shown anymore", |kind| kind.name);
            let labelled = |button: Element<Message>, what: &str| button.label(format!("{what} {}", custom.name));
            let buttons = some([
                Some(labelled(button(&delete, Message::Delete(id.clone())).color(BAD), &delete)),
                Some(labelled(button("Export", Message::Export(id.clone())), "Export")),
                (!is_old).then(|| labelled(button("Edit", Message::Edit(id.clone())), "Edit")),
                (!is_old).then(|| labelled(main_button("Add", Message::Add(format!("custom:{id}"), custom.size)), "Add")),
            ]);
            Some(option("🔧", &custom.name, name, buttons))
        });
        let make = row([
            button("Make one with a form", Message::NewForm),
            button("Write one in TypeScript ↗", Message::Open(GUIDE.into())),
            button("Import a file…", Message::Import),
        ]);
        let first = [
            Some(title("Ready-made")),
            Some(grid(2, ready.collect::<Vec<_>>())),
            installed,
            Some(title("Your own")),
            Some(make),
        ];
        let all = column(some(first.into_iter().chain(own))).gap(12.0).pads([0.0, 0.0, 12.0, 0.0]);
        all.grow().scrolls("gallery")
    }

    fn zones(&self, id: &str, typed: &str) -> Vec<Element<Message>> {
        let own = id.to_string();
        let search = input(typed, "City or region", move |text| Message::ZoneSearch(own.clone(), text)).key("zone");
        let wanted = typed.trim().to_lowercase();
        let found = self.zones.iter().filter_map(|zone| {
            let name = zone.replace('_', " ");
            name.to_lowercase().contains(&wanted).then(|| {
                let line = row([text(&name).grow()]).pad(10.0, 7.0).round(6.0).hover(SOFT);
                line.click(Message::AddZone(id.into(), zone.clone())).label(&name)
            })
        });
        let mut found: Vec<_> = found.collect();
        if found.is_empty() {
            found.push(text("No places match that.").dim());
        }
        vec![search, column(found).gap(0.0).at_most(360.0).grow().scrolls("found zones")]
    }
}

/// Something to fill in, with its name above it.
fn field(name: &str, control: Element<Message>) -> Element<Message> {
    column([text(name).font_size(12.0).dim(), control]).gap(4.0)
}

/// One of a few.
fn choice(name: &str, is_chosen: bool, message: FormMessage) -> Element<Message> {
    let choice = button(name, Message::Form(message)).role(Role::Radio(is_chosen)).grow();
    if is_chosen { choice.back(theme().accent).hover(theme().accent).color(theme().on_accent) } else { choice }
}

impl Form {
    fn view(&self) -> Vec<Element<Message>> {
        let custom = &self.custom;
        let kinds = KINDS.iter().map(|kind| choice(kind.name, kind.id == custom.kind, FormMessage::Kind(kind.id)));
        let sizes = Size::ALL.map(|(size, _, name)| choice(name, size == custom.size, FormMessage::Size(size)));
        let kind = KINDS.iter().find(|kind| kind.id == custom.kind).unwrap_or(&KINDS[0]);
        let name = input(&custom.name, "My widget", |name| Message::Form(FormMessage::Name(name))).label("Name").longest(60);
        let fields = kind.fields.iter().map(|(id, label, example)| {
            let value = custom.get(id);
            let control = if *id == "date" {
                let day = Day::parse(value).unwrap_or(Day(i64::MIN / 2));
                let pick = |day: Day| Message::Form(FormMessage::Field("date", day.text()));
                let month = calendar::month(self.month, day, 28.0, |month| Message::Form(FormMessage::Month(month)), Some(&pick));
                month.pad(12.0, 10.0).round(8.0).line(theme().line)
            } else {
                let change = move |value| Message::Form(FormMessage::Field(id, value));
                let control = input(value, example, change).label(*label).key(&format!("field {id}"));
                if ["links", "text"].contains(&kind.id) { control.many_lines(5) } else { control.longest(2000) }
            };
            field(label, control)
        });
        let store = if custom.id.is_empty() { "Add widget" } else { "Save" };
        let inside: Vec<_> = [
            field("Type", row(kinds.collect::<Vec<_>>())),
            note(kind.about),
            row([field("Name", name).grow(), field("Size", row(sizes)).width(230.0)]).gap(12.0),
        ]
        .into_iter()
        .chain(fields)
        .collect();
        vec![
            column(inside).gap(10.0).pads([2.0, 2.0, 12.0, 2.0]).grow().scrolls("form"),
            row([words(&self.error).color(BAD).role(Role::Status).grow(), main_button(store, Message::Form(FormMessage::Store))]),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shares_widgets_as_files() {
        let config = vec![("url".into(), "https://a.example/x".into()), ("path".into(), "a.b".into())];
        let own = Custom { id: "1".into(), name: "My: value!".into(), size: Size::Wide, kind: "value".into(), config, html: None, json: Value::Null };
        let (name, text) = write_file(&own);
        assert_eq!(name, "My value.widget.json");
        assert_eq!(read_file(&text).unwrap(), Custom { id: String::new(), ..own });
        assert!(read_file("{}").unwrap_err().contains("isn’t a widget file"));
        let old = r#"{"taskbarWidget":1,"name":"x","size":"small","kind":"code","html":"<b>"}"#;
        assert!(read_file(old).unwrap_err().contains("made for the web"));
        assert!(read_file(&text.replace("\"value\"", "\"other\"")).is_err());
    }

    #[test]
    fn checks_what_is_filled_in() {
        let with = |kind: &str, field: &str, value: &str| Custom {
            id: String::new(),
            name: String::new(),
            size: Size::Small,
            kind: kind.into(),
            config: vec![(field.into(), value.into())],
            html: None,
            json: Value::Null,
        };
        assert!(check(&with("links", "links", "A, https://a.example\nhttp://b.example")).is_ok());
        assert!(check(&with("links", "links", "A, javascript:alert(1)")).is_err());
        assert!(check(&with("countdown", "date", "2027-02-30")).is_err());
        assert!(check(&with("value", "url", "http://a.example")).is_err());
        assert!(check(&with("value", "url", "https://a.example")).is_ok());
        assert!(!is_web("https://") && !is_web("https://a b") && !is_web("file:///c:/x"));
    }
}
