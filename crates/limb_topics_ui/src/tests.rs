use egui::{
    Context, Event, Key, Modifiers, PointerButton, Pos2, RawInput, Rect, Shape,
    epaint::ClippedShape, pos2, vec2,
};
use limb_gameplay::Fact;
use limb_topics::{Choice, EffectRow, IdError, Person, Row, Target, Text, Then, Topic, files};

use super::{
    links::{Node, Pin},
    *,
};

/// The panel without a screen: frames with keys and clicks.
struct Desk {
    ctx: Context,
    editor: Editor,
    topics: Topics,
    catalog: Catalog,
    keys: Keys,
    /// What the panel asks its host for.
    requests: Vec<Request>,
}

impl Desk {
    fn new() -> Result<Self, Box<dyn std::error::Error>> {
        let mut topics = Topics::default();
        for (id, name) in [("harbor", "harbor"), ("lighthouse", "old lighthouse")] {
            let topic = Topic {
                name: Text::new("en", name),
                ..Topic::default()
            };
            topics.add_topic(id, topic)?;
            for text in ["one", "two", "three"] {
                let answer = Answer {
                    text: Text::new("en", format!("{text}: harbor and old lighthouse")),
                    conditions: match text {
                        "two" => vec!["speaker.role == \"smith\"".into()],
                        _ => Vec::new(),
                    },
                    ..Answer::default()
                };
                topics.insert_answer(id, None, answer);
            }
        }
        let mut catalog = Catalog::default();
        catalog.languages = vec!["en".into(), "ru".into()];
        catalog.facts.facts.insert("rung".into(), Fact::Bool(false));
        let count = Fact::Number(0.0);
        catalog.facts.facts.insert("light.stage".into(), count);
        for (name, role) in [("Mira", "smith"), ("Bram", "guard")] {
            let text = |text: &str| Fact::String(text.into());
            let props = [("name", text(name)), ("role", text(role))];
            let person = Person {
                props: props.map(|(name, value)| (name.to_owned(), value)).into(),
                ..Person::default()
            };
            catalog.people.insert(name.into(), person);
        }
        let mut desk = Self {
            ctx: Context::default(),
            editor: Editor::default(),
            topics,
            catalog,
            keys: Keys::new(&"topics/port.topics.ron".parse()?),
            requests: Vec::new(),
        };
        desk.go("harbor", 0);
        Ok(desk)
    }

    fn frame(&mut self, events: Vec<Event>) -> Vec<ClippedShape> {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1300.0, 900.0))),
            events,
            ..RawInput::default()
        };
        let mut output = self.ctx.clone().run_ui(input, |ui| {
            let Self {
                editor,
                topics,
                catalog,
                keys,
                requests,
                ..
            } = self;
            requests.extend(editor.show(ui, topics, catalog, keys, true));
        });
        output.textures_delta.clear();
        output.shapes
    }

    fn texts(&mut self) -> Vec<(String, Rect)> {
        let shapes = self.frame(Vec::new());
        let shapes = shapes.iter().filter_map(|shape| match &shape.shape {
            Shape::Text(text) if shape.clip_rect.intersects(text.visual_bounding_rect()) => {
                Some((text.galley.text().to_owned(), text.visual_bounding_rect()))
            }
            _ => None,
        });
        shapes.collect()
    }

    /// Where a text is on the screen: the first place, the second and so on.
    fn find_text(&mut self, text: &str, nth: usize) -> Pos2 {
        let texts = self.texts();
        let mut places = texts.iter().filter(|(shown, _)| shown == text);
        match places.nth(nth) {
            Some((_, rect)) => rect.center(),
            None => panic!("{text:?} is not on the screen: {texts:?}"),
        }
    }

    fn click(&mut self, pos: Pos2) {
        for pressed in [true, false] {
            self.frame(vec![Event::PointerMoved(pos), button(pos, pressed)]);
        }
        // A list that opens needs a frame to find its size.
        self.frame(Vec::new());
        self.frame(Vec::new());
    }

    fn click_text(&mut self, text: &str) {
        let place = self.find_text(text, 0);
        self.click(place);
    }

    /// Click a text in a part of the window: "lists", "second", "graph" or
    /// "side".
    fn click_in(&mut self, part: &str, text: &str) {
        let columns = |rect: &Rect| match part {
            "lists" => rect.right() < 570.0,
            "second" => rect.left() > 230.0 && rect.right() < 570.0,
            "graph" => rect.left() > 570.0 && rect.bottom() < 330.0,
            "conditions" => rect.left() > 570.0 && rect.top() > 620.0,
            _ => rect.left() > 950.0,
        };
        let texts = self.texts();
        let mut found = texts
            .iter()
            .filter(|(shown, rect)| shown == text && columns(rect));
        match found.next() {
            Some((_, rect)) => self.click(rect.center()),
            None => panic!("{text:?} is not in {part}: {texts:?}"),
        }
    }

    fn shows(&mut self, text: &str) -> bool {
        self.texts().iter().any(|(shown, _)| shown.contains(text))
    }

    fn drag(&mut self, from: Pos2, to: Pos2) {
        self.drag_with(PointerButton::Primary, from, to);
    }

    fn drag_with(&mut self, which: PointerButton, from: Pos2, to: Pos2) {
        let button = |pos, pressed| Event::PointerButton {
            pos,
            button: which,
            pressed,
            modifiers: Modifiers::NONE,
        };
        self.frame(vec![Event::PointerMoved(from)]);
        self.frame(vec![button(from, true)]);
        for step in 1..=5 {
            let pos = from + (to - from) * (step as f32 / 5.0);
            self.frame(vec![Event::PointerMoved(pos)]);
        }
        self.frame(vec![Event::PointerMoved(to), button(to, false)]);
        self.frame(Vec::new());
        self.frame(Vec::new());
    }

    /// The pin of a node at the height of a text.
    fn pin(&mut self, node: &Node, text: &str) -> Pos2 {
        self.frame(Vec::new());
        let rect = self.editor.graph.places[node];
        let texts = self.texts();
        let mut texts = texts.iter().filter(|(shown, _)| shown == text);
        let text = texts.find(|(_, place)| rect.intersects(*place));
        pos2(
            rect.right(),
            text.map_or(0.0, |(_, place)| place.center().y),
        )
    }

    fn write(&mut self, text: &str) {
        for letter in text.chars() {
            self.frame(vec![Event::Text(letter.to_string())]);
        }
    }

    fn press(&mut self, modifiers: Modifiers, key: Key) {
        let event = |pressed| Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers,
        };
        self.frame(vec![Event::ModifiersChanged(modifiers), event(true)]);
        self.frame(vec![event(false), Event::ModifiersChanged(Modifiers::NONE)]);
    }

    fn go(&mut self, topic: &str, index: usize) {
        let answers = self.topics.topic(topic).map(|topic| &topic.answers);
        let answer = answers.and_then(|answers| answers.get(index));
        let place = Place {
            topic: Some(topic.to_owned()),
            answer: answer.map(|answer| answer.id.clone()),
            ..Place::default()
        };
        self.editor.go_to(&self.topics, &place);
        self.frame(Vec::new());
    }

    /// The first words of the answers, and the place of the selected one.
    fn list(&self) -> (String, Option<usize>) {
        let topic = self.topics.topic(&self.editor.topic);
        let answers = topic.map(|topic| topic.answers.as_slice());
        let answers = answers.unwrap_or_default();
        let words = answers.iter().map(|answer| {
            let text = answer.text.get("en");
            text.split(':').next().unwrap_or_default().to_owned()
        });
        let main = self.editor.selection.main();
        let main = answers.iter().position(|it| Some(it.id.as_str()) == main);
        (words.collect::<Vec<_>>().join(" "), main)
    }

    fn ids(&self, topic: &str) -> [String; 3] {
        let answers = self.topics.topic(topic).map(|topic| &topic.answers);
        [0, 1, 2].map(|at| answers.map_or(String::new(), |it| it[at].id.clone()))
    }

    /// Give an answer a choice that leads somewhere.
    fn lead(&mut self, answer: &str, text: &str, to: Target) {
        self.topics.edit_answer(answer, |answer| {
            answer.choices.push(Choice {
                id: format!("c{}", answer.choices.len() + 1),
                text: Text::new("en", text),
                to: vec![to],
            });
        });
    }

    /// What the second window lists for the chosen thing.
    fn related(&mut self) -> Vec<String> {
        let rows = self.editor.related_rows(&self.topics, &self.catalog);
        let rows = rows.iter().map(|row| match &row.line {
            tree::Line::Topic(id) => format!("topic {id}"),
            tree::Line::Quest(id) => format!("quest {id}"),
            tree::Line::Entry(key) => format!("entry {key}"),
            tree::Line::File(path) => format!("file {path}"),
            tree::Line::Person(id, count, _) => format!("person {id} {count}"),
            tree::Line::Answer(id, ..) => {
                let answer = self.topics.answer(id);
                answer.map_or(String::new(), |(_, it)| it.text.get("en").to_owned())
            }
            line => format!("{line:?}"),
        });
        rows.collect()
    }

    fn answer(&self) -> Answer {
        let answer = self.editor.answer(&self.topics);
        answer.cloned().unwrap_or_default()
    }
}

