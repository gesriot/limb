//! Where the windows are. Each of them can be folded: then only an anchor
//! with its name is left, and the others take the room.

use egui::{
    Button, CentralPanel, Frame, Margin, Panel, Sense, TextStyle, Ui, WidgetInfo, WidgetType,
    epaint::TextShape, pos2, vec2,
};
use limb_topics::{Catalog, Keys, Severity, Topics};

use crate::{Editor, Section, Side, describe::short};

/// The width of a column that has only anchors.
const STRIP: f32 = 30.0;
const BAR: f32 = 26.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Window {
    /// Topics, NPCs or quests.
    List,
    /// What belongs to the chosen one of them.
    Tree,
    /// The graph, the text and the result.
    Write,
    Conditions,
    Side,
}

#[derive(Clone, Copy, Debug)]
pub struct Windows([bool; 5]);

impl Default for Windows {
    fn default() -> Self {
        // The side is for looking things up, so it waits as an anchor.
        Self([true, true, true, true, false])
    }
}

impl Windows {
    pub fn is_open(self, window: Window) -> bool {
        self.0[window as usize]
    }

    pub fn set(&mut self, window: Window, open: bool) {
        self.0[window as usize] = open;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Column {
    List,
    Tree,
    Main,
    Side,
}

impl Column {
    const ALL: [Self; 4] = [Self::List, Self::Tree, Self::Main, Self::Side];

    fn windows(self) -> &'static [Window] {
        match self {
            Self::List => &[Window::List],
            Self::Tree => &[Window::Tree],
            Self::Main => &[Window::Write, Window::Conditions],
            Self::Side => &[Window::Side],
        }
    }

    fn is_open(self, windows: Windows) -> bool {
        self.windows().iter().any(|it| windows.is_open(*it))
    }
}

/// A button that folds a window. The sign shows where it goes.
pub fn fold_button(ui: &mut Ui, sign: &str) -> bool {
    let button = ui.add(Button::new(sign).small().frame(false));
    button.on_hover_text("Fold this window").clicked()
}

impl Editor {
    pub(crate) fn windows_ui(
        &mut self,
        ui: &mut Ui,
        topics: &mut Topics,
        catalog: &Catalog,
        keys: &Keys,
    ) {
        // Whatever is not fixed goes to the most important open column.
        let order = [Column::Main, Column::Tree, Column::List, Column::Side];
        let mut open = order.into_iter().filter(|it| it.is_open(self.windows));
        let wide = open.next().unwrap_or(Column::Main);
        let at = wide as usize;
        for column in &Column::ALL[..at] {
            self.column_panel(ui, *column, true, topics, catalog, keys);
        }
        for column in Column::ALL[at + 1..].iter().rev() {
            self.column_panel(ui, *column, false, topics, catalog, keys);
        }
        CentralPanel::default().show(ui, |ui| {
            self.column_ui(ui, wide, topics, catalog, keys);
        });
    }

    fn column_panel(
        &mut self,
        ui: &mut Ui,
        column: Column,
        left: bool,
        topics: &mut Topics,
        catalog: &Catalog,
        keys: &Keys,
    ) {
        let open = column.is_open(self.windows);
        let id = ui.id().with(("topics-column", column as usize, open));
        let panel = if left {
            Panel::left(id)
        } else {
            Panel::right(id)
        };
        if open {
            let (size, range) = match column {
                Column::List => (232.0, 210.0..=420.0),
                Column::Tree => (345.0, 220.0..=720.0),
                Column::Main | Column::Side => (330.0, 260.0..=640.0),
            };
            panel.default_size(size).size_range(range).show(ui, |ui| {
                self.column_ui(ui, column, topics, catalog, keys);
            });
        } else {
            let frame = Frame::side_top_panel(ui.style()).inner_margin(Margin::same(3));
            let panel = panel.resizable(false).exact_size(STRIP).frame(frame);
            panel.show(ui, |ui| self.anchors_ui(ui, column, topics, catalog));
        }
    }

    fn column_ui(
        &mut self,
        ui: &mut Ui,
        column: Column,
        topics: &mut Topics,
        catalog: &Catalog,
        keys: &Keys,
    ) {
        match column {
            Column::List => {
                self.sections_ui(ui, topics, catalog, keys);
                self.naming_ui(ui, topics, catalog);
                match self.section {
                    Section::Dialogue => self.topics_ui(ui, topics, catalog),
                    Section::Journal => self.quests_ui(ui, topics, catalog),
                    Section::People => self.people_list_ui(ui, topics, catalog),
                }
            }
            Column::Tree => {
                self.inside_ui(ui);
                self.head_ui(ui, topics, catalog);
                match self.section {
                    _ if self.is_related() => self.related_ui(ui, topics, catalog),
                    Section::Journal => self.entries_ui(ui, topics, catalog, keys),
                    _ => self.answers_ui(ui, topics, catalog),
                }
            }
            Column::Main => self.main_ui(ui, topics, catalog, keys),
            Column::Side => self.side_ui(ui, topics, catalog),
        }
    }

