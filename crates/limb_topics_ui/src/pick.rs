//! A drop-down list for many names: type to narrow it down.

use egui::{
    Align, Button, ComboBox, Id, Key, Modifiers, PopupCloseBehavior, RichText, ScrollArea,
    TextEdit, Ui,
};

use crate::describe::cut;

const POPUP_WIDTH: f32 = 260.0;
const POPUP_HEIGHT: f32 = 260.0;

/// One line of the list.
#[derive(Clone, Copy)]
pub struct Choice<'a> {
    pub id: &'a str,
    /// A name next to the ID. Typing finds it as well.
    pub note: &'a str,
}

impl<'a> Choice<'a> {
    pub fn plain(id: &'a str) -> Self {
        Self { id, note: "" }
    }
}

pub struct Pick<'a> {
    pub salt: &'a str,
    pub current: Option<&'a str>,
    /// The first line, which clears the field.
    pub blank: Option<&'a str>,
    pub width: f32,
    /// Whether an ID that is not in the list can be entered.
    pub free: bool,
}

#[derive(Clone, Default)]
struct Typed {
    query: String,
    cursor: usize,
}

impl Pick<'_> {
    /// Returns what the user picked: an ID, or None for the blank line.
    pub fn show<'o>(
        self,
        ui: &mut Ui,
        choices: impl IntoIterator<Item = Choice<'o>>,
    ) -> Option<Option<String>> {
        let memory = ui.id().with((self.salt, "typed"));
        let shown = self.current.or(self.blank).unwrap_or_default();
        let combo = ComboBox::from_id_salt(self.salt)
            .selected_text(shown)
            .width(self.width)
            .height(POPUP_HEIGHT)
            .truncate()
            .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
            .show_ui(ui, |ui| self.list(ui, memory, choices));
        if let Some(name) = self.current {
            combo.response.on_hover_text(name);
        }
        let closed = combo.inner.is_none();
        let picked = combo.inner.flatten();
        if closed || picked.is_some() {
            ui.data_mut(|data| data.remove::<Typed>(memory));
        }
        picked
    }

    fn list<'o>(
        &self,
        ui: &mut Ui,
        memory: Id,
        choices: impl IntoIterator<Item = Choice<'o>>,
    ) -> Option<Option<String>> {
        ui.set_width(POPUP_WIDTH.max(self.width));
        let typed: Option<Typed> = ui.data(|data| data.get_temp(memory));
        let opened = typed.is_none();
        let mut typed = typed.unwrap_or_default();

        let field = ui.add(
            TextEdit::singleline(&mut typed.query)
                .hint_text("Type to find")
                .desired_width(f32::INFINITY),
        );
        if opened {
            field.request_focus();
        }
        if field.changed() {
            typed.cursor = 0;
        }

        let query = typed.query.trim().to_lowercase();
        let all = choices.into_iter();
        let found: Vec<Choice<'_>> = all
            .filter(|choice| {
                query.is_empty()
                    || choice.id.to_lowercase().contains(&query)
                    || choice.note.to_lowercase().contains(&query)
            })
            .collect();
        // The blank line first, then what the list has. A new ID comes last, so
        // Enter takes the closest known one.
        let blank = self.blank.is_some() && query.is_empty();
        let known = |choice: &Choice<'_>| choice.id.to_lowercase() == query;
        let entered = self.free && !query.is_empty() && !found.iter().any(known);
        let extra = usize::from(blank);
        let total = extra + found.len() + usize::from(entered);

        let mut scroll = None;
        if opened && let Some(current) = self.current {
            let place = found.iter().position(|choice| choice.id == current);
            typed.cursor = place.map_or(0, |place| place + extra);
            scroll = Some(Align::Center);
        }
        let mut enter = false;
        ui.input_mut(|input| {
            if input.consume_key(Modifiers::NONE, Key::ArrowDown) {
                typed.cursor += 1;
                scroll = Some(Align::Max);
            }
            if input.consume_key(Modifiers::NONE, Key::ArrowUp) {
                typed.cursor = typed.cursor.saturating_sub(1);
                scroll = Some(Align::Min);
            }
            enter = input.consume_key(Modifiers::NONE, Key::Enter);
        });
        typed.cursor = typed.cursor.min(total.saturating_sub(1));

        let value = |line: usize| {
            if blank && line == 0 {
                None
            } else {
                let known = found.get(line - extra);
                Some(
                    known
                        .map_or(typed.query.trim(), |choice| choice.id)
                        .to_owned(),
                )
            }
        };
        let mut picked = (enter && total > 0).then(|| value(typed.cursor));
        let height = ui.spacing().interact_size.y;
        let step = height + ui.spacing().item_spacing.y;
        let mut area = ScrollArea::vertical()
            .max_height(POPUP_HEIGHT)
            .auto_shrink([false, true]);
        if scroll == Some(Align::Center) {
            let top = typed.cursor as f32 * step - POPUP_HEIGHT / 2.0;
            area = area.vertical_scroll_offset(top.max(0.0));
        }
        area.show_rows(ui, height, total, |ui, lines| {
            if let Some(align) = scroll.filter(|align| *align != Align::Center) {
                let first = ui.min_rect().top() - lines.start as f32 * step;
                let top = first + typed.cursor as f32 * step;
                let line = egui::Rect::from_min_size(
                    egui::pos2(ui.min_rect().left(), top),
                    egui::vec2(1.0, height),
                );
                if !lines.contains(&typed.cursor) || !ui.clip_rect().contains_rect(line) {
                    ui.scroll_to_rect(line, Some(align));
                }
            }
            for line in lines {
                let (text, note) = if blank && line == 0 {
                    (self.blank.unwrap_or_default().to_owned(), "")
                } else if let Some(choice) = found.get(line - extra) {
                    (choice.id.to_owned(), choice.note)
                } else {
                    (format!("Use \"{}\"", typed.query.trim()), "")
                };
                let text = if text.is_empty() {
                    " ".to_owned()
                } else {
                    text
                };
                let response = ui
                    .horizontal(|ui| {
                        ui.set_min_width(ui.available_width());
                        let response = ui.selectable_label(line == typed.cursor, text);
                        if !note.is_empty() {
                            ui.add(egui::Label::new(egui::RichText::new(note).weak()).truncate());
                        }
                        response
                    })
                    .inner;
                if response.clicked() {
                    picked = Some(value(line));
                }
            }
        });
        if total == 0 {
            ui.weak("Nothing found");
        }
        if picked.is_some() {
            ui.close();
        }
        ui.data_mut(|data| data.insert_temp(memory, typed));
        picked
    }
}