fn button(pos: Pos2, pressed: bool) -> Event {
    Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    }
}

type Tested = Result<(), Box<dyn std::error::Error>>;

#[test]
fn answers_are_edited_with_keys() -> Tested {
    let mut desk = Desk::new()?;
    desk.press(Modifiers::NONE, Key::ArrowDown);
    assert_eq!(desk.list(), ("one two three".into(), Some(1)));
    desk.press(Modifiers::ALT, Key::ArrowUp);
    assert_eq!(desk.list(), ("two one three".into(), Some(0)));
    desk.press(Modifiers::ALT, Key::End);
    assert_eq!(desk.list(), ("one three two".into(), Some(2)));
    desk.press(Modifiers::COMMAND, Key::D);
    assert_eq!(desk.list(), ("one three two two".into(), Some(2)));
    desk.press(Modifiers::NONE, Key::Delete);
    assert_eq!(desk.list(), ("one three two".into(), Some(2)));
    desk.press(Modifiers::NONE, Key::Delete);
    assert_eq!(desk.list(), ("one three".into(), Some(1)));
    desk.press(Modifiers::NONE, Key::Insert);
    assert_eq!(desk.list(), ("one  three".into(), Some(1)));
    // What is said can be typed at once.
    desk.write("new:");
    assert_eq!(desk.list(), ("one new three".into(), Some(1)));
    desk.press(Modifiers::NONE, Key::Escape);
    for _ in 0..7 {
        desk.editor.undo(&mut desk.topics);
    }
    desk.frame(Vec::new());
    assert_eq!(desk.list().0, "one two three");
    assert_eq!(desk.editor.undo_label(), None);
    Ok(())
}

#[test]
fn an_answer_is_dragged_to_another_place() -> Tested {
    let mut desk = Desk::new()?;
    let from = desk.find_text("three: harbor and old lighthouse", 0);
    let to = desk.find_text("one: harbor and old lighthouse", 0) - vec2(0.0, 14.0);
    desk.drag(from, to);
    assert_eq!(desk.list(), ("three one two".into(), Some(0)));
    Ok(())
}

#[test]
fn typing_in_the_text_is_one_undo_step() -> Tested {
    let mut desk = Desk::new()?;
    let before = desk.topics.clone();
    // The text field is the first place after the tree.
    let field = desk.find_text("one: harbor and old lighthouse", 1);
    desk.click(field);
    desk.write("New");
    let length = "one: harbor and old lighthouse".len() + 3;
    assert_eq!(desk.answer().text.get("en").len(), length);
    // Keys of the tree do nothing while a field is edited.
    desk.press(Modifiers::NONE, Key::Insert);
    assert_eq!(
        desk.topics.topic("harbor").map(|it| it.answers.len()),
        Some(3)
    );
    desk.editor.undo(&mut desk.topics);
    assert_eq!(desk.topics, before);
    assert_eq!(desk.editor.undo_label(), None);
    Ok(())
}

#[test]
fn a_new_topic_gets_the_name_that_was_typed() -> Tested {
    let mut desk = Desk::new()?;
    desk.click_text("+");
    desk.click_text("Topic");
    desk.write("Harbor");
    desk.press(Modifiers::NONE, Key::Enter);
    // The name is taken, and the field stays open.
    assert_eq!(desk.topics.topics().count(), 3);
    desk.write(" cat");
    desk.press(Modifiers::NONE, Key::Enter);
    let name = desk.topics.topic("harbor_cat").map(|it| it.name.get("en"));
    assert_eq!(name, Some("Harbor cat"));
    assert_eq!(desk.editor.topic, "harbor_cat");
    Ok(())
}

