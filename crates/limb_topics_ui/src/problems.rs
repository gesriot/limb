//! Mistakes in the whole file. The list follows every edit.

use egui::{CursorIcon, Label, RichText, ScrollArea, Sense, Ui};
use limb_topics::{Catalog, Place, Severity, Topics};

use crate::{Editor, severity_color};

impl Editor {
    pub(crate) fn problems_ui(&mut self, ui: &mut Ui, topics: &Topics, catalog: &Catalog) {
        let problems = self.problems(topics, catalog);
        let missing = problems
            .iter()
            .filter(|it| it.severity == Severity::Translation)
            .count();
        if missing > 0 {
            let text = format!("Missing translations: {missing}");
            let hint = "Show which texts wait for a translation";
            ui.checkbox(&mut self.translations, text)
                .on_hover_text(hint);
        }
        let mut shown: Vec<_> = problems
            .iter()
            .filter(|it| self.translations || it.severity != Severity::Translation)
            .collect();
        shown.sort_by_key(|problem| problem.severity);
        if shown.is_empty() {
            ui.label(match missing {
                0 => "Nothing found",
                _ => "Nothing else found",
            });
        }
        for warning in &catalog.warnings {
            ui.label(
                RichText::new(warning)
                    .color(crate::warning_color(ui))
                    .small(),
            );
        }
        let mut target = None;
        ScrollArea::vertical()
            .id_salt("topics-problems")
            .auto_shrink(false)
            .show(ui, |ui| {
                for problem in shown {
                    let color = severity_color(ui, problem.severity);
                    let topic = self.names(topics, catalog).topic(&problem.topic);
                    let text = RichText::new(format!("{topic}: {}", problem.message)).color(color);
                    let line = Label::new(text).selectable(false).sense(Sense::click());
                    let response = ui.add(line).on_hover_cursor(CursorIcon::PointingHand);
                    if response.clicked() {
                        target = Some(Place {
                            topic: Some(problem.topic.clone()),
                            answer: problem.answer.clone(),
                            ..Place::default()
                        });
                    }
                }
            });
        if let Some(target) = target {
            self.go_to(topics, &target);
        }
    }
}