/// A drop-down list where several lines can be ticked.
pub struct Several<'a> {
    pub salt: &'a str,
    /// What the closed list shows.
    pub text: &'a str,
    pub width: f32,
}

/// One line with a tick.
pub struct Tick {
    pub text: String,
    pub note: String,
    pub on: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Ticked {
    /// The line was ticked, or its tick was taken away.
    Turn(usize),
    New(String),
    /// Every tick was taken away.
    Clear,
}

impl Several<'_> {
    pub fn show(self, ui: &mut Ui, lines: impl FnOnce() -> Vec<Tick>) -> Option<Ticked> {
        let memory = ui.id().with((self.salt, "typed"));
        let combo = ComboBox::from_id_salt(self.salt)
            .selected_text(self.text)
            .width(self.width)
            .height(POPUP_HEIGHT + 60.0)
            .truncate()
            .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
            .show_ui(ui, |ui| ticks(ui, memory, &lines()));
        if combo.inner.is_none() {
            ui.data_mut(|data| data.remove::<String>(memory));
        }
        combo.response.on_hover_text(self.text);
        combo.inner.flatten()
    }
}

fn ticks(ui: &mut Ui, memory: Id, lines: &[Tick]) -> Option<Ticked> {
    ui.set_width(220.0);
    let mut ticked = None;
    let typed: Option<String> = ui.data(|data| data.get_temp(memory));
    let opened = typed.is_none();
    let mut typed = typed.unwrap_or_default();
    let field = ui.horizontal(|ui| {
        let some = lines.iter().any(|line| line.on);
        if ui.add_enabled(some, Button::new("any").small()).clicked() {
            ticked = Some(Ticked::Clear);
        }
        let field = TextEdit::singleline(&mut typed).hint_text("Find, or type a new one");
        let field = ui.add(field.desired_width(f32::INFINITY));
        if opened {
            field.request_focus();
        }
        field.id
    });
    let field = field.inner;
    let query = typed.trim().to_lowercase();
    let found = lines.iter().enumerate().filter(|(_, line)| {
        query.is_empty()
            || line.text.to_lowercase().contains(&query)
            || line.note.to_lowercase().contains(&query)
    });
    let found: Vec<_> = found.collect();
    let same = |line: &Tick| line.text.to_lowercase() == query || line.note.to_lowercase() == query;
    if !query.is_empty() && !lines.iter().any(same) {
        let button = ui.button(format!("+ \"{}\"", typed.trim()));
        let enter = || ui.input(|input| input.key_pressed(Key::Enter));
        if button.clicked() || found.is_empty() && enter() {
            ticked = Some(Ticked::New(typed.trim().to_owned()));
        }
    }
    if !found.is_empty() && !query.is_empty() && ui.input(|input| input.key_pressed(Key::Enter)) {
        ticked = Some(Ticked::Turn(found[0].0));
    }
    let height = ui.spacing().interact_size.y;
    ScrollArea::vertical()
        .max_height(POPUP_HEIGHT)
        .auto_shrink([false, true])
        .show_rows(ui, height, found.len(), |ui, rows| {
            for (at, line) in &found[rows] {
                ui.horizontal(|ui| {
                    let mut on = line.on;
                    if ui.checkbox(&mut on, line.text.as_str()).clicked() {
                        ticked = Some(Ticked::Turn(*at));
                    }
                    if !line.note.is_empty() {
                        ui.add(egui::Label::new(RichText::new(&line.note).weak()).truncate());
                    }
                });
            }
        });
    // The field is ready for the next value.
    if ticked.is_some() {
        typed.clear();
        ui.memory_mut(|memory| memory.request_focus(field));
    }
    ui.data_mut(|data| data.insert_temp(memory, typed));
    ticked
}