#[test]
fn several_values_of_a_property_are_ticked() -> Tested {
    let mut desk = Desk::new()?;
    // "name" and "role" both show "any".
    let role = desk.find_text("any", 1);
    desk.click(role);
    desk.click_in("conditions", "guard");
    desk.click_in("conditions", "smith");
    let both = "speaker.role == \"guard\" or speaker.role == \"smith\"";
    assert_eq!(desk.answer().conditions, [both]);
    // A value nobody has yet is typed, and the file remembers it.
    desk.write("monk");
    desk.press(Modifiers::NONE, Key::Enter);
    assert_eq!(desk.answer().conditions[0].matches(" or ").count(), 2);
    assert!(desk.topics.speakers()["role"].contains("monk"));
    desk.press(Modifiers::NONE, Key::Escape);
    desk.click_text("=");
    assert_eq!(desk.answer().conditions[0].matches("!=").count(), 3);
    assert!(desk.shows("not guard, smith, monk"));
    for _ in 0..4 {
        desk.editor.undo(&mut desk.topics);
    }
    assert_eq!(desk.answer().conditions, Vec::<String>::new());
    assert!(desk.topics.speakers().is_empty());
    Ok(())
}

#[test]
fn conditions_and_effects_are_added_as_rows() -> Tested {
    let mut desk = Desk::new()?;
    desk.click_text("+ Condition");
    desk.click_text("Fact");
    let row = desk
        .answer()
        .conditions
        .first()
        .and_then(|it| Row::parse(it));
    assert_eq!(
        row.map(|row| row.source()).as_deref(),
        Some("fact(\"light.stage\") >= 0")
    );
    // Another fact has another type, so the value changes with it.
    desk.click_text("light.stage");
    desk.write("rung");
    desk.press(Modifiers::NONE, Key::Enter);
    assert_eq!(desk.answer().conditions, ["fact(\"rung\")"]);

    desk.click_text("+ Effect");
    desk.click_text("Say it once");
    let id = desk.answer().id;
    let effects = desk.answer().effects;
    let effect = effects.first().and_then(|it| EffectRow::parse(it));
    assert_eq!(effect, Some(EffectRow::Close(id)));
    desk.click_text("The end");
    assert_eq!(desk.answer().then, Then::End);
    Ok(())
}

#[test]
fn the_tree_unfolds_replies_and_shows_a_loop_once() -> Tested {
    let mut desk = Desk::new()?;
    let [one, two, three] = desk.ids("harbor");
    desk.lead(&one, "to two", Target::Answer(two.clone()));
    desk.lead(&two, "back", Target::Answer(two.clone()));
    desk.lead(&two, "ask", Target::Topic("harbor".into()));
    desk.topics.edit_answer(&two, |answer| answer.reply = true);
    desk.editor.refresh();
    desk.go("harbor", 0);
    let rows = |desk: &mut Desk| {
        let rows = desk.editor.rows(&desk.topics, &desk.catalog);
        rows.iter().map(|row| row.depth).collect::<Vec<_>>()
    };
    // The topic is above its answers.
    assert_eq!(rows(&mut desk), [0, 1, 1]);
    desk.press(Modifiers::NONE, Key::ArrowRight);
    assert_eq!(rows(&mut desk), [0, 1, 2, 3, 1]);
    // The next one is the choice, and below it the reply.
    desk.press(Modifiers::NONE, Key::ArrowDown);
    let choice = desk.editor.selection.choice();
    assert_eq!(choice, Some((one.clone(), "c1".to_owned())));
    desk.press(Modifiers::NONE, Key::ArrowDown);
    assert_eq!(desk.editor.selection.main(), Some(two.as_str()));
    assert_eq!(desk.editor.selection.choice(), None);
    desk.press(Modifiers::NONE, Key::ArrowRight);
    let all = [0, 1, 2, 3, 4, 5, 4, 5, 1];
    assert_eq!(rows(&mut desk), all);
    // Whoever comes to a topic sees everything in it.
    desk.editor.answer_tree.fold(&one, false);
    assert_eq!(rows(&mut desk), [0, 1, 1]);
    desk.go("lighthouse", 0);
    desk.go("harbor", 2);
    assert_eq!(rows(&mut desk), all);
    // The arrows lead to the list of topics and back.
    desk.press(Modifiers::NONE, Key::ArrowLeft);
    desk.press(Modifiers::NONE, Key::ArrowDown);
    assert_eq!(desk.editor.topic, "lighthouse");
    desk.press(Modifiers::NONE, Key::ArrowUp);
    assert_eq!(desk.editor.topic, "harbor");
    assert!(desk.editor.on_topic());
    desk.press(Modifiers::NONE, Key::ArrowRight);
    desk.press(Modifiers::NONE, Key::ArrowRight);
    for _ in 0..3 {
        desk.press(Modifiers::NONE, Key::ArrowDown);
    }
    assert_eq!(desk.editor.selection.main(), Some(two.as_str()));
    // A reply that is copied stands next to the first one.
    desk.press(Modifiers::COMMAND, Key::D);
    let to = |desk: &Desk| {
        let (_, answer) = desk.topics.answer(&one).ok_or("no answer")?;
        Ok::<_, &str>(answer.choices[0].to.clone())
    };
    assert_eq!(to(&desk)?.len(), 2);
    assert_eq!(to(&desk)?[1], Target::Answer(two.clone()));
    desk.press(Modifiers::ALT, Key::ArrowDown);
    assert_eq!(to(&desk)?[0], Target::Answer(two.clone()));
    // Without its question a reply goes as well.
    desk.go("harbor", 0);
    desk.press(Modifiers::NONE, Key::Delete);
    assert_eq!(desk.editor.selection.main(), Some(three.as_str()));
    let left = desk.topics.topic("harbor").map(|topic| topic.answers.len());
    assert_eq!(left, Some(1));
    Ok(())
}

#[test]
fn a_choice_can_be_added_to_any_answer_however_long_it_is() -> Tested {
    let mut desk = Desk::new()?;
    let [one, ..] = desk.ids("harbor");
    desk.topics.edit_answer(&one, |answer| {
        answer.text.set("en", "A long line\n".repeat(40));
        answer.effects = vec!["fact(\"rung\") = true".into(); 30];
        answer.then = Then::End;
    });
    desk.editor.refresh();
    desk.frame(Vec::new());
    desk.click_text("+ Choice");
    // The new choice is in sight, and its text can be typed at once.
    desk.write("Why?");
    let answer = desk.answer();
    assert_eq!(answer.choices[0].text.get("en"), "Why?");
    assert_eq!(answer.then, Then::Continue);
    assert!(desk.shows("Leads to +"));
    Ok(())
}

