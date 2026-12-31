//! Links between answers, topics, journal entries and speakers, and how an
//! edit in the graph or in the fields changes them.

use egui::Ui;
use limb_gameplay::{Fact, JournalStatus};
use limb_topics::{
    Answer, Catalog, EffectRow, GREETING, Keys, Kind, MoveTo, OneOf, Subject, Target, Topics, files,
};

use crate::{
    Editor, Section,
    describe::{Names, cut},
    pick::menu_list,
    text_field,
    tree::Parent,
};

/// Something that has a place in the graph.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Node {
    Topic(String),
    Answer(String),
    /// A journal entry by its key.
    Entry(String),
    Quest(String),
    /// The chosen value of the chosen property of speakers.
    Value,
}

/// Where a link comes out of a node.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Pin {
    /// The answers of a topic.
    Answers,
    /// What follows a choice, by its ID.
    Choice(String),
    /// Topics an answer opens.
    Opens,
    /// What an answer writes into the journal.
    Writes,
    /// Answers of people who are like that.
    Asks,
    /// The quest of an entry.
    Quest,
    /// A link of a new kind: what it means depends on where it goes.
    Add,
}

/// What the user did to the links.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Act {
    Select(Node),
    Choose(Parent),
    /// Show it in the lists.
    Go(Node),
    Link(Node, Pin, Node),
    Unlink(Node, Pin, Node),
    /// A new answer at the end of a link.
    New(Node, Pin),
    /// A new topic with this name at the end of a link.
    NewTopic(Node, Pin, String),
    /// A new journal entry with this text that an answer writes.
    NewEntry(String, String),
    Delete(String),
    /// Show or hide the answers of another topic in the graph.
    Expand(String),
    /// The nodes a frame was drawn around.
    Frame(Vec<Node>),
    /// The text of a choice.
    Write(Parent, String),
    /// A choice is written, so its reply is next.
    Written(Parent),
    /// Put a choice before the one at this place.
    MoveChoice(Parent, usize),
    DeleteChoice(Parent),
}

/// Before which row a dragged one lands: it takes the place of the row under
/// the pointer. The rows are given by their edges.
pub fn landing(edges: &[f32], from: usize, pointer: f32) -> usize {
    let rows = edges.len().saturating_sub(1);
    let under = edges.iter().skip(1).filter(|edge| **edge < pointer).count();
    let under = under.min(rows.saturating_sub(1));
    under + usize::from(under > from)
}

/// Whether a script asks for this answer. That is no conversation.
fn is_call(topics: &Topics, answer: &str) -> bool {
    let topic = topics.answer(answer).and_then(|(id, _)| topics.topic(id));
    topic.is_some_and(|topic| topic.kind == Kind::Call)
}

/// The quest and the entry that an effect writes.
pub fn writes(effect: &str) -> Option<(String, String)> {
    match EffectRow::parse(effect)? {
        EffectRow::Journal { group, key } => Some((group, key)),
        _ => None,
    }
}

/// The quest whose status an effect changes.
pub fn finishes(effect: &str) -> Option<String> {
    match EffectRow::parse(effect)? {
        EffectRow::Status(group, _) => Some(group),
        _ => None,
    }
}

/// The condition about a property that a list of values can say.
pub fn about(answer: &Answer, property: &str) -> Option<(usize, OneOf)> {
    let conditions = answer.conditions.iter().enumerate();
    conditions
        .filter_map(|(at, source)| Some((at, OneOf::parse(source)?)))
        .find(|(_, one)| matches!(&one.subject, Subject::Speaker(name) if name == property))
}

/// The menu of a link. What the user picks is added to `acts`.
pub struct LinkMenu<'a> {
    names: Names<'a>,
    /// Quests with their titles.
    pub quests: Vec<(String, String)>,
    pub acts: Vec<Act>,
}

impl<'a> LinkMenu<'a> {
    pub fn new(names: Names<'a>, quests: Vec<(String, String)>) -> Self {
        Self {
            names,
            quests,
            acts: Vec::new(),
        }
    }

