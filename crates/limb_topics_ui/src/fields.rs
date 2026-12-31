//! The fields of a topic and of one answer: names, languages and texts.

use egui::{
    Align, Button, CentralPanel, Color32, FontId, Label, Layout, Panel, PopupCloseBehavior,
    RichText, ScrollArea, TextBuffer, TextEdit, TextFormat, TextStyle, Ui,
    containers::menu::{MenuButton, MenuConfig},
    text::LayoutJob,
};
use limb_gameplay::Expr;
use limb_topics::{Answer, Catalog, Keys, Kind, Linker, Place, Target, Text, Topics};

use crate::{
    Editor, Part, Request, Section,
    describe::{EMPTY, cut},
    error_color,
    layout::{Window, fold_button},
    pick::{Choice, Pick},
    severity_color, text_field, warning_color,
};

/// Room for the longest label, so fields of all parts stand in one line.
pub const LABEL: f32 = 76.0;

/// A click into one of the fields must not close the menu they are in.
fn fields_menu<'a>(text: impl egui::IntoAtoms<'a>) -> MenuButton<'a> {
    let config = MenuConfig::new().close_behavior(PopupCloseBehavior::CloseOnClickOutside);
    MenuButton::new(text).config(config)
}

impl Editor {
    /// The languages a text is shown in.
    pub(crate) fn languages(&self) -> Vec<String> {
        let second = self.second.iter();
        std::iter::once(&self.language)
            .chain(second)
            .cloned()
            .collect()
    }

    /// The name of what is chosen in the first list.
    pub(crate) fn head_ui(&mut self, ui: &mut Ui, topics: &mut Topics, catalog: &Catalog) {
        ui.add_space(4.0);
        match self.section {
            // The topic is the first row below.
            Section::Dialogue => {}
            Section::Journal => self.quest_head_ui(ui, topics, catalog),
            Section::People => self.people_head_ui(ui, topics, catalog),
        }
        ui.add_space(2.0);
    }