#[test]
fn links_are_drawn_in_the_graph() -> Tested {
    let mut desk = Desk::new()?;
    let [one, two, _] = desk.ids("harbor");
    desk.lead(&one, "to two", Target::Answer(two.clone()));
    desk.topics.edit_answer(&two, |answer| answer.reply = true);
    desk.lead(&two, "back", Target::Answer(two.clone()));
    desk.editor.refresh();
    desk.go("harbor", 0);
    desk.frame(Vec::new());
    let answer = |id: &str| Node::Answer(id.to_owned());
    let topic = Node::Topic("harbor".into());
    let targets = |desk: &Desk| {
        let (_, answer) = desk.topics.answer(&two).ok_or("no answer")?;
        Ok::<_, &str>(answer.choices[0].to.clone())
    };
    desk.click_text("Arrange");
    // From a choice back to the beginning.
    let from = desk.pin(&answer(&two), "back");
    let rect = desk.editor.graph.places[&topic];
    let input = desk.pin(&topic, "answers").y;
    desk.drag(from, pos2(rect.left(), input));
    let back = Target::Topic("harbor".into());
    assert_eq!(targets(&desk)?, [Target::Answer(two.clone()), back]);

    // Dropped into nothing, a link asks what to lead to.
    let from = desk.pin(&answer(&two), "back");
    desk.drag(from, from + vec2(-60.0, 80.0));
    desk.click_text("New reply");
    assert_eq!(targets(&desk)?.len(), 3);
    let new = desk.answer();
    assert!(new.reply);
    assert_eq!(new.conditions, ["speaker.role == \"smith\""]);
    assert!(desk.editor.graph.places.contains_key(&answer(&new.id)));

    // A click on a node fills the fields. Four columns do not fit, so the
    // graph is shown from its beginning.
    desk.click_text("Arrange");
    let rect = desk.editor.graph.places[&answer(&one)];
    desk.click(rect.left_top() + vec2(24.0, 16.0));
    assert_eq!(desk.editor.selection.main(), Some(one.as_str()));
    desk.editor.undo(&mut desk.topics);
    desk.editor.undo(&mut desk.topics);
    assert_eq!(targets(&desk)?, [Target::Answer(two.clone())]);
    Ok(())
}

#[test]
fn choices_are_written_and_ordered_in_the_graph() -> Tested {
    let mut desk = Desk::new()?;
    let [one, ..] = desk.ids("harbor");
    let before = desk.topics.clone();
    let node = Node::Answer(one.clone());
    // What the player says is written first, and Enter goes on to the reply.
    for (choice, reply) in [("Why?", "Because."), ("Bye", "Go."), ("Who?", "Me.")] {
        let add = desk.pin(&node, "add") - vec2(17.0, 0.0);
        desk.click(add);
        desk.click_text("New choice with a reply");
        desk.write(choice);
        assert_eq!(desk.editor.selection.main(), Some(one.as_str()));
        desk.press(Modifiers::NONE, Key::Enter);
        desk.write(reply);
        assert!(desk.answer().reply);
        assert_eq!(desk.answer().text.get("en"), reply);
        desk.press(Modifiers::NONE, Key::Escape);
    }
    let choices = |desk: &Desk| {
        let found = desk.topics.answer(&one);
        let choices = found.map(|(_, answer)| answer.choices.as_slice());
        let texts = choices.unwrap_or_default().iter();
        texts
            .map(|it| it.text.get("en"))
            .collect::<Vec<_>>()
            .join(" ")
    };
    assert_eq!(choices(&desk), "Why? Bye Who?");
    // A click opens the field of any choice.
    desk.click_in("graph", "Bye");
    desk.write("!");
    assert_eq!(choices(&desk), "Why? Bye! Who?");
    // The reply is there already, so Enter only closes the field.
    desk.press(Modifiers::NONE, Key::Enter);
    assert_eq!(desk.editor.graph.writing, None);
    assert_eq!(desk.editor.selection.main(), Some(one.as_str()));
    // The last one goes to the top, in one step.
    let row = |desk: &mut Desk, text: &str| {
        let right = desk.pin(&node, text);
        right - vec2(50.0, 0.0)
    };
    let (from, to) = (row(&mut desk, "Who?"), row(&mut desk, "Why?"));
    desk.drag(from, to);
    assert_eq!(choices(&desk), "Who? Why? Bye!");
    // Let go on a row, a choice takes its place, also on the way down.
    desk.drag(to, from);
    assert_eq!(choices(&desk), "Why? Bye! Who?");
    desk.editor.undo(&mut desk.topics);
    assert_eq!(choices(&desk), "Who? Why? Bye!");
    desk.editor.undo(&mut desk.topics);
    assert_eq!(choices(&desk), "Why? Bye! Who?");
    // The same in the list below the text.
    let name = desk.find_text("Choice", 0);
    desk.drag(name, name + vec2(0.0, 300.0));
    assert_eq!(choices(&desk), "Bye! Who? Why?");
    // Every choice, text and reply is a step of its own.
    for _ in 0..11 {
        desk.editor.undo(&mut desk.topics);
    }
    assert_eq!(desk.topics, before);
    assert_eq!(desk.editor.undo_label(), None);
    Ok(())
}

#[test]
fn a_frame_is_drawn_with_the_right_button() -> Tested {
    let mut desk = Desk::new()?;
    desk.click_text("Whole topic");
    desk.click_text("Arrange");
    desk.frame(Vec::new());
    let [one, two, three] = desk.ids("harbor").map(Node::Answer);
    let places = desk.editor.graph.places.clone();
    let (first, second) = (places[&one], places[&two]);
    let begin = pos2(first.right() + 30.0, first.top() - 6.0);
    let end = pos2(second.center().x, second.center().y);
    desk.drag_with(PointerButton::Secondary, begin, end);
    // The view stays, and so do the nodes.
    assert_eq!(desk.editor.graph.places, places);
    assert_eq!(desk.editor.graph.framed, [one.clone(), two.clone()].into());
    let Node::Answer(id) = &two else { panic!() };
    assert!(desk.editor.selection.contains(id));
    assert_eq!(
        desk.editor.selection.main(),
        desk.topics
            .topic("harbor")
            .map(|it| it.answers[0].id.as_str())
    );
    // What is chosen moves together.
    let head = first.left_top() + vec2(30.0, 14.0);
    desk.drag(head, head + vec2(40.0, 25.0));
    let moved = &desk.editor.graph.places;
    let way = |node: &Node| moved[node].min - places[node].min;
    assert!(
        (way(&one) - vec2(40.0, 25.0)).length() < 8.0,
        "{:?}",
        way(&one)
    );
    assert!((way(&two) - way(&one)).length() < 0.1);
    assert_eq!(way(&three), vec2(0.0, 0.0));
    // The keys work on all of them.
    desk.press(Modifiers::NONE, Key::Delete);
    assert_eq!(desk.list().0, "three");
    desk.editor.undo(&mut desk.topics);
    // The wheel button moves the view, and a short click opens a menu.
    desk.frame(Vec::new());
    let before = desk.editor.graph.places.clone();
    desk.drag_with(PointerButton::Middle, begin, begin + vec2(30.0, 40.0));
    let after = desk.editor.graph.places.clone();
    assert!((after[&three].min - before[&three].min).length() > 30.0);
    desk.drag_with(
        PointerButton::Secondary,
        after[&three].center(),
        after[&three].center(),
    );
    assert!(desk.shows("Delete the answer"));
    Ok(())
}