    /// What a link from here can lead to.
    pub fn show(&mut self, ui: &mut Ui, from: &Node, pin: &Pin) {
        if matches!(pin, Pin::Quest) {
            ui.weak("An entry belongs to one quest");
            return;
        }
        let talks = !matches!(from, Node::Answer(id) if is_call(self.names.topics, id));
        let text = match (from, pin) {
            (Node::Topic(_) | Node::Value, _) => Some("New answer"),
            (_, Pin::Choice(_)) => Some("New reply"),
            (_, Pin::Add) if talks => Some("New choice with a reply"),
            _ => None,
        };
        if let Some(text) = text
            && ui.button(text).clicked()
        {
            self.acts.push(Act::New(from.clone(), pin.clone()));
            ui.close();
        }
        let answers = talks && !matches!(pin, Pin::Opens | Pin::Writes);
        if answers {
            ui.menu_button("Answer", |ui| {
                let known = self.answers(from);
                if let Some((id, _)) = menu_list(ui, &known, None) {
                    let to = Node::Answer(id);
                    self.acts.push(Act::Link(from.clone(), pin.clone(), to));
                }
            });
        }
        if matches!(pin, Pin::Choice(_) | Pin::Opens | Pin::Add) {
            let text = match pin {
                Pin::Choice(_) => "Topic",
                _ => "Open a topic",
            };
            let menu = ui.menu_button(text, |ui| {
                let topics = self.names.topics.topics();
                let topics = topics.filter(|(_, topic)| topic.kind != Kind::Call);
                let known: Vec<_> = topics
                    .map(|(id, _)| (id.to_owned(), self.names.topic(id).to_owned()))
                    .collect();
                if let Some((id, new)) = menu_list(ui, &known, Some("New topic")) {
                    self.acts.push(match new {
                        true => Act::NewTopic(from.clone(), pin.clone(), id),
                        false => Act::Link(from.clone(), pin.clone(), Node::Topic(id)),
                    });
                }
            });
            menu.response.on_hover_text(match pin {
                Pin::Choice(_) => "As if the player asked about it",
                _ => "The player can ask about it from now on",
            });
        }
        if matches!(pin, Pin::Writes | Pin::Add)
            && let Node::Answer(answer) = from
        {
            ui.menu_button("Journal entry", |ui| {
                if self.quests.is_empty() {
                    ui.weak("Add a quest first, in Journal");
                    return;
                }
                let entries = files::quest_entries(self.names.topics);
                let known: Vec<_> = entries
                    .into_values()
                    .flatten()
                    .map(|key| (key.clone(), self.names.entry(&key).to_owned()))
                    .collect();
                if let Some((key, new)) = menu_list(ui, &known, Some("New entry")) {
                    self.acts.push(match new {
                        true => Act::NewEntry(answer.clone(), key),
                        false => Act::Link(from.clone(), pin.clone(), Node::Entry(key)),
                    });
                }
            });
        }
    }

    /// Answers a link can lead to or come from: of this topic first.
    pub fn answers(&self, near: &Node) -> Vec<(String, String)> {
        let topics = self.names.topics;
        let own = match near {
            Node::Answer(id) => topics.answer(id).map(|(topic, _)| topic),
            Node::Topic(id) => Some(id.as_str()),
            _ => None,
        };
        let only = matches!(near, Node::Topic(_));
        let answers = topics
            .answers()
            .filter(|(topic, _)| !only || own == Some(*topic));
        let mut known: Vec<_> = answers
            .map(|(topic, answer)| {
                let text = cut(answer.text.shown(self.names.language), 40);
                let text = match own == Some(topic) {
                    true => text,
                    false => format!("{}: {text}", self.names.topic(topic)),
                };
                (own != Some(topic), answer.id.clone(), text)
            })
            .collect();
        known.sort_by_key(|(far, ..)| *far);
        let known = known.into_iter();
        known.map(|(_, id, text)| (id, text)).collect()
    }
}

