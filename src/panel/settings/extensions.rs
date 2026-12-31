//! The extensions and the widgets with a script that are here, and those in the catalogs.

use super::{Message as Outer, Part, boxed, name_row, named, setting};
use crate::cards::script::installed;
use crate::cards::value::Value;
use crate::start::catalog;
use crate::start::extensions::{self, Extension};
use crate::ui::host::Ui;
use crate::ui::*;
use std::sync::Arc;

type Did = Result<(), String>;

#[derive(Clone)]
pub enum Message {
    Found(Arc<Vec<Extension>>, Vec<Value>),
    Turn(String, bool),
    TurnSetting(String, String, bool),
    Folder(String),
    /// With its name.
    Remove(String, String),
    Name(String),
    Create,
    /// Opens or closes the catalog.
    Catalog,
    LookInCatalog,
    Offers(Result<Vec<Value>, String>),
    /// With its name, and whether it's an update.
    Install(String, String, bool),
    Installed(String, bool, Did),
    WidgetCatalog,
    LookForWidgets,
    WidgetOffers(Result<Vec<Value>, String>),
    /// With the package that was agreed to.
    InstallWidget(Box<Value>, String),
    /// What it can do, if that still has to be agreed to.
    WidgetInstalled(Box<Value>, Result<Option<Value>, String>),
    RemoveWidget(String, String),
}

impl From<Message> for Outer {
    fn from(message: Message) -> Self {
        Outer::Extensions(message)
    }
}

/// What's in a catalog, once someone wants to see that.
type Shelf = Option<Option<Result<Vec<Value>, String>>>;

pub struct Extensions {
    all: Arc<Vec<Extension>>,
    widgets: Vec<Value>,
    is_loaded: bool,
    shelf: Shelf,
    widget_shelf: Shelf,
    /// The id of what's being installed.
    installing: Option<String>,
    /// The key of a widget, and what it asks for.
    question: Option<(String, Value)>,
    name: String,
}

fn text_of(value: &Value, name: &str) -> String {
    value.get(name).text().to_string()
}

/// With its version and who it's from.
fn title(name: &str, version: &str, author: &str) -> Element<Outer> {
    let by = if author.is_empty() { String::new() } else { format!("by {author}") };
    let more = [version, &by].into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join(" ");
    row([text(name).font_size(14.0), text(more).font_size(12.0).dim().grow()]).gap(10.0).align(Align::End)
}

fn lines(all: impl IntoIterator<Item = String>) -> Vec<Element<Outer>> {
    all.into_iter().filter(|line| !line.is_empty()).map(note).collect()
}

/// A command as it's typed.
fn command(keyword: &str, title: &str) -> String {
    if keyword.is_empty() { title.into() } else { format!("{keyword} – {}", title.replace("{query}", "…")) }
}

fn about(description: &str, commands: Vec<String>, widgets: Vec<String>) -> Vec<Element<Outer>> {
    let widgets = if widgets.is_empty() { String::new() } else { format!("Widgets: {}", widgets.join(" · ")) };
    lines([description.to_string(), commands.join(" · "), widgets, "Full access to your PC".into()])
}

fn item(head: Vec<Element<Outer>>, buttons: Vec<Element<Outer>>) -> Element<Outer> {
    row(std::iter::once(column(head).gap(2.0).grow()).chain(buttons).collect::<Vec<_>>()).gap(10.0)
}

impl Extensions {
    pub fn new(ui: &mut Ui<Outer>) -> Self {
        let new = Self {
            all: Arc::default(),
            widgets: Vec::new(),
            is_loaded: false,
            shelf: None,
            widget_shelf: None,
            installing: None,
            question: None,
            name: String::new(),
        };
        new.look(ui);
        new
    }

    /// For what's here.
    pub fn look(&self, ui: &mut Ui<Outer>) {
        ui.run_last("extensions", || Message::Found(extensions::all().into(), installed::list()).into());
    }

    fn did(&self, did: Did, ui: &mut Ui<Outer>) {
        ui.check(did);
        self.look(ui);
    }

    fn look_in_shelves(&mut self, ui: &mut Ui<Outer>) {
        if self.shelf.is_some() {
            self.update(Message::LookInCatalog, ui);
        }
        if self.widget_shelf.is_some() {
            self.update(Message::LookForWidgets, ui);
        }
    }