#[test]
fn a_folded_window_leaves_its_name_and_its_room() -> Tested {
    let mut desk = Desk::new()?;
    let width = |desk: &Desk| {
        let places = desk.editor.graph.places.values();
        places.map(|rect| rect.left()).fold(f32::MAX, f32::min)
    };
    let before = width(&desk);
    let all = [
        Window::List,
        Window::Tree,
        Window::Conditions,
        Window::Write,
    ];
    desk.editor.windows.set(Window::List, false);
    desk.frame(Vec::new());
    assert!(desk.shows("Dialogue"));
    assert!(!desk.shows("What can be said by"));
    desk.editor.windows.set(Window::Tree, false);
    desk.frame(Vec::new());
    desk.frame(Vec::new());
    assert!(desk.shows("harbor"));
    assert!(!desk.shows("+ Answer"));
    let place = desk.find_text("harbor", 0);
    assert!(place.x < 70.0, "{place}");
    assert!(width(&desk) < before);
    // Any set of windows can be folded, and a name opens its window.
    for folded in 0..16 {
        for (at, window) in all.into_iter().enumerate() {
            desk.editor.windows.set(window, folded & (1 << at) == 0);
        }
        desk.frame(Vec::new());
        desk.frame(Vec::new());
        assert!(desk.shows("Conditions"), "{folded}");
    }
    // The names of the last two stand upright until the first is open.
    for name in [
        "Dialogue",
        "harbor",
        "Conditions",
        "⏷ Graph, text and result",
    ] {
        let place = desk.find_text(name, 0);
        desk.click(place);
    }
    assert!(all.into_iter().all(|it| desk.editor.windows.is_open(it)));
    Ok(())
}

#[test]
fn a_quest_is_written_from_the_first_entry_to_the_answer() -> Tested {
    let mut desk = Desk::new()?;
    let [_, two, _] = desk.ids("harbor");
    desk.click_in("lists", "Journal");
    desk.click_text("+ New quest");
    desk.write("The bell");
    desk.press(Modifiers::NONE, Key::Enter);
    assert_eq!(desk.editor.quest.as_deref(), Some("the_bell"));
    desk.click_text("+ Entry");
    desk.write("It is silent.");
    assert!(desk.shows("No answer writes this entry yet"));
    desk.click_text("+ Answer that writes it");
    desk.write("two");
    desk.press(Modifiers::NONE, Key::Enter);
    let entries = files::quest_entries(&desk.topics);
    let key = entries["the_bell"][0].clone();
    let (_, answer) = desk.topics.answer(&two).ok_or("no answer")?;
    assert_eq!(
        answer.effects,
        [format!("journal(\"the_bell\", \"{key}\")")]
    );
    assert_eq!(desk.topics.journal()[&key].get("en"), "It is silent.");
    // The conditions of that answer are the conditions of the entry.
    desk.frame(Vec::new());
    assert!(desk.shows("Only") || desk.shows("smith"));
    let places = &desk.editor.graph.places;
    assert!(places.contains_key(&Node::Answer(two.clone())));
    assert!(places.contains_key(&Node::Quest("the_bell".into())));
    // The checks and the talk know the quest before it is saved.
    let found = check(&desk.topics, &desk.catalog);
    assert!(!found.iter().any(|it| it.message.contains("the_bell")));
    desk.editor.undo(&mut desk.topics);
    let (_, answer) = desk.topics.answer(&two).ok_or("no answer")?;
    assert_eq!(answer.effects.len(), 0);
    Ok(())
}

#[test]
fn nobody_replies_to_a_call() -> Tested {
    let mut desk = Desk::new()?;
    let call = Topic {
        kind: limb_topics::Kind::Call,
        ..Topic::default()
    };
    let added = desk.topics.add_topic("shout", call);
    added.map_err(|error: IdError| error.to_string())?;
    let shout = desk.topics.insert_answer("shout", None, Answer::default());
    let shout = shout.ok_or("no answer")?;
    let [one, ..] = desk.ids("harbor");
    let (from, to) = (Node::Answer(shout.clone()), Node::Answer(one));
    desk.editor.link(&mut desk.topics, from, Pin::Add, to);
    assert!(desk.editor.refusal.is_some());
    let (_, answer) = desk.topics.answer(&shout).ok_or("no answer")?;
    assert_eq!(answer.choices, []);
    Ok(())
}

#[test]
fn a_property_gets_values_and_answers() -> Tested {
    let mut desk = Desk::new()?;
    let [one, two, _] = desk.ids("harbor");
    desk.click_in("lists", "NPC");
    desk.click_text("+ New property");
    desk.write("Race");
    desk.press(Modifiers::NONE, Key::Enter);
    desk.frame(Vec::new());
    desk.write("elf");
    desk.press(Modifiers::NONE, Key::Enter);
    assert!(desk.topics.speakers()["race"].contains("elf"));
    assert_eq!(desk.editor.value, Some(Fact::String("elf".into())));
    // The answers of smiths are found, and one more is added.
    let smith = Fact::String("smith".into());
    desk.editor
        .choose_value(&desk.topics, "role", Some(smith.clone()));
    desk.frame(Vec::new());
    assert_eq!(desk.editor.selection.main(), Some(two.as_str()));
    desk.editor.ask_for(&mut desk.topics, &one, "role", smith);
    desk.frame(Vec::new());
    desk.frame(Vec::new());
    let places = &desk.editor.graph.places;
    assert!(places.contains_key(&Node::Answer(one)));
    desk.click_in("second", "NPC");
    assert_eq!(desk.related(), ["person Mira 3"]);
    Ok(())
}