impl Editor {
    pub(crate) fn act(&mut self, topics: &mut Topics, catalog: &Catalog, keys: &Keys, act: Act) {
        self.refusal = None;
        match act {
            Act::Select(node) => self.select_node(topics, node),
            Act::Choose(choice) => {
                self.select_node(topics, Node::Answer(choice.0.clone()));
                self.select_choice(choice);
            }
            Act::Frame(nodes) => self.select_nodes(topics, nodes),
            Act::Write((answer, choice), text) => {
                let language = self.language.clone();
                self.edit_all(topics, "Edit Choice", Some("choice"), |topics| {
                    topics.edit_answer(&answer, |answer| {
                        let choices = answer.choices.iter_mut().filter(|it| it.id == choice);
                        choices.for_each(|it| it.text.set(&language, text.clone()));
                    });
                });
            }
            Act::Written((answer, choice)) => {
                let found = topics.answer(&answer);
                let choice = found.and_then(|(_, answer)| answer.choice(&choice));
                let first = choice.and_then(|choice| choice.to.first());
                // A reply that has a text is not what the user is after.
                if let Some(Target::Answer(id)) = first
                    && let Some((topic, reply)) = topics.answer(id)
                    && reply.text.is_empty()
                {
                    let (topic, id) = (topic.to_owned(), id.clone());
                    self.new_field = Some(text_field(&id, &self.language));
                    self.turn_to(topics, &topic, &id);
                }
            }
            Act::MoveChoice((answer, choice), place) => {
                self.edit_all(topics, "Move Choice", None, |topics| {
                    topics.move_choice(&answer, &choice, MoveTo::Before(place));
                });
            }
            Act::DeleteChoice((answer, choice)) => {
                self.edit_all(topics, "Remove Choice", None, |topics| {
                    topics.remove_choice(&answer, &choice);
                });
            }
            Act::Go(node) => self.go_to_node(topics, catalog, node),
            Act::Link(from, pin, to) => self.link(topics, from, pin, to),
            Act::Unlink(from, pin, to) => self.unlink(topics, from, pin, to),
            Act::New(from, pin) => {
                // A new choice is written before the reply to it.
                let asks = match (&from, &pin) {
                    (Node::Answer(id), pin) if !matches!(pin, Pin::Choice(_)) => Some(id.clone()),
                    _ => None,
                };
                let id = self.new_answer(topics, from, pin);
                if let Some(asks) = asks {
                    self.write_last_choice(topics, asks);
                } else {
                    let field = id.as_ref().map(|id| text_field(id, &self.language));
                    self.new_field = field;
                    self.select(topics, id);
                }
            }
            Act::NewTopic(from, pin, name) => match self.add_topic(topics, Kind::Topic, &name) {
                Ok(id) => self.link(topics, from, pin, Node::Topic(id)),
                Err(_) => self.refusal = Some("There is a topic with this name"),
            },
            Act::NewEntry(answer, text) => {
                let quest = self.quest.clone();
                let quest = quest.or_else(|| Some(self.quests(topics, catalog).first()?.0.clone()));
                if let Some(quest) = quest {
                    let key = self.add_entry(topics, keys, &quest, &text);
                    self.link(topics, Node::Answer(answer), Pin::Writes, Node::Entry(key));
                }
            }
            Act::Delete(id) => {
                self.edit_all(topics, "Delete Answer", None, |topics| {
                    topics.remove_answers(&[id].into());
                });
            }
            Act::Expand(topic) => self.graph.expand(topic),
        }
    }

    fn select_node(&mut self, topics: &Topics, node: Node) {
        self.graph.framed.clear();
        match node {
            Node::Answer(id) => {
                if let Some((topic, _)) = topics.answer(&id) {
                    let topic = topic.to_owned();
                    self.turn_to(topics, &topic, &id);
                }
            }
            Node::Topic(id) if self.section == Section::Dialogue => {
                self.focus = crate::Focus::Tree;
                self.answer_tree.scroll = true;
                self.turn_to_topic(&id);
            }
            Node::Entry(key) if self.graph_about() == Section::Journal => {
                self.choose_entry(topics, &key);
            }
            _ => {}
        }
    }