    fn main_ui(&mut self, ui: &mut Ui, topics: &mut Topics, catalog: &Catalog, keys: &Keys) {
        let [write, conditions] =
            [Window::Write, Window::Conditions].map(|it| self.windows.is_open(it));
        let id = ui.id().with("topics-main");
        if !write && !conditions {
            self.bar(ui, Window::Write, "⏷", "Graph, text and result");
            self.bar(ui, Window::Conditions, "⏷", "Conditions");
            return;
        }
        let height = ui.available_height();
        if !write {
            let panel = Panel::top(id.with("write")).resizable(false);
            panel.exact_size(BAR).show(ui, |ui| {
                self.bar(ui, Window::Write, "⏷", "Graph, text and result");
            });
        } else if conditions {
            Panel::bottom(id.with("conditions"))
                .resizable(true)
                .default_size((height * 0.26).max(170.0))
                .size_range(80.0..=(height - 180.0).max(90.0))
                .show(ui, |ui| self.conditions_ui(ui, topics, catalog));
        } else {
            let panel = Panel::bottom(id.with("conditions-bar")).resizable(false);
            panel.exact_size(BAR).show(ui, |ui| {
                self.bar(ui, Window::Conditions, "⏶", "Conditions");
            });
        }
        CentralPanel::default()
            .frame(Frame::NONE)
            .show(ui, |ui| match write {
                true => self.write_ui(ui, topics, catalog, keys),
                false => self.conditions_ui(ui, topics, catalog),
            });
    }

    /// A folded window that lies above or below another one.
    fn bar(&mut self, ui: &mut Ui, window: Window, sign: &str, name: &str) {
        let button = Button::new(format!("{sign} {name}")).frame(false);
        if ui.add(button).on_hover_text("Open this window").clicked() {
            self.windows.set(window, true);
        }
    }

    /// Names that stand upright, one for every window of a column.
    fn anchors_ui(&mut self, ui: &mut Ui, column: Column, topics: &Topics, catalog: &Catalog) {
        let mistakes = self.mistakes(topics, catalog);
        let anchors: Vec<(String, Window, Option<Side>)> = match column {
            Column::List => vec![(self.section.name().to_owned(), Window::List, None)],
            Column::Tree => {
                let title = short(&self.title(topics, catalog));
                vec![(title, Window::Tree, None)]
            }
            Column::Main => vec![
                ("Graph, text and result".to_owned(), Window::Write, None),
                ("Conditions".to_owned(), Window::Conditions, None),
            ],
            Column::Side => Side::ALL
                .into_iter()
                .map(|side| (side.name(mistakes), Window::Side, Some(side)))
                .collect(),
        };
        for (name, window, side) in anchors {
            if anchor(ui, &name) {
                self.windows.set(window, true);
                if let Some(side) = side {
                    self.open_side(side, topics, catalog);
                }
            }
        }
    }

    /// Problems worth a number next to the name of their list.
    pub(crate) fn mistakes(&mut self, topics: &Topics, catalog: &Catalog) -> usize {
        let problems = self.problems(topics, catalog);
        let told = problems.iter();
        told.filter(|it| it.severity != Severity::Translation)
            .count()
    }
}

fn anchor(ui: &mut Ui, name: &str) -> bool {
    let font = TextStyle::Body.resolve(ui.style());
    let painter = ui.painter();
    let galley = painter.layout_no_wrap(name.to_owned(), font, egui::Color32::PLACEHOLDER);
    let size = vec2(ui.available_width(), galley.size().x + 18.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, name));
    let visuals = ui.style().interact(&response);
    ui.painter().rect_filled(rect, 3.0, visuals.weak_bg_fill);
    // The text turns around its first corner, which ends up at the right.
    let corner = pos2(rect.center().x + galley.size().y / 2.0, rect.top() + 9.0);
    let text = TextShape::new(corner, galley, visuals.text_color());
    let text = text.with_angle(std::f32::consts::FRAC_PI_2);
    ui.painter().add(text);
    response.on_hover_text("Open this window").clicked()
}