#[test]
fn an_npc_shows_all_their_dialogues() -> Tested {
    let mut desk = Desk::new()?;
    let [_, _, three] = desk.ids("lighthouse");
    desk.click_in("lists", "NPC");
    desk.click_in("lists", "Bram");
    assert_eq!(desk.editor.npc.as_deref(), Some("Bram"));
    let said = [
        "topic harbor",
        "one: harbor and old lighthouse",
        "three: harbor and old lighthouse",
        "topic lighthouse",
        "one: harbor and old lighthouse",
        "three: harbor and old lighthouse",
    ];
    assert_eq!(desk.related(), said);
    // An answer of any topic fills the fields, and the list stays.
    let place = desk.find_text("three: harbor and old lighthouse", 1);
    desk.click(place);
    assert_eq!(desk.editor.selection.main(), Some(three.as_str()));
    assert_eq!(desk.editor.topic, "lighthouse");
    assert_eq!(desk.related(), said);
    // Keys go over the topics too.
    desk.press(Modifiers::NONE, Key::ArrowUp);
    desk.press(Modifiers::NONE, Key::ArrowUp);
    assert_eq!(desk.editor.topic, "harbor");
    // A smith says more.
    desk.click_in("lists", "Mira");
    assert_eq!(desk.related().len(), 8);
    // Who has a dialogue of their own does not speak with these topics.
    let mira = desk.catalog.people.get_mut("Mira").ok_or("nobody")?;
    mira.dialogues.push("dialogues/mira.dialogue.ron".into());
    mira.elsewhere = true;
    desk.editor.refresh();
    assert_eq!(desk.related(), ["file dialogues/mira.dialogue.ron"]);
    let graph = "dialogues/mira.dialogue.ron";
    desk.click_in("second", graph);
    assert!(matches!(&desk.requests[..], [Request::Open(path)] if path == graph));
    Ok(())
}

#[test]
fn entries_are_listed_for_whoever_writes_them() -> Tested {
    let mut desk = Desk::new()?;
    let [_, two, _] = desk.ids("harbor");
    let quest = limb_topics::Quest {
        title: Some(Text::new("en", "The bell")),
        entries: Vec::new(),
    };
    desk.topics.quests_mut().insert("bell".into(), quest);
    let key = desk
        .editor
        .add_entry(&mut desk.topics, &desk.keys, "bell", "It is silent.");
    let (from, to) = (Node::Answer(two), Node::Entry(key.clone()));
    desk.editor.link(&mut desk.topics, from, Pin::Add, to);
    desk.editor.section = Section::People;
    desk.click_in("lists", "Bram");
    desk.click_in("second", "Journal");
    assert_eq!(desk.related(), [""; 0]);
    desk.click_in("lists", "Mira");
    let written = [
        "quest bell".to_owned(),
        format!("entry {key}"),
        "two: harbor and old lighthouse".to_owned(),
    ];
    assert_eq!(desk.related(), written);
    // The entry can be written right here, and a step back stays here.
    desk.click_in("second", "It is silent.");
    assert!(desk.editor.on_entry);
    assert_eq!(desk.editor.section, Section::People);
    desk.topics.journal_mut();
    desk.editor
        .edit_all(&mut desk.topics, "Edit", None, |topics| {
            topics.journal_mut().remove(&key);
        });
    desk.editor.undo(&mut desk.topics);
    desk.frame(Vec::new());
    assert_eq!(desk.editor.section, Section::People);
    assert_eq!(desk.related(), written);
    // From the quest the other way: who writes into it, and what they say.
    desk.click_in("second", "The bell");
    assert_eq!(desk.editor.section, Section::Journal);
    desk.click_in("second", "Dialogue");
    assert_eq!(desk.related(), ["topic harbor", &written[2]]);
    desk.click_in("second", "NPC");
    assert_eq!(desk.related(), ["person Mira 1"]);
    Ok(())
}

#[test]
fn a_topic_shows_everybody_who_talks_about_it() -> Tested {
    let mut desk = Desk::new()?;
    desk.click_in("second", "NPC");
    assert_eq!(desk.related(), ["person Bram 2", "person Mira 3"]);
    desk.editor
        .answer_tree
        .fold(&tree::folded_person("Mira"), true);
    assert_eq!(desk.related().len(), 5);
    // The name leads to everything Mira says.
    desk.click_in("second", "Mira  3  ");
    assert_eq!(desk.editor.section, Section::People);
    assert_eq!(desk.editor.npc.as_deref(), Some("Mira"));
    assert_eq!(desk.related().len(), 8);
    Ok(())
}

#[test]
fn looking_as_somebody_shows_what_they_can_say_and_keeps_the_order() -> Tested {
    let mut desk = Desk::new()?;
    let [one, _, three] = desk.ids("harbor");
    desk.editor.look_as(Some("Bram".into()));
    desk.frame(Vec::new());
    let rows = desk.editor.rows(&desk.topics, &desk.catalog);
    let ids: Vec<_> = rows.iter().filter_map(|row| row.answer()).collect();
    assert_eq!(ids, [one.as_str(), three.as_str()]);
    desk.press(Modifiers::ALT, Key::ArrowDown);
    assert!(desk.editor.refusal.is_some());
    assert_eq!(desk.list().0, "one two three");
    desk.press(Modifiers::NONE, Key::ArrowDown);
    assert_eq!(desk.list().1, Some(2));
    Ok(())
}

#[test]
fn a_talk_runs_in_the_panel() -> Tested {
    let mut desk = Desk::new()?;
    let hello = Answer {
        text: Text::new("en", "Ask about the harbor."),
        ..Answer::default()
    };
    desk.topics.insert_answer(GREETING, None, hello);
    desk.editor.refresh();
    desk.click_text("Talk");
    desk.find_text("Ask about the harbor.", 0);
    // Not the list on the left, but the button under the talk.
    let texts = desk.texts();
    let button = texts
        .iter()
        .find(|(text, rect)| text == "harbor" && rect.left() > 950.0);
    let button = button.map_or(pos2(0.0, 0.0), |(_, rect)| rect.center());
    desk.click(button);
    let texts = desk.texts();
    let said = "one: harbor and old lighthouse";
    assert!(
        texts
            .iter()
            .any(|(text, rect)| text == said && rect.left() > 950.0)
    );
    Ok(())
}