    /// Select what a frame has caught. The tree has answers of one topic.
    fn select_nodes(&mut self, topics: &Topics, nodes: Vec<Node>) {
        let answers = nodes.iter().filter_map(|node| match node {
            Node::Answer(id) => Some((topics.answer(id)?.0, id)),
            _ => None,
        });
        let answers: Vec<(&str, &String)> = answers.collect();
        let own = answers.iter().any(|(topic, _)| *topic == self.topic);
        let topic = match answers.first() {
            Some((topic, _)) if !own && self.graph_about() != Section::Dialogue => {
                (*topic).to_owned()
            }
            _ => self.topic.clone(),
        };
        let ids = answers.iter().filter(|(it, _)| *it == topic);
        let ids: Vec<String> = ids.map(|(_, id)| (*id).clone()).collect();
        let main = ids.iter().find(|id| self.selection.main() == Some(id));
        if let Some(main) = main.or(ids.first()).cloned() {
            self.turn_to(topics, &topic, &main);
            self.selection.add(ids);
        }
        self.graph.framed = nodes.into_iter().collect();
    }

    /// Open the field of the choice an answer has just got.
    fn write_last_choice(&mut self, topics: &Topics, answer: String) {
        let found = topics.answer(&answer);
        let last = found.and_then(|(_, answer)| answer.choices.last());
        if let Some(last) = last {
            self.graph.writing = Some((answer.clone(), last.id.clone()));
            self.select(topics, Some(answer));
        }
    }

    /// Fill the fields with an answer. The section stays.
    pub(crate) fn turn_to(&mut self, topics: &Topics, topic: &str, answer: &str) {
        self.choose_topic(topic);
        self.on_entry = false;
        self.focus = crate::Focus::Tree;
        self.select(topics, Some(answer.to_owned()));
    }

    fn go_to_node(&mut self, topics: &Topics, catalog: &Catalog, node: Node) {
        match node {
            Node::Topic(id) => self.go_to_target(topics, &Target::Topic(id)),
            Node::Answer(id) => self.go_to_target(topics, &Target::Answer(id)),
            Node::Entry(key) => {
                let quests = files::quest_entries(topics);
                let quest = quests.iter().find(|(_, entries)| entries.contains(&key));
                if let Some((quest, _)) = quest {
                    self.enter(Section::Journal, topics, catalog);
                    self.choose_quest(topics, quest);
                    self.choose_entry(topics, &key);
                }
            }
            Node::Quest(id) => {
                self.enter(Section::Journal, topics, catalog);
                self.choose_quest(topics, &id);
            }
            Node::Value => {}
        }
    }