    /// The topic itself: what it is called, and what is said about it.
    fn topic_ui(&mut self, ui: &mut Ui, topics: &mut Topics, catalog: &Catalog) {
        let Some(topic) = topics.topic(&self.topic).cloned() else {
            return;
        };
        match topic.kind {
            Kind::Greeting => {
                ui.heading("Greetings");
                ui.weak("Every conversation begins with one of them");
            }
            Kind::Call => {
                ui.heading(&self.topic);
                ui.weak("A script asks for it by this name");
            }
            Kind::Topic => {
                for language in self.languages() {
                    self.name_ui(ui, topics, &topic.name, &language);
                }
                ui.horizontal(|ui| {
                    self.forms_ui(ui, topics, &topic.forms);
                    ui.weak(&self.topic).on_hover_text("ID");
                });
            }
        }
        self.mistakes_ui(ui, topics, catalog);
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            let color = Part::Then.color(ui);
            ui.label(RichText::new("Result").strong().color(color));
            if ui.button("+ Answer").clicked() {
                self.add_answer(topics);
            }
            ui.weak("The first answer that fits is said");
        });
        let mut target = None;
        ScrollArea::vertical()
            .id_salt(("topics-result", &self.topic))
            .auto_shrink(false)
            .show(ui, |ui| {
                let asked = topic.answers.iter().filter(|answer| !answer.reply);
                for (number, answer) in asked.enumerate() {
                    ui.horizontal(|ui| {
                        label(ui, &format!("Answer {}", number + 1));
                        let text = match answer.text.shown(&self.language).trim() {
                            "" => EMPTY.to_owned(),
                            text => cut(text, 90),
                        };
                        if ui.link(format!("➡ {text}")).clicked() {
                            target = Some(Target::Answer(answer.id.clone()));
                        }
                    });
                }
            });
        if let Some(target) = target {
            self.go_to_target(topics, &target);
        }
    }

    /// Problems of the topic or the answer in the fields.
    fn mistakes_ui(&mut self, ui: &mut Ui, topics: &Topics, catalog: &Catalog) {
        for problem in self.problems(topics, catalog).iter() {
            if problem.topic == self.topic
                && problem.answer.as_deref() == self.selection.main()
                && (self.translations || problem.severity != limb_topics::Severity::Translation)
            {
                let color = severity_color(ui, problem.severity);
                ui.label(RichText::new(&problem.message).color(color).small());
            }
        }
    }

    fn name_ui(&mut self, ui: &mut Ui, topics: &mut Topics, name: &Text, language: &str) {
        let mut text = name.get(language).to_owned();
        let field = TextEdit::singleline(&mut text)
            .id(ui.id().with(("topics-name", &self.topic, language)))
            .hint_text(format!("Name ({language})"))
            .font(TextStyle::Heading)
            .desired_width(f32::INFINITY);
        let field = ui.add(field);
        if field.changed() {
            let id = self.topic.clone();
            self.edit_all(topics, "Edit Name", Some("name"), |topics| {
                topics.edit_topic(&id, |topic| topic.name.set(language, text));
            });
        }
    }

    fn forms_ui(&mut self, ui: &mut Ui, topics: &mut Topics, forms: &Text) {
        let count = forms.get(&self.language).lines().count();
        let text = match count {
            0 => "Forms".to_owned(),
            count => format!("Forms {count}"),
        };
        fields_menu(text).ui(ui, |ui| {
            ui.set_width(280.0);
            ui.label(
                "A text links to the topic where it has the name, also with an ending of up to \
                 three letters. If that is not right, write every form of the name here, one in \
                 a line: then only these count.",
            );
            for language in self.languages() {
                let mut text = forms.get(&language).to_owned();
                ui.weak(&language);
                let field = TextEdit::multiline(&mut text).desired_rows(4);
                if ui.add(field.desired_width(f32::INFINITY)).changed() {
                    let id = self.topic.clone();
                    self.edit_all(topics, "Edit Forms", Some("forms"), |topics| {
                        topics.edit_topic(&id, |topic| topic.forms.set(&language, text));
                    });
                }
            }
        });
    }

    fn languages_ui(&mut self, ui: &mut Ui, catalog: &Catalog) {
        if catalog.languages.len() < 2 {
            return;
        }
        for language in &catalog.languages {
            let main = self.language == *language;
            let second = self.second.as_ref() == Some(language);
            let button = Button::selectable(main || second, language);
            let hint = "The language of texts. With Ctrl it is shown next to the other one";
            let response = ui.add(button).on_hover_text(hint);
            if response.clicked() {
                if !ui.input(|input| input.modifiers.command) {
                    self.language.clone_from(language);
                    self.second = None;
                } else if second {
                    self.second = None;
                } else if !main {
                    self.second = Some(language.clone());
                }
            }
        }
    }

    /// The table of values that texts can use as `{ $name }`.
    fn values_ui(&mut self, ui: &mut Ui, topics: &mut Topics) {
        fields_menu("Values").ui(ui, |ui| {
            ui.set_width(330.0);
            ui.label("A text can use these as { $name }. Each is an expression.");
            let mut args: Vec<(String, String)> = topics.args.clone().into_iter().collect();
            let mut changed = false;
            let mut gone = None;
            for (at, (name, source)) in args.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    ui.add_sized([90.0, 20.0], Label::new(format!("${name}")));
                    let color = Expr::parse(source).err().map(|_| error_color(ui));
                    let field = TextEdit::singleline(source).font(TextStyle::Monospace);
                    let field = field.text_color_opt(color).desired_width(180.0);
                    changed |= ui.add(field).changed();
                    if ui.small_button("x").clicked() {
                        gone = Some(at);
                    }
                });
            }
            if let Some(at) = gone {
                args.remove(at);
                changed = true;
            }
            let id = ui.id().with("topics-new-value");
            let mut name: String = ui.data(|data| data.get_temp(id)).unwrap_or_default();
            ui.horizontal(|ui| {
                ui.add(
                    TextEdit::singleline(&mut name)
                        .hint_text("New name")
                        .desired_width(90.0),
                );
                let plain = |c: char| c.is_ascii_alphanumeric() || c == '_';
                let good = name.starts_with(|c: char| c.is_ascii_alphabetic())
                    && name.chars().all(plain)
                    && !args.iter().any(|(it, _)| *it == name);
                if ui.add_enabled(good, Button::new("Add")).clicked() {
                    args.push((std::mem::take(&mut name), "speaker.name".to_owned()));
                    changed = true;
                }
            });
            ui.data_mut(|data| data.insert_temp(id, name));
            if changed {
                self.edit_all(topics, "Edit Values", Some("values"), |topics| {
                    topics.args = args.into_iter().collect();
                });
            }
        });
    }

    /// The graph, and below it the text and the result.
    pub(crate) fn write_ui(
        &mut self,
        ui: &mut Ui,
        topics: &mut Topics,
        catalog: &Catalog,
        keys: &Keys,
    ) {
        let height = ui.available_height();
        Panel::top(ui.id().with("topics-graph"))
            .resizable(true)
            .default_size(height * 0.48)
            .size_range(90.0..=(height - 110.0).max(100.0))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.strong("Graph");
                    self.graph_head_ui(ui);
                    if let Some(refusal) = self.refusal {
                        ui.colored_label(warning_color(ui), refusal);
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if fold_button(ui, "⏶") {
                            self.windows.set(Window::Write, false);
                        }
                    });
                });
                self.graph_ui(ui, topics, catalog, keys);
            });
        CentralPanel::default().show(ui, |ui| {
            let text = if self.on_entry {
                "Journal entry"
            } else {
                "Text"
            };
            ui.horizontal(|ui| {
                ui.strong(text);
                self.languages_ui(ui, catalog);
                self.values_ui(ui, topics);
            });
            self.fields_ui(ui, topics, catalog, keys);
        });
    }

    fn fields_ui(&mut self, ui: &mut Ui, topics: &mut Topics, catalog: &Catalog, keys: &Keys) {
        if self.on_entry {
            ScrollArea::vertical()
                .id_salt("topics-entry-fields")
                .auto_shrink(false)
                .show(ui, |ui| {
                    self.entry_text_ui(ui, topics, catalog);
                    part_head(ui, Part::Then, "Written by");
                    self.entry_result_ui(ui, topics, catalog);
                });
            return;
        }
        if self.on_topic() {
            return self.topic_ui(ui, topics, catalog);
        }
        let Some(answer) = self.answer(topics).cloned() else {
            ui.weak(match self.npc {
                Some(_) => "They have nothing to say yet",
                None => "No answer asks for them. The graph can add one",
            });
            return;
        };
        // A long text leaves room for the result.
        ScrollArea::vertical()
            .id_salt("topics-text")
            .max_height((ui.available_height() * 0.5).max(60.0))
            .auto_shrink([false, true])
            .show(ui, |ui| self.text_ui(ui, topics, catalog, &answer));
        self.then_head_ui(ui, topics, catalog, keys, &answer);
        // Something could be added just now.
        let Some(answer) = self.answer(topics).cloned() else {
            return;
        };
        let mut area = ScrollArea::vertical()
            .id_salt(("topics-result", &answer.id))
            .auto_shrink(false);
        if let Some(offset) = self.result_offset.take() {
            area = area.vertical_scroll_offset(offset);
        }
        area.show(ui, |ui| {
            self.then_ui(ui, topics, catalog, keys, &answer);
            self.sound_ui(ui, topics, catalog, &answer);
            ui.add_space(8.0);
        });
    }

    fn text_ui(&mut self, ui: &mut Ui, topics: &mut Topics, catalog: &Catalog, answer: &Answer) {
        let languages = self.languages();
        // A call is no conversation, so it has no links.
        let called = topics
            .topic(&self.topic)
            .is_some_and(|topic| topic.kind == Kind::Call);
        for language in &languages {
            if languages.len() > 1 {
                ui.weak(language);
            }
            let linker = (!called).then(|| self.linker(topics, language));
            let mut text = answer.text.get(language).to_owned();
            let mut layouter = |ui: &Ui, text: &dyn TextBuffer, width: f32| {
                let job = highlight(ui, text.as_str(), linker.as_deref(), width);
                ui.fonts_mut(|fonts| fonts.layout_job(job))
            };
            let other = answer.text.shown(language);
            let field = TextEdit::multiline(&mut text)
                .id(text_field(&answer.id, language))
                .hint_text(if other.is_empty() {
                    "What is said"
                } else {
                    other
                })
                .desired_rows(2)
                .desired_width(f32::INFINITY)
                .layouter(&mut layouter);
            let field = ui.add(field);
            self.focus_new(&field);
            if field.changed() {
                self.edit(topics, "Edit Text", Some("text"), |answer| {
                    answer.text.set(language, text);
                });
            }
        }
        let mut links: Vec<String> = Vec::new();
        let linker = self.linker(topics, &languages[0]);
        let found = linker.find(answer.text.get(&self.language));
        for link in found.into_iter().filter(|_| !called) {
            if link.topic != self.topic && !links.contains(&link.topic) {
                links.push(link.topic);
            }
        }
        if !links.is_empty() {
            let mut target = None;
            ui.horizontal_wrapped(|ui| {
                ui.weak("Names");
                for id in links {
                    if ui.link(self.names(topics, catalog).topic(&id)).clicked() {
                        target = Some(id);
                    }
                }
            });
            if target.is_some() {
                let place = Place {
                    topic: target,
                    ..Place::default()
                };
                self.go_to(topics, &place);
            }
        }
        self.mistakes_ui(ui, topics, catalog);
    }

    fn sound_ui(&mut self, ui: &mut Ui, topics: &mut Topics, catalog: &Catalog, answer: &Answer) {
        if catalog.sounds.is_empty() && answer.sound.is_none() {
            return;
        }
        ui.horizontal(|ui| {
            label(ui, "Sound");
            let picked = Pick {
                salt: "topics-sound",
                current: answer.sound.as_deref(),
                blank: Some("none"),
                width: 240.0,
                free: true,
            }
            .show(ui, catalog.sounds.iter().map(|path| Choice::plain(path)));
            if let Some(sound) = picked {
                self.edit(topics, "Edit Sound", None, |answer| answer.sound = sound);
            }
            if let Some(sound) = &answer.sound
                && ui.button("Play").clicked()
            {
                self.requests.push(Request::Play(sound.clone()));
            }
        });
    }
}