#[test]
fn every_part_can_be_drawn() -> Result<(), Box<dyn std::error::Error>> {
    let mut desk = Desk::new()?;
    desk.topics
        .add_topic(
            "shout",
            Topic {
                kind: limb_topics::Kind::Call,
                ..Topic::default()
            },
        )
        .map_err(|error: IdError| error.to_string())?;
    desk.editor.second = Some("ru".into());
    desk.editor.windows.set(Window::Side, true);
    for topic in [GREETING, "shout", "harbor"] {
        desk.go(topic, 0);
        for side in [Side::People, Side::Talk, Side::Problems, Side::Find] {
            desk.editor.side = side;
            desk.frame(Vec::new());
            desk.frame(Vec::new());
        }
    }
    let answer = Answer {
        effects: [
            "fact(\"rung\") = true",
            "fact(\"light.stage\") += 1",
            "journal(\"a\", \"b\")",
            "journal_status(\"a\", \"done\")",
            "give_item(\"a\", 1)",
            "take_item(\"a\", 1)",
            "event(\"a\")",
            "close(\"a\")",
            "((",
        ]
        .map(str::to_owned)
        .into(),
        conditions: [
            "item(\"a\") > 1",
            "visits(\"a\") > 0",
            "equipped(\"a\")",
            "a b",
        ]
        .map(str::to_owned)
        .into(),
        opens: vec!["lighthouse".into()],
        then: Then::Dialogue("a".into()),
        sound: Some("a.ogg".into()),
        ..Answer::default()
    };
    desk.topics.insert_answer("harbor", Some(0), answer);
    desk.editor.refresh();
    desk.go("harbor", 0);
    desk.frame(Vec::new());
    for section in Section::ALL {
        desk.editor.enter(section, &desk.topics, &desk.catalog);
        for inside in Section::ALL {
            desk.editor.show_inside(inside);
            desk.frame(Vec::new());
            desk.frame(Vec::new());
        }
    }
    Ok(())
}

/// A sign without a picture is drawn as an empty box.
#[test]
fn the_font_has_all_signs() -> Tested {
    let desk = &mut Desk::new()?;
    let sources = [
        include_str!("tree.rs"),
        include_str!("layout.rs"),
        include_str!("sections.rs"),
        include_str!("graph.rs"),
        include_str!("then.rs"),
        include_str!("topics.rs"),
        include_str!("describe.rs"),
        include_str!("talk.rs"),
        include_str!("when.rs"),
    ];
    let font = egui::FontId::proportional(13.0);
    let picture = |sign: char| {
        desk.ctx.fonts_mut(|fonts| {
            let color = egui::Color32::WHITE;
            let line = fonts.layout_no_wrap(sign.to_string(), font.clone(), color);
            line.rows[0].glyphs[0].uv_rect
        })
    };
    // No font has a picture for a private sign.
    let empty = picture('\u{E123}');
    for sign in sources.concat().chars().filter(|it| !it.is_ascii()) {
        assert_ne!(picture(sign), empty, "no picture for {sign:?}");
    }
    Ok(())
}

#[test]
fn content_that_disappears_is_not_shown() -> Tested {
    let mut desk = Desk::new()?;
    desk.go("lighthouse", 2);
    desk.topics.remove_topic("lighthouse");
    desk.editor.refresh();
    desk.frame(Vec::new());
    assert_eq!(desk.editor.topic, GREETING);
    assert_eq!(desk.editor.place().answer, None);
    Ok(())
}

#[test]
fn the_fields_of_a_menu_can_be_written() -> Tested {
    let desk = &mut Desk::new()?;
    desk.topics.args.insert("speaker".into(), "speaker".into());
    desk.click_text("Values");
    desk.click_text("speaker");
    assert!(desk.shows("Each is an expression"));
    desk.press(Modifiers::NONE, Key::End);
    desk.frame(vec![Event::Text(".name".into())]);
    assert_eq!(desk.topics.args["speaker"], "speaker.name");
    desk.press(Modifiers::NONE, Key::Escape);

    desk.editor.turn_to_topic("harbor");
    desk.click_text("Forms");
    // The first one is the language of the answer.
    let place = desk.find_text("en", 1) + vec2(0.0, 30.0);
    desk.click(place);
    desk.frame(vec![Event::Text("harbors".into())]);
    let harbor = desk.topics.topic("harbor").ok_or("no topic")?;
    assert_eq!(harbor.forms.get("en"), "harbors");
    Ok(())
}

#[test]
fn a_topic_itself_can_be_selected_and_has_settings() -> Tested {
    let mut desk = Desk::new()?;
    let node = Node::Topic("lighthouse".into());
    desk.click_in("lists", "old lighthouse");
    // It is active everywhere, and none of its answers is.
    assert!(desk.editor.on_topic());
    assert_eq!(desk.editor.selection.main(), None);
    assert_eq!(desk.editor.graph.selected, Some(node.clone()));
    // Every answer is linked to it at once.
    assert_eq!(desk.editor.graph.places.len(), 4);
    assert!(desk.shows("Answer 3"));
    // Conditions are shared by all answers.
    desk.click_text("+ Condition");
    desk.click_text("Fact");
    let conditions = |desk: &Desk| {
        let topic = desk.topics.topic("lighthouse");
        topic.map_or(Vec::new(), |topic| topic.conditions.clone())
    };
    assert_eq!(conditions(&desk), ["fact(\"light.stage\") >= 0"]);
    let role = desk.find_text("any", 1);
    desk.click(role);
    desk.click_in("conditions", "guard");
    desk.press(Modifiers::NONE, Key::Escape);
    assert_eq!(conditions(&desk)[1], "speaker.role == \"guard\"");
    assert!(desk.shows("topic · light.stage ≥ 0 · guard"));
    // Bram is a guard, and Mira could say only what is not for all.
    desk.click_in("second", "NPC");
    assert_eq!(desk.related(), ["person Bram 2"]);
    desk.click_in("second", "Dialogue");
    // A click on its node comes back from an answer, and so does a step.
    desk.click_text("+ Answer");
    assert_eq!(desk.list(), ("one two three ".into(), Some(3)));
    desk.click_text("Arrange");
    let place = desk.editor.graph.places[&node];
    desk.click(place.left_top() + vec2(30.0, 14.0));
    assert!(desk.editor.on_topic());
    for _ in 0..3 {
        desk.editor.undo(&mut desk.topics);
    }
    assert_eq!(conditions(&desk), Vec::<String>::new());
    assert!(desk.editor.on_topic());
    assert_eq!(desk.editor.undo_label(), None);
    Ok(())
}