    pub fn update(&mut self, message: Message, ui: &mut Ui<Outer>) {
        match message {
            Message::Found(all, widgets) => (self.all, self.widgets, self.is_loaded) = (all, widgets, true),
            Message::Turn(id, is_on) => self.did(extensions::set_enabled(&id, is_on), ui),
            Message::TurnSetting(id, setting, is_on) => self.did(extensions::set_setting(&id, &setting, is_on), ui),
            Message::Folder(id) => {
                ui.check(extensions::show_folder(&id));
            }
            Message::Remove(id, name) => {
                if ui.check(catalog::remove(&id)).is_some() {
                    ui.toast(format!("{name} is in the Recycle Bin."));
                }
                self.look(ui);
                self.look_in_shelves(ui);
            }
            Message::Name(name) => self.name = name,
            Message::Create => {
                if self.name.trim().is_empty() {
                    return ui.focus("extension");
                }
                let created = extensions::create(self.name.trim()).and_then(|id| extensions::show_folder(&id));
                if created.is_ok() {
                    self.name.clear();
                }
                self.did(created, ui);
            }
            Message::Catalog if self.shelf.is_some() => self.shelf = None,
            Message::Catalog => {
                self.shelf = Some(None);
                self.update(Message::LookInCatalog, ui);
            }
            Message::LookInCatalog => ui.run_last("catalog", || {
                let read = |json: String| Value::parse(&json).map(|list| list.list().to_vec()).unwrap_or_default();
                Message::Offers(catalog::list().map(read)).into()
            }),
            Message::Offers(offers) => {
                if let Some(shelf) = &mut self.shelf {
                    *shelf = Some(offers);
                }
            }
            Message::Install(id, name, is_update) => {
                self.installing = Some(id.clone());
                ui.run(move || Message::Installed(name, is_update, catalog::install(&id)).into());
            }
            Message::Installed(name, is_update, did) => {
                self.installing = None;
                if ui.check(did).is_some() {
                    let what = if is_update { "is up to date" } else { "is installed and turned on" };
                    ui.toast(format!("{name} {what}."));
                }
                self.look(ui);
                self.look_in_shelves(ui);
            }
            Message::WidgetCatalog if self.widget_shelf.is_some() => (self.widget_shelf, self.question) = (None, None),
            Message::WidgetCatalog => {
                self.widget_shelf = Some(None);
                self.update(Message::LookForWidgets, ui);
            }
            Message::LookForWidgets => {
                self.question = None;
                ui.run_last("widget catalog", || Message::WidgetOffers(installed::offers()).into());
            }
            Message::WidgetOffers(offers) => {
                if let Some(shelf) = &mut self.widget_shelf {
                    *shelf = Some(offers);
                }
            }
            Message::InstallWidget(widget, agreed) => {
                let key = text_of(&widget, "key");
                self.installing = Some(key.clone());
                ui.run(move || Message::WidgetInstalled(widget, installed::install(&key, &agreed)).into());
            }
            Message::WidgetInstalled(widget, result) => {
                self.installing = None;
                self.question = None;
                match result {
                    // What it can do, before anything of it is here.
                    Ok(Some(question)) => self.question = Some((text_of(&widget, "key"), question)),
                    Ok(None) => {
                        let is_update = widget.get("state").text() == "update";
                        let what = if is_update { "is up to date" } else { "is in Add widget" };
                        ui.toast(format!("{} {what}.", widget.get("title").text()));
                        self.look(ui);
                        self.look_in_shelves(ui);
                    }
                    Err(error) => {
                        ui.toast(error);
                        self.look_in_shelves(ui);
                    }
                }
            }
            Message::RemoveWidget(name, title) => {
                if ui.check(installed::remove(&name)).is_some() {
                    ui.toast(format!("{title} is in the Recycle Bin."));
                }
                self.look(ui);
                self.look_in_shelves(ui);
            }
        }
    }

    #[cfg(test)]
    pub fn show_for_test(&mut self, offer: Value, question: Value) {
        self.question = Some((text_of(&offer, "key"), question));
        self.widget_shelf = Some(Some(Ok(vec![offer])));
    }