pub fn part_head(ui: &mut Ui, part: Part, text: &str) {
    ui.add_space(6.0);
    let color = part.color(ui);
    ui.label(RichText::new(text).strong().color(color));
}

pub fn label(ui: &mut Ui, text: &str) {
    ui.scope(|ui| {
        ui.set_width(LABEL);
        ui.add(Label::new(text).truncate());
    });
}

/// A text with its links and its `{ values }` in other colors.
pub fn highlight(ui: &Ui, text: &str, linker: Option<&Linker>, width: f32) -> LayoutJob {
    let font: FontId = TextStyle::Body.resolve(ui.style());
    let format = |color: Color32| TextFormat::simple(font.clone(), color);
    let plain = format(ui.visuals().text_color());
    let value = format(Part::When.color(ui));
    let mut marks: Vec<_> = linker
        .map(|linker| linker.find(text))
        .unwrap_or_default()
        .into_iter()
        .map(|link| (link.range, format(ui.visuals().hyperlink_color)))
        .collect();
    let mut from = 0;
    while let Some(open) = text[from..].find('{').map(|at| at + from) {
        let end = text[open..]
            .find('}')
            .map_or(text.len(), |at| open + at + 1);
        marks.retain(|(range, _)| range.end <= open || range.start >= end);
        marks.push((open..end, value.clone()));
        from = end;
    }
    marks.sort_by_key(|(range, _)| range.start);
    let mut job = LayoutJob::default();
    job.wrap.max_width = width;
    let mut at = 0;
    for (range, format) in marks {
        job.append(&text[at..range.start], 0.0, plain.clone());
        job.append(&text[range.clone()], 0.0, format);
        at = range.end;
    }
    job.append(&text[at..], 0.0, plain);
    job
}