#[test]
fn topics_unfold_like_folders() -> Tested {
    let mut desk = Desk::new()?;
    let [one, two, _] = desk.ids("lighthouse");
    desk.lead(&one, "Why?", Target::Answer(two.clone()));
    desk.lead(&one, "Bye.", Target::Topic("harbor".into()));
    desk.topics.edit_answer(&two, |answer| answer.reply = true);
    desk.editor.refresh();
    let inside = |desk: &mut Desk, text: &str| {
        let texts = desk.texts();
        let shown = |(it, rect): &&(String, Rect)| it == text && rect.right() < 232.0;
        texts.iter().find(shown).map(|(_, rect)| rect.center())
    };
    let sign = |desk: &mut Desk, text: &str| {
        let texts = desk.texts();
        let mut texts = texts.iter().filter(|(_, rect)| rect.right() < 232.0);
        let found = texts.find(|(it, _)| it == text);
        found.map_or(Pos2::ZERO, |(_, rect)| rect.left_center() - vec2(13.0, 0.0))
    };
    let first = "one: harbor and old lighthouse";
    assert_eq!(inside(&mut desk, first), None);
    let plus = sign(&mut desk, "old lighthouse");
    desk.click(plus);
    // Unfolding selects nothing.
    assert_eq!(desk.editor.topic, "harbor");
    assert!(inside(&mut desk, first).is_some());
    assert_eq!(inside(&mut desk, "\"Why?\""), None);
    let plus = sign(&mut desk, first);
    desk.click(plus);
    // What is inside can be selected as well.
    let place = inside(&mut desk, first).ok_or("no answer")?;
    desk.click(place);
    assert_eq!(desk.editor.topic, "lighthouse");
    assert_eq!(desk.editor.selection.main(), Some(one.as_str()));
    let place = inside(&mut desk, "\"Bye.\"").ok_or("no choice")?;
    desk.click(place);
    let bye = (one.clone(), "c2".to_owned());
    assert_eq!(desk.editor.selection.choice(), Some(bye));
    assert_eq!(desk.editor.graph.selected, Some(Node::Answer(one.clone())));
    // The keys mean the choice now, not its answer.
    desk.press(Modifiers::ALT, Key::ArrowUp);
    assert_eq!(desk.answer().choices[0].text.get("en"), "Bye.");
    desk.press(Modifiers::NONE, Key::Delete);
    assert_eq!(desk.answer().choices.len(), 1);
    assert_eq!(desk.editor.selection.choice(), None);
    assert_eq!(desk.editor.selection.main(), Some(one.as_str()));
    // Down to the choice and its reply, and all the way back.
    desk.press(Modifiers::NONE, Key::ArrowDown);
    desk.press(Modifiers::NONE, Key::ArrowDown);
    assert_eq!(desk.editor.selection.main(), Some(two.as_str()));
    for _ in 0..3 {
        desk.press(Modifiers::NONE, Key::ArrowUp);
    }
    assert!(desk.editor.on_topic());
    assert_eq!(desk.editor.topic, "lighthouse");
    desk.press(Modifiers::NONE, Key::ArrowLeft);
    assert_eq!(inside(&mut desk, first), None);
    Ok(())
}

#[test]
fn the_wheel_zooms_the_graph_and_fingers_move_it() -> Tested {
    let mut desk = Desk::new()?;
    let node = Node::Topic("harbor".into());
    desk.click_text("Arrange");
    let turn = |desk: &mut Desk, phase, lines: f32| {
        let wheel = Event::MouseWheel {
            unit: egui::MouseWheelUnit::Line,
            delta: vec2(0.0, lines),
            phase,
            modifiers: Modifiers::NONE,
        };
        desk.frame(vec![wheel]);
        for _ in 0..30 {
            desk.frame(Vec::new());
        }
        let graph = &desk.editor.graph;
        (graph.places[&node], graph.to_global.scaling)
    };
    let (before, scale) = turn(&mut desk, egui::TouchPhase::Move, 0.0);
    let pointer = before.left_top();
    desk.frame(vec![Event::PointerMoved(pointer)]);
    let (nearer, larger) = turn(&mut desk, egui::TouchPhase::Move, 1.0);
    assert!(larger > scale * 1.15, "{scale} {larger}");
    // What is under the pointer stays.
    assert!((nearer.min - before.min).length() < 1.0);
    assert!(nearer.width() > before.width() * 1.15);
    let (_, back) = turn(&mut desk, egui::TouchPhase::Move, -1.0);
    assert!((back - scale).abs() < 0.01);
    // It stops at both ends.
    assert_eq!(turn(&mut desk, egui::TouchPhase::Move, 50.0).1, 1.5);
    assert_eq!(turn(&mut desk, egui::TouchPhase::Move, -90.0).1, 0.2);
    // Two fingers on a trackpad begin, and then they move the graph.
    let (still, small) = turn(&mut desk, egui::TouchPhase::Start, 0.0);
    let (moved, same) = turn(&mut desk, egui::TouchPhase::Move, 1.0);
    assert_eq!(small, same);
    assert!(moved.top() > still.top() + 30.0);
    // Over a list the wheel is not for the graph.
    turn(&mut desk, egui::TouchPhase::End, 0.0);
    desk.frame(vec![Event::PointerMoved(pos2(100.0, 200.0))]);
    assert_eq!(turn(&mut desk, egui::TouchPhase::Move, 5.0).1, same);
    Ok(())
}

#[test]
fn whoever_has_nothing_to_say_has_an_empty_graph() -> Tested {
    let mut desk = Desk::new()?;
    let mira = desk.catalog.people.get_mut("Mira").ok_or("nobody")?;
    mira.elsewhere = true;
    desk.editor.refresh();
    desk.click_in("lists", "NPC");
    desk.click_in("lists", "Mira");
    assert!(desk.shows("They have nothing to say yet"));
    assert!(desk.editor.graph.places.is_empty());
    desk.click_in("lists", "Bram");
    assert!(!desk.editor.graph.places.is_empty());
    Ok(())
}

/// Letters differ in width, and the columns of the graph do not.
#[test]
fn nodes_with_wide_letters_stay_in_their_columns() -> Tested {
    let desk = &mut Desk::new()?;
    let [one, two, _] = desk.ids("harbor");
    let wide = "ШИРОКАЯ ЩЕДРАЯ МАШИНА ЖЕЛЕЗНОЙ ДОРОГИ";
    desk.topics.edit_topic("harbor", |topic| {
        topic.name = Text::new("en", wide);
        for answer in &mut topic.answers {
            answer.text = Text::new("en", wide);
            answer.conditions = vec!["speaker.role == \"ШИРОКАЯ ЩЕДРАЯ МАШИНА\"".into()];
        }
    });
    desk.lead(&one, wide, Target::Answer(two.clone()));
    desk.go("harbor", 0);
    desk.click_text("Whole topic");
    desk.click_text("Arrange");
    let graph = &desk.editor.graph;
    assert!(graph.places.len() >= 4);
    for (node, rect) in &graph.places {
        let width = rect.width() / graph.to_global.scaling;
        assert!(width <= crate::graph::WIDTH, "{node:?}: {width}");
    }
    assert!(desk.shows("ШИРОКАЯ") && desk.shows("…"));
    Ok(())
}