    pub fn parts(&self) -> Vec<Part> {
        let small = |text: &str| Part::Other(note(text).pads([0.0, 0.0, 0.0, 6.0]));
        let part = |title: &str| Part::Other(heading(title, 13.0).pads([0.0, 14.0, 0.0, 2.0]));
        let found = |element: Element<Outer>| Part::Setting(element, "");
        let none = |what: &str| Part::Other(boxed(vec![words(what).font_size(14.0).dim()]));
        let folder = button("Open folder", Message::Folder(String::new()).into());

        let mut parts = vec![small("Extensions add commands to the start menu, and widgets. Only turn on those you trust.")];
        parts.extend(self.all.iter().map(|one| found(self.extension(one))));
        if self.all.is_empty() && self.is_loaded {
            parts.push(none("None yet. Find one in the catalog, or make your own."));
        }
        parts.push(part("Widgets"));
        parts.push(small("These only get what they ask for. Open them with Add widget, in the widgets panel."));
        parts.extend(self.widgets.iter().map(|one| found(widget(one))));
        if self.widgets.is_empty() && self.is_loaded {
            parts.push(none("None yet."));
        }
        let browse = if self.widget_shelf.is_some() { "Close" } else { "Browse widgets" };
        let browse = main_button(browse, Message::WidgetCatalog.into());
        parts.push(Part::Setting(setting("Widget catalog", "Reviewed by Driftglass", browse), "install download widgets"));
        parts.extend(shelf(&self.widget_shelf, "There are none yet.", Message::LookForWidgets, |one| self.widget_offer(one)));

        parts.push(part("More extensions"));
        let browse = if self.shelf.is_some() { "Close catalog" } else { "Browse catalog" };
        let browse = main_button(browse, Message::Catalog.into());
        parts.push(Part::Setting(
            setting("Catalog", "Approved extensions, each from its own home on GitHub", browse),
            "install download plugins",
        ));
        parts.extend(shelf(&self.shelf, "There are none yet.", Message::LookInCatalog, |one| self.offer(one)));
        let make = ("Make your own", "Starts with a working example");
        let change = |name| Message::Name(name).into();
        parts.push(found(name_row(make, ("extension", &self.name), "Create", change, Message::Create.into())));
        parts.push(found(setting("Extensions folder", "Where they’re all kept", folder)));
        parts
    }

    fn extension(&self, one: &Extension) -> Element<Outer> {
        let commands = one.commands.iter().map(|one| command(&one.keyword, &one.title)).collect();
        let widgets = one.widgets.iter().map(|one| one.title.clone()).collect();
        let errors = one.errors.iter().map(|error| note(error).color(BAD));
        let mut head = vec![title(&one.name, &one.version, &one.author)];
        head.extend(about(&one.description, commands, widgets));
        head.extend(errors);
        let (id, name) = (&one.id, &one.name);
        let turn = row([switch(one.enabled)]).round(10.0).click(Message::Turn(id.clone(), !one.enabled).into());
        let edit = plain_button("Edit", Message::Folder(id.clone()).into()).dim();
        let remove = plain_button("Remove", Message::Remove(id.clone(), name.clone()).into()).dim();
        let head = item(head, vec![
            edit.label(format!("Open the folder of {name}")).tip("Open its folder, to edit it"),
            remove.label(format!("Remove {name}")).tip("Move it to the Recycle Bin"),
            turn.role(Role::Switch(one.enabled)).label(name),
        ]);
        // Its extra features. They do nothing while the extension is off.
        let settings = one.settings.iter().filter(|_| one.enabled).map(|setting| {
            let row = row([named(&setting.title, &setting.detail), switch(setting.on)]).gap(12.0);
            let message = Message::TurnSetting(id.clone(), setting.id.clone(), !setting.on);
            let row = row.click(message.into()).role(Role::Switch(setting.on)).label(format!("{name}: {}", setting.title));
            column([column([]).height(1.0).back(theme().line), row]).gap(10.0)
        });
        boxed(std::iter::once(head).chain(settings).collect())
    }

    /// One in the catalog of extensions.
    fn offer(&self, one: &Value) -> Element<Outer> {
        let (id, name) = (text_of(one, "id"), text_of(one, "name"));
        let commands = one.get("commands").list().iter().map(|one| command(one.get("keyword").text(), one.get("title").text()));
        let widgets = one.get("widgets").list().iter().map(|one| text_of(one, "title"));
        let mut head = vec![title(&name, one.get("version").text(), one.get("author").text())];
        head.extend(about(one.get("description").text(), commands.collect(), widgets.collect()));
        // As it was in the approved commit, which is what gets installed.
        let repo = one.get("repo").text();
        let home = format!("https://github.com/{repo}/tree/{}/{}", one.get("commit").text(), one.get("folder").text());
        let source = plain_button("Source ↗", Outer::Open(home)).dim();
        let source = source.label(format!("See where {name} comes from")).tip(format!("{repo} on GitHub"));
        let state = one.get("state").text();
        let action = match state {
            "yours" => note("Name in use").tip("You have your own extension in a folder with this name"),
            "installed" => note("Installed"),
            _ => {
                let is_update = state == "update";
                let install = self.install_button(is_update, &id, Message::Install(id.clone(), name.clone(), is_update));
                let install = install.label(format!("{} {name}", if is_update { "Update" } else { "Install" }));
                if is_update { install.tip("Replaces changes you made to its files") } else { install }
            }
        };
        boxed(vec![item(head, vec![source, action])])
    }

    fn install_button(&self, is_update: bool, id: &str, message: Message) -> Element<Outer> {
        let is_busy = self.installing.as_deref() == Some(id);
        let label = match (is_update, is_busy) {
            (false, false) => "Install",
            (false, true) => "Installing…",
            (true, false) => "Update",
            (true, true) => "Updating…",
        };
        main_button(label, message.into()).disabled(self.installing.is_some())
    }