/// A list inside of a menu: an ID with a text in every line. With `new` a
/// name that is typed can be picked, too. Returns whether it is one.
pub fn menu_list(
    ui: &mut Ui,
    known: &[(String, String)],
    new: Option<&str>,
) -> Option<(String, bool)> {
    ui.set_min_width(230.0);
    let memory = ui.id().with("topics-menu-list");
    let mut typed: String = ui.data(|data| data.get_temp(memory)).unwrap_or_default();
    let hint = match new {
        Some(_) => "Find, or type a new one",
        None => "Find",
    };
    ui.add(TextEdit::singleline(&mut typed).hint_text(hint));
    let query = typed.trim().to_lowercase();
    let mut picked = None;
    if let Some(new) = new
        && !query.is_empty()
        && ui.button(format!("{new} \"{}\"", typed.trim())).clicked()
    {
        picked = Some((typed.trim().to_owned(), true));
    }
    let found = known.iter().filter(|(id, text)| {
        query.is_empty() || id.contains(&query) || text.to_lowercase().contains(&query)
    });
    let found: Vec<_> = found.collect();
    let height = ui.spacing().interact_size.y;
    ScrollArea::vertical()
        .max_height(240.0)
        .show_rows(ui, height, found.len(), |ui, rows| {
            for (id, text) in &found[rows] {
                let text = if text.trim().is_empty() { id } else { text };
                if ui.button(cut(text, 48)).clicked() {
                    picked = Some((id.clone(), false));
                }
            }
        });
    if picked.is_some() {
        typed.clear();
        ui.close();
    }
    ui.data_mut(|data| data.insert_temp(memory, typed));
    picked
}