    pub(crate) fn link(&mut self, topics: &mut Topics, from: Node, pin: Pin, to: Node) {
        let property = self.property.clone().zip(self.value.clone());
        let quests = files::quest_entries(topics);
        let refusal = match (from, pin, to) {
            (Node::Answer(from), Pin::Choice(choice), to @ (Node::Answer(_) | Node::Topic(_))) => {
                let target = match to {
                    Node::Topic(id) => Target::Topic(id),
                    Node::Answer(id) => Target::Answer(id),
                    _ => return,
                };
                self.edit_all(topics, "Link Choice", None, |topics| {
                    topics.edit_answer(&from, |answer| {
                        let mut choices = answer.choices.iter_mut();
                        if let Some(choice) = choices.find(|it| it.id == choice)
                            && !choice.to.contains(&target)
                        {
                            choice.to.push(target);
                        }
                    });
                });
                None
            }
            (Node::Answer(from), _, Node::Answer(_)) if is_call(topics, &from) => {
                Some("Nobody can reply to a call")
            }
            (Node::Answer(from), _, Node::Answer(to)) => {
                self.edit_all(topics, "Add Choice", None, |topics| {
                    topics.edit_answer(&from, |answer| {
                        answer.add_choice(vec![Target::Answer(to)]);
                    });
                });
                self.write_last_choice(topics, from);
                None
            }
            (Node::Answer(_), Pin::Choice(_), _) => {
                Some("A choice leads to an answer or a topic. An answer writes into the journal")
            }
            (Node::Answer(from), _, Node::Topic(to)) => {
                self.edit_all(topics, "Open Topic", None, |topics| {
                    topics.edit_answer(&from, |answer| {
                        if !answer.opens.contains(&to) {
                            answer.opens.push(to);
                        }
                    });
                });
                None
            }
            (Node::Answer(from), _, Node::Entry(key)) => {
                let group = quests.iter().find(|(_, entries)| entries.contains(&key));
                let group = group.map(|(group, _)| group.clone()).unwrap_or_default();
                let known = topics.answer(&from).is_some_and(|(_, answer)| {
                    let mut entries = answer.effects.iter().filter_map(|it| writes(it));
                    entries.any(|(_, written)| written == key)
                });
                if !known {
                    let effect = EffectRow::Journal { group, key }.source();
                    self.add_effect(topics, &from, effect);
                }
                None
            }
            (Node::Answer(from), _, Node::Quest(group)) => {
                let effect = EffectRow::Status(group, JournalStatus::Done).source();
                self.add_effect(topics, &from, effect);
                None
            }
            (Node::Topic(from), _, Node::Answer(to)) => match topics.answer(&to) {
                Some((topic, _)) if topic == from => {
                    self.edit_all(topics, "Link Answer", None, |topics| {
                        topics.edit_answer(&to, |answer| answer.reply = false);
                    });
                    None
                }
                _ => Some("This answer belongs to another topic. Let a choice lead to it"),
            },
            (Node::Value, _, Node::Answer(to)) => {
                if let Some((property, value)) = property {
                    self.ask_for(topics, &to, &property, value);
                }
                None
            }
            _ => Some("These two cannot be linked"),
        };
        self.refusal = refusal;
    }

    fn unlink(&mut self, topics: &mut Topics, from: Node, pin: Pin, to: Node) {
        let property = self.property.clone().zip(self.value.clone());
        match (from, pin, to) {
            (Node::Answer(from), Pin::Choice(choice), to) => {
                let target = match to {
                    Node::Topic(id) => Target::Topic(id),
                    Node::Answer(id) => Target::Answer(id),
                    _ => return,
                };
                self.edit_all(topics, "Unlink Choice", None, |topics| {
                    topics.edit_answer(&from, |answer| {
                        let choices = answer.choices.iter_mut().filter(|it| it.id == choice);
                        choices.for_each(|choice| choice.to.retain(|it| *it != target));
                    });
                });
            }
            (Node::Answer(from), _, Node::Topic(to)) => {
                self.edit_all(topics, "Open Topic", None, |topics| {
                    topics.edit_answer(&from, |answer| answer.opens.retain(|it| *it != to));
                });
            }
            (Node::Answer(from), _, Node::Entry(key)) => {
                self.drop_effects(topics, &from, |effect| {
                    writes(effect).is_some_and(|(_, written)| written == key)
                });
            }
            (Node::Answer(from), _, Node::Quest(quest)) => {
                self.drop_effects(topics, &from, |effect| {
                    finishes(effect).as_ref() == Some(&quest)
                });
            }
            (Node::Topic(_), _, Node::Answer(to)) => {
                let target = Target::Answer(to.clone());
                let leads = |answer: &Answer| answer.targets().any(|it| *it == target);
                if topics.answers().any(|(_, answer)| leads(answer)) {
                    self.edit_all(topics, "Unlink Answer", None, |topics| {
                        topics.edit_answer(&to, |answer| answer.reply = true);
                    });
                } else {
                    let refusal = "Nothing else leads to this answer. Del removes it";
                    self.refusal = Some(refusal);
                }
            }
            (Node::Value, _, Node::Answer(to)) => {
                if let Some((property, value)) = property {
                    self.edit_all(topics, "Edit Speaker", None, |topics| {
                        topics.edit_answer(&to, |answer| {
                            if let Some((at, mut one)) = about(answer, &property) {
                                one.values.retain(|it| *it != value);
                                match one.source() {
                                    Some(source) => answer.conditions[at] = source,
                                    None => drop(answer.conditions.remove(at)),
                                }
                            }
                        });
                    });
                }
            }
            _ => self.refusal = Some("This link cannot be removed"),
        }
    }