    /// One in the catalog of widgets.
    fn widget_offer(&self, one: &Value) -> Element<Outer> {
        let (key, name, state) = (text_of(one, "key"), text_of(one, "title"), one.get("state").text());
        let is_update = state == "update";
        let publisher = one.get("publisher").get("name").text();
        let head = [title(&name, one.get("version").text(), publisher)];
        let head = head.into_iter().chain(lines([text_of(one, "description")])).collect();
        let from = one.get("source");
        let folder: Vec<String> = from.get("folder").text().split('/').map(encode).collect();
        let home = format!("https://github.com/{}/tree/{}/{}", from.get("repository").text(), from.get("commit").text(), folder.join("/"));
        let source = plain_button("Source ↗", Outer::Open(home)).dim().label(format!("See where {name} comes from"));
        let question = self.question.as_ref().filter(|(other, _)| *other == key).map(|(_, question)| question);
        let install = |agreed: &str| {
            let button = self.install_button(is_update, &key, Message::InstallWidget(Box::new(one.clone()), agreed.into()));
            button.label(format!("{} {name}", if is_update { "Update" } else { "Install" }))
        };
        let action = match state {
            "installed" => note("Installed"),
            "newer" => note("You have a newer version"),
            _ => install("").disabled(question.is_some() || self.installing.is_some()),
        };
        let head = item(head, vec![source, action]);
        let asks = question.map(|question| {
            let all = question.get("lines").list();
            let can = (!all.is_empty()).then(|| note(if is_update { "The new version can:" } else { "It can:" }));
            let lines = all.iter().map(|line| {
                let new = if line.get("isNew").is_true() { " (new)" } else { "" };
                let detail = line.get("detail").text();
                let what = words(format!("• {}{new}", line.get("what").text())).font_size(14.0);
                Some(column(some([Some(what), (!detail.is_empty()).then(|| note(detail))])).gap(1.0))
            });
            let last = question.get("note").text();
            let last = (!last.is_empty()).then(|| words(last).font_size(14.0));
            let buttons = row([install(question.get("package").text()), button("Not now", Message::LookForWidgets.into())]);
            column(some(std::iter::once(can).chain(lines).chain([last, Some(buttons)]))).gap(5.0)
        });
        boxed(some([Some(head), asks]))
    }
}

/// A part of an address.
fn encode(part: &str) -> String {
    let is_plain = |byte: u8| byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte);
    part.bytes().map(|byte| if is_plain(byte) { (byte as char).to_string() } else { format!("%{byte:02X}") }).collect()
}

fn shelf(shelf: &Shelf, none: &str, again: Message, draw: impl Fn(&Value) -> Element<Outer>) -> Vec<Part> {
    let say = |what: &str| vec![Part::Other(boxed(vec![words(what).font_size(14.0).dim()]))];
    match shelf {
        None => Vec::new(),
        Some(None) => say("Loading…"),
        Some(Some(Err(error))) => vec![Part::Other(setting(error, "", button("Try again", again.into())))],
        Some(Some(Ok(all))) if all.is_empty() => say(none),
        Some(Some(Ok(all))) => all.iter().map(|one| Part::Setting(draw(one), "")).collect(),
    }
}

/// One that's here. It can't do more than it says.
fn widget(one: &Value) -> Element<Outer> {
    let (folder, name, error) = (text_of(one, "name"), text_of(one, "title"), one.get("error").text());
    let name = if name.is_empty() { folder.clone() } else { name };
    let head = if error.is_empty() {
        let level = match one.get("level").text() {
            "own" => "Development, made on this PC",
            "catalog" => "Reviewed by Driftglass",
            _ => "Not reviewed by Driftglass",
        };
        let needs = one.get("needs").list().iter().map(|need| need.text()).collect::<Vec<_>>().join(" · ");
        let title = title(&name, one.get("version").text(), one.get("publisher").text());
        std::iter::once(title).chain(lines([text_of(one, "description"), level.into(), needs])).collect()
    } else {
        vec![text(&name).font_size(14.0), note(error).color(BAD)]
    };
    let remove = plain_button("Remove", Message::RemoveWidget(folder, name.clone()).into()).dim();
    let remove = remove.label(format!("Remove {name}")).tip("Moves it to the Recycle Bin, and forgets its settings");
    boxed(vec![item(head, vec![remove])])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_have_no_odd_characters() {
        assert_eq!(encode("my widget?#é"), "my%20widget%3F%23%C3%A9");
        assert_eq!(command("gh", "Search {query} on GitHub"), "gh – Search … on GitHub");
    }
}