    fn add_effect(&mut self, topics: &mut Topics, answer: &str, effect: String) {
        self.edit_all(topics, "Add Effect", None, |topics| {
            topics.edit_answer(answer, |answer| answer.effects.push(effect));
        });
    }

    fn drop_effects(&mut self, topics: &mut Topics, answer: &str, gone: impl Fn(&str) -> bool) {
        self.edit_all(topics, "Remove Effect", None, |topics| {
            topics.edit_answer(answer, |answer| answer.effects.retain(|it| !gone(it)));
        });
    }

    /// An answer is for people with this value, too.
    pub(crate) fn ask_for(
        &mut self,
        topics: &mut Topics,
        answer: &str,
        property: &str,
        value: Fact,
    ) {
        self.edit_all(topics, "Edit Speaker", None, |topics| {
            topics.edit_answer(answer, |answer| match about(answer, property) {
                Some((at, mut one)) if !one.not => {
                    if !one.values.contains(&value) {
                        one.values.push(value);
                    }
                    if let Some(source) = one.source() {
                        answer.conditions[at] = source;
                    }
                }
                _ => {
                    let one = OneOf {
                        subject: Subject::Speaker(property.to_owned()),
                        not: false,
                        values: vec![value],
                    };
                    answer.conditions.extend(one.source());
                }
            });
        });
    }

    /// A new answer at the end of a link. Returns its ID.
    pub(crate) fn new_answer(
        &mut self,
        topics: &mut Topics,
        from: Node,
        pin: Pin,
    ) -> Option<String> {
        match from {
            Node::Answer(from) => {
                let (topic, answer) = topics.answer(&from)?;
                let topic = topic.to_owned();
                let after = topics.topic(&topic)?.answers.iter();
                let after = after.take_while(|it| it.id != from).count() + 1;
                // Whoever offers the choice also replies to it.
                let who = answer.conditions.iter().filter(|source| {
                    let one = OneOf::parse(source);
                    one.is_some_and(|one| matches!(one.subject, Subject::Speaker(_)))
                });
                let reply = Answer {
                    reply: true,
                    conditions: who.cloned().collect(),
                    ..Answer::default()
                };
                self.edit_all(topics, "New Reply", None, |topics| {
                    let id = topics.insert_answer(&topic, Some(after), reply)?;
                    let target = Target::Answer(id.clone());
                    topics.edit_answer(&from, |answer| match pin {
                        Pin::Choice(choice) => {
                            let choices = answer.choices.iter_mut().filter(|it| it.id == choice);
                            choices.for_each(|choice| choice.to.push(target.clone()));
                        }
                        _ => drop(answer.add_choice(vec![target])),
                    });
                    Some(id)
                })
            }
            Node::Topic(topic) => self.edit_all(topics, "New Answer", None, |topics| {
                topics.insert_answer(&topic, Some(0), Answer::default())
            }),
            Node::Value => {
                let one = OneOf {
                    subject: Subject::Speaker(self.property.clone()?),
                    not: false,
                    values: vec![self.value.clone()?],
                };
                let answer = Answer {
                    conditions: one.source().into_iter().collect(),
                    ..Answer::default()
                };
                let topic = match topics.topic(&self.topic) {
                    Some(_) => self.topic.clone(),
                    None => GREETING.to_owned(),
                };
                self.edit_all(topics, "New Answer", None, |topics| {
                    topics.insert_answer(&topic, Some(0), answer)
                })
            }
            Node::Entry(_) | Node::Quest(_) => None,
        }
    }
}
