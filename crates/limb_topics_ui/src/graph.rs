//! The graph: where a topic, a quest or a kind of speakers leads. Every wire
//! is a link that can be drawn, moved and cut.

use std::{
    cmp::Ordering,
    collections::{BTreeMap, BTreeSet},
    ops::RangeInclusive,
    sync::Arc,
};

use egui::{
    Button, Color32, CursorIcon, Frame, Galley, Id, Key as KeyName, Label, LayerId, Order, Painter,
    PointerButton, Pos2, Rect, RichText, Sense, Stroke, StrokeKind, TextEdit, TextStyle,
    TextWrapMode, Ui, Vec2, WidgetText, emath::TSTransform, pos2, vec2,
};
use egui_snarl::{
    InPin, InPinId, NodeId, OutPin, OutPinId, Snarl,
    ui::{AnyPins, PinInfo, PinPlacement, SnarlPin, SnarlStyle, SnarlViewer, SnarlWidget},
};
use limb_topics::{Answer, Catalog, Keys, Kind, Target, Topics, files};

use crate::{
    Editor, Part, Section, Version,
    describe::{EMPTY, Names, cut},
    links::{Act, LinkMenu, Node, Pin, about, finishes, landing, writes},
    pick::menu_list,
    tree::{Parent, Selection},
    warning_color,
    wheel::{Wheel, is_over},
};

/// More nodes than this are no help to anybody.
const LIMIT: usize = 300;
const COLUMN: f32 = 250.0;
/// How wide a node can be.
pub const WIDTH: f32 = 215.0;
/// The part of it that is left for a text, beside pins and margins.
const TEXT_WIDTH: f32 = WIDTH - 60.0;
const GAP: f32 = 18.0;
const ROW: f32 = 24.0;
/// The room of a node that has one row of pins.
const NODE: f32 = 66.0;
/// Letters of a name that a node shows.
const LETTERS: usize = 30;
const READABLE: f32 = 0.85;
/// Behind what fills the fields.
const SELECTED: Color32 = Color32::from_rgb(35, 75, 110);
const SCALES: RangeInclusive<f32> = 0.2..=1.5;

/// A node with its pins and where they lead.
#[derive(Clone, Debug)]
pub struct Shown {
    node: Node,
    pins: Vec<(Pin, Vec<Node>)>,
}

#[derive(PartialEq)]
struct Key {
    section: Section,
    root: String,
    /// The answer a branch begins with.
    head: Option<String>,
    language: String,
    version: Version,
    changes: u64,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Look {
    #[default]
    Stay,
    /// Show the whole graph, or its beginning when it is large.
    Whole,
    /// Show the selected node, if it is out of sight.
    Selected,
}

#[derive(Default)]
pub struct Graph {
    view: Snarl<Shown>,
    key: Option<Key>,
    /// Only the branch of the selected answer, not the whole topic.
    branch: bool,
    /// Topics whose answers are shown next to them.
    expanded: BTreeSet<String>,
    /// Counts changes of what is shown.
    changes: u64,
    /// Where the user has put nodes. It is not saved.
    moved: BTreeMap<Node, Pos2>,
    laid: BTreeMap<Node, Pos2>,
    area: Option<Rect>,
    look: Look,
    /// The node of what the fields show.
    pub selected: Option<Node>,
    /// What a frame was drawn around. It moves together.
    pub framed: BTreeSet<Node>,
    /// Where the right button went down. The frame begins there.
    frame_from: Option<Pos2>,
    /// The choice whose text is being written in its node.
    pub writing: Option<Parent>,
    /// Where the graph was in the last frame.
    canvas: Option<Rect>,
    pub to_global: TSTransform,
    /// Nodes on the screen, for the tests.
    pub places: BTreeMap<Node, Rect>,
    cut_off: bool,
}

impl Graph {
    pub fn expand(&mut self, topic: String) {
        if !self.expanded.remove(&topic) {
            self.expanded.insert(topic);
        }
        self.changes += 1;
    }

    /// Put nodes in columns: what follows stands to the right.
    fn lay_out(&mut self, nodes: Vec<Placed>) {
        self.view = Snarl::new();
        self.laid.clear();
        self.area = None;
        let mut ids = BTreeMap::new();
        for Placed { shown, pos } in nodes {
            let height = height(&shown);
            self.laid.insert(shown.node.clone(), pos);
            let pos = self.moved.get(&shown.node).copied().unwrap_or(pos);
            let rect = Rect::from_min_size(pos, vec2(WIDTH, height));
            self.area = Some(self.area.map_or(rect, |area| area.union(rect)));
            let node = shown.node.clone();
            ids.insert(node, self.view.insert_node(pos, shown));
        }
        let mut wires = Vec::new();
        for (id, shown) in self.view.nodes_ids_data() {
            for (output, (_, targets)) in shown.value.pins.iter().enumerate() {
                for target in targets {
                    if let Some(to) = ids.get(target) {
                        let from = OutPinId { node: id, output };
                        wires.push((
                            from,
                            InPinId {
                                node: *to,
                                input: 0,
                            },
                        ));
                    }
                }
            }
        }
        for (from, to) in wires {
            self.view.connect(from, to);
        }
    }

    /// Take over where the user has put a node. What is `chosen` together
    /// with it moves as well.
    fn follow(&mut self, selection: &Selection) {
        let chosen = |node: &Node| {
            let answer = matches!(node, Node::Answer(id) if selection.contains(id));
            answer || self.framed.contains(node)
        };
        let before = |shown: &Shown| {
            let place = self.moved.get(&shown.node);
            place.or(self.laid.get(&shown.node)).copied()
        };
        let mut nodes = self.view.nodes_pos();
        let dragged = nodes.find_map(|(pos, shown)| {
            let way = pos - before(shown)?;
            (way != Vec2::ZERO).then(|| (shown.node.clone(), way))
        });
        let Some((dragged, way)) = dragged else {
            return;
        };
        let together = chosen(&dragged);
        let nodes = self.view.nodes_pos();
        let nodes = nodes.filter(|(_, it)| it.node == dragged || together && chosen(&it.node));
        let moved = nodes.filter_map(|(_, it)| Some((it.node.clone(), before(it)? + way)));
        let moved: Vec<(Node, Pos2)> = moved.collect();
        self.moved.extend(moved);
        for shown in self.view.nodes_info_mut() {
            if let Some(place) = self.moved.get(&shown.value.node) {
                shown.pos = *place;
            }
        }
    }
}

/// Draws over the nodes.
fn above(ui: &Ui, canvas: Rect) -> Painter {
    let layer = LayerId::new(Order::Foreground, Id::new("topics-graph-above"));
    ui.ctx().layer_painter(layer).with_clip_rect(canvas)
}

/// A text that is cut where the room for it in a node ends.
fn fitting(ui: &Ui, text: RichText) -> Arc<Galley> {
    let cut = Some(TextWrapMode::Truncate);
    WidgetText::from(text).into_galley(ui, cut, TEXT_WIDTH, TextStyle::Body)
}

fn height(shown: &Shown) -> f32 {
    NODE + ROW * shown.pins.len().saturating_sub(1) as f32
}

struct Placed {
    shown: Shown,
    pos: Pos2,
}

/// Walks from the first node along the links.
struct Builder<'a> {
    topics: &'a Topics,
    section: Section,
    /// The topic whose answers are shown, and the only one of them, if any.
    topic: &'a str,
    head: Option<&'a str>,
    expanded: &'a BTreeSet<String>,
    free: Vec<f32>,
    seen: BTreeSet<Node>,
    placed: Vec<Placed>,
    cut_off: bool,
}

impl Builder<'_> {
    fn pins(&self, node: &Node) -> Vec<(Pin, Vec<Node>)> {
        match node {
            Node::Topic(id) => {
                if id != self.topic && !self.expanded.contains(id) {
                    return Vec::new();
                }
                let answers = self.topics.topic(id).into_iter();
                let answers = answers.flat_map(|topic| &topic.answers);
                let head = self.head.filter(|_| id == self.topic);
                let shown = |answer: &&Answer| match head {
                    Some(head) => answer.id == head,
                    None => !answer.reply,
                };
                let answers = answers.filter(shown);
                let nodes = answers.map(|answer| Node::Answer(answer.id.clone()));
                vec![(Pin::Answers, nodes.collect())]
            }
            Node::Answer(id) => match self.topics.answer(id) {
                Some((_, answer)) if self.section != Section::People => {
                    answer_pins(answer, self.section == Section::Journal)
                }
                _ => Vec::new(),
            },
            Node::Entry(_) | Node::Quest(_) | Node::Value => Vec::new(),
        }
    }

    /// Returns the place of the node and its height.
    fn visit(&mut self, node: Node, column: usize) -> Option<(f32, f32)> {
        if self.seen.len() >= LIMIT {
            self.cut_off = true;
            return None;
        }
        if !self.seen.insert(node.clone()) {
            return None;
        }
        let pins = self.pins(&node);
        let next: Vec<Node> = pins.iter().flat_map(|(_, nodes)| nodes).cloned().collect();
        let shown = Shown { node, pins };
        let height = height(&shown);
        let after: Vec<_> = next
            .into_iter()
            .filter_map(|node| self.visit(node, column + 1))
            .collect();
        let middle = match (after.first(), after.last()) {
            (Some((first, _)), Some((last, end))) => (first + last + end - height) / 2.0,
            _ => 0.0,
        };
        let y = self.put(shown, column, middle.max(0.0));
        Some((y, height))
    }

    fn put(&mut self, shown: Shown, column: usize, y: f32) -> f32 {
        if self.free.len() <= column {
            self.free.resize(column + 1, 0.0);
        }
        let height = height(&shown);
        let y = y.max(self.free[column]);
        self.free[column] = y + height + GAP;
        let pos = pos2(column as f32 * COLUMN, y);
        self.placed.push(Placed { shown, pos });
        y
    }
}

fn answer_pins(answer: &Answer, journal: bool) -> Vec<(Pin, Vec<Node>)> {
    let mut pins = Vec::new();
    if !journal {
        for choice in &answer.choices {
            let to = choice.to.iter().map(|target| match target {
                Target::Answer(id) => Node::Answer(id.clone()),
                Target::Topic(id) => Node::Topic(id.clone()),
            });
            pins.push((Pin::Choice(choice.id.clone()), to.collect()));
        }
        if !answer.opens.is_empty() {
            let opens = answer.opens.iter().cloned().map(Node::Topic);
            pins.push((Pin::Opens, opens.collect()));
        }
    }
    let effects = answer.effects.iter();
    let mut written: Vec<Node> = effects
        .filter_map(|effect| Some(Node::Entry(writes(effect)?.1)))
        .collect();
    if journal {
        let effects = answer.effects.iter();
        written.extend(effects.filter_map(|effect| Some(Node::Quest(finishes(effect)?))));
    }
    if journal || !written.is_empty() {
        pins.push((Pin::Writes, written));
    }
    if !journal {
        pins.push((Pin::Add, Vec::new()));
    }
    pins
}

impl Editor {
    pub(crate) fn graph_ui(
        &mut self,
        ui: &mut Ui,
        topics: &mut Topics,
        catalog: &Catalog,
        keys: &Keys,
    ) {
        self.update_graph(topics);
        let selected = match self.on_entry {
            true => self.entry.clone().map(Node::Entry),
            false if self.on_topic() => Some(Node::Topic(self.topic.clone())),
            false => self.selection.main().map(|id| Node::Answer(id.to_owned())),
        };
        if self.graph.selected != selected {
            self.graph.selected.clone_from(&selected);
            if self.graph.look == Look::Stay {
                self.graph.look = Look::Selected;
            }
        }
        let size = ui.available_size().max(Vec2::ZERO);
        let canvas = Rect::from_min_size(ui.next_widget_position(), size);
        let mut graph = std::mem::take(&mut self.graph);
        // Whoever selects something else is done with the frame.
        if graph.framed.iter().any(|node| match node {
            Node::Answer(id) => {
                let own = topics.answer(id).is_some_and(|(it, _)| it == self.topic);
                own && !self.selection.contains(id)
            }
            _ => false,
        }) {
            graph.framed.clear();
        }
        graph.places.clear();
        let secondary = PointerButton::Secondary;
        let pointer = ui.input(|input| input.pointer.clone());
        if pointer.button_pressed(secondary) && !pointer.primary_down() {
            let pos = pointer.interact_pos();
            graph.frame_from = pos.filter(|pos| is_over(ui, canvas, *pos));
        }
        // The windows find their sizes in the first frames.
        let settled = graph.canvas == Some(canvas);
        if !settled {
            ui.ctx().request_repaint();
        }
        let mut viewer = Viewer {
            names: self.names(topics, catalog),
            menu: LinkMenu::new(self.names(topics, catalog), self.quests(topics, catalog)),
            property: self.property.as_deref(),
            value: self.value.as_ref(),
            topic: (self.graph_about() == Section::Dialogue).then_some(self.topic.as_str()),
            selected,
            selection: &self.selection,
            framed: &graph.framed,
            hold: graph.frame_from.map(|_| graph.to_global),
            wheel: Wheel::take(ui, canvas),
            writing: graph.writing.take(),
            still_writing: None,
            rows: Vec::new(),
            dragged: None,
            expanded: &graph.expanded,
            look: match settled {
                true => std::mem::take(&mut graph.look),
                false => Look::Stay,
            },
            area: graph.area,
            canvas,
            moved: match graph.canvas.replace(canvas) {
                Some(old) => canvas.center() - old.center(),
                None => Vec2::ZERO,
            },
            places: &mut graph.places,
            to_global: TSTransform::default(),
        };
        if size.min_elem() > 20.0 {
            // Pins on the edge of a node leave its texts readable.
            let style = SnarlStyle {
                pin_placement: Some(PinPlacement::Edge),
                pin_size: Some(10.0),
                collapsible: Some(false),
                min_scale: Some(*SCALES.start()),
                max_scale: Some(*SCALES.end()),
                ..SnarlStyle::new()
            };
            SnarlWidget::new()
                .id_salt("topics-graph")
                .style(style)
                .min_size(size)
                .max_size(size)
                .show(&mut graph.view, &mut viewer, ui);
        }
        let mut acts = viewer.menu.acts;
        graph.to_global = viewer.to_global;
        graph.writing = viewer.still_writing;
        let (rows, dragged) = (viewer.rows, viewer.dragged);
        if let Some((choice, dropped)) = dragged
            && let Some(rect) = graph.places.get(&Node::Answer(choice.0.clone()))
            && let Some(pos) = pointer.interact_pos()
            && rect.expand(ROW * 2.0).contains(pos)
        {
            let rows = rows.iter().filter(|(parent, _)| parent.0 == choice.0);
            let rows: Vec<&(Parent, f32)> = rows.collect();
            let from = rows.iter().position(|(parent, _)| *parent == choice);
            let half = ROW * graph.to_global.scaling / 2.0;
            let mut edges: Vec<f32> = rows.iter().map(|(_, y)| y - half).collect();
            edges.extend(rows.last().map(|(_, y)| y + half));
            let place = landing(&edges, from.unwrap_or_default(), pos.y);
            if dropped {
                acts.push(Act::MoveChoice(choice, place));
            } else if let Some(y) = edges.get(place) {
                let line = Stroke::new(2.0, ui.visuals().hyperlink_color);
                above(ui, canvas).hline(rect.x_range(), *y, line);
            }
        }
        if let Some((from, to)) = graph.frame_from.zip(pointer.interact_pos()) {
            let frame = Rect::from_two_pos(from, to);
            // The same press can be a click that opens a menu.
            let drawn = pointer.is_decidedly_dragging();
            if drawn {
                let color = ui.visuals().hyperlink_color;
                let line = Stroke::new(1.0, color);
                let fill = color.gamma_multiply(0.12);
                above(ui, canvas).rect(frame, 0.0, fill, line, StrokeKind::Inside);
            }
            if !pointer.button_down(secondary) {
                graph.frame_from = None;
                let caught = graph.places.iter().filter(|(_, it)| it.intersects(frame));
                let mut caught: Vec<(&Node, Pos2)> =
                    caught.map(|(node, rect)| (node, rect.min)).collect();
                // The first of them fills the fields.
                caught.sort_by(|(_, a), (_, b)| {
                    (a.x, a.y)
                        .partial_cmp(&(b.x, b.y))
                        .unwrap_or(Ordering::Equal)
                });
                if drawn && !caught.is_empty() {
                    let caught = caught.into_iter().map(|(node, _)| node.clone());
                    acts.push(Act::Frame(caught.collect()));
                }
            }
        }
        graph.follow(&self.selection);
        self.graph = graph;
        for act in acts {
            self.act(topics, catalog, keys, act);
        }
    }

    /// What to show, next to the name of the window.
    pub(crate) fn graph_head_ui(&mut self, ui: &mut Ui) {
        if self.graph_about() == Section::Dialogue {
            for (branch, text, hint) in [
                (false, "Whole topic", "Every answer of the topic"),
                (true, "Branch", "The selected answer and what follows it"),
            ] {
                let button = Button::selectable(self.graph.branch == branch, text).small();
                if ui.add(button).on_hover_text(hint).clicked() {
                    self.graph.branch = branch;
                }
            }
        }
        let button = ui.add(Button::new("Arrange").small());
        let hint = "Put the nodes into columns and show all of them";
        if button.on_hover_text(hint).clicked() {
            self.graph.moved.clear();
            self.graph.changes += 1;
            self.graph.look = Look::Whole;
        }
        if self.graph.cut_off {
            let text = format!("The first {LIMIT} nodes");
            ui.colored_label(warning_color(ui), text);
        }
    }

    /// A journal entry is shown with its quest, and what an NPC says with its
    /// topic.
    pub(crate) fn graph_about(&self) -> Section {
        match self.section {
            _ if self.on_entry => Section::Journal,
            Section::People if self.npc.is_some() => Section::Dialogue,
            section => section,
        }
    }

    fn update_graph(&mut self, topics: &Topics) {
        let about = self.graph_about();
        // Whoever has nothing to say is no part of the topic chosen before.
        let silent = self.npc.is_some() && self.selection.main().is_none();
        let root = match about {
            Section::Dialogue if self.section == Section::People && silent => String::new(),
            Section::Dialogue => self.topic.clone(),
            Section::Journal => self.quest.clone().unwrap_or_default(),
            Section::People => format!("{:?}{:?}", self.property, self.value),
        };
        let branch = about == Section::Dialogue && self.graph.branch;
        let main = self.selection.main().filter(|_| branch).map(str::to_owned);
        let head = main.map(|main| self.head_of(topics, &main));
        let key = Key {
            section: about,
            root,
            head,
            language: self.language.clone(),
            version: self.version(),
            changes: self.graph.changes,
        };
        if self.graph.key.as_ref() == Some(&key) {
            return;
        }
        let same = self.graph.key.as_ref().is_some_and(|old| {
            (old.section, &old.root, &old.head) == (key.section, &key.root, &key.head)
        });
        if !same {
            self.graph.look = Look::Whole;
        }
        let expanded = std::mem::take(&mut self.graph.expanded);
        let mut builder = Builder {
            topics,
            section: about,
            topic: &self.topic,
            head: key.head.as_deref(),
            expanded: &expanded,
            free: Vec::new(),
            seen: BTreeSet::new(),
            placed: Vec::new(),
            cut_off: false,
        };
        match about {
            Section::Dialogue if key.root.is_empty() => {}
            Section::Dialogue => {
                builder.visit(Node::Topic(self.topic.clone()), 0);
            }
            Section::Journal => self.quest_graph(&mut builder),
            Section::People => self.value_graph(&mut builder),
        }
        let (placed, cut_off) = (builder.placed, builder.cut_off);
        self.graph.expanded = expanded;
        self.graph.cut_off = cut_off;
        self.graph.lay_out(placed);
        self.graph.key = Some(key);
    }

    /// Answers, the entries they write and the quest.
    fn quest_graph(&self, builder: &mut Builder<'_>) {
        let Some(quest) = &self.quest else {
            return;
        };
        let entries = files::quest_entries(builder.topics);
        let entries = entries.get(quest).cloned().unwrap_or_default();
        let mut writers: BTreeMap<&str, Vec<&Answer>> = BTreeMap::new();
        let mut others = Vec::new();
        for (_, answer) in builder.topics.answers() {
            let mut writer = false;
            let keys = answer.effects.iter().filter_map(|it| writes(it));
            for (_, key) in keys {
                if let Some(entry) = entries.iter().find(|entry| **entry == key) {
                    writers.entry(entry).or_default().push(answer);
                    writer = true;
                }
            }
            let mut finished = answer.effects.iter().filter_map(|it| finishes(it));
            if !writer && finished.any(|it| it == *quest) {
                others.push(answer);
            }
        }
        let put = |builder: &mut Builder<'_>, answer: &Answer, y: f32| {
            let node = Node::Answer(answer.id.clone());
            if builder.placed.len() >= LIMIT || !builder.seen.insert(node.clone()) {
                return None;
            }
            let pins = builder.pins(&node);
            Some(builder.put(Shown { node, pins }, 0, y))
        };
        let mut first = None;
        let mut last = 0.0;
        for entry in &entries {
            let top = builder.free.get(1).copied().unwrap_or_default();
            let answers = writers.get(entry.as_str()).into_iter().flatten();
            let ys: Vec<f32> = answers
                .filter_map(|answer| put(builder, answer, top))
                .collect();
            let shown = Shown {
                node: Node::Entry(entry.clone()),
                pins: vec![(Pin::Quest, vec![Node::Quest(quest.clone())])],
            };
            last = builder.put(shown, 1, ys.first().copied().unwrap_or(top));
            first.get_or_insert(last);
        }
        for answer in others {
            put(builder, answer, 0.0);
        }
        let shown = Shown {
            node: Node::Quest(quest.clone()),
            pins: Vec::new(),
        };
        builder.put(shown, 2, (first.unwrap_or_default() + last) / 2.0);
    }

    /// A value and the answers that ask for it.
    fn value_graph(&self, builder: &mut Builder<'_>) {
        let Some((property, value)) = self.property.as_ref().zip(self.value.as_ref()) else {
            return;
        };
        let mut nodes = Vec::new();
        for (_, answer) in builder.topics.answers() {
            let one = about(answer, property).map(|(_, one)| one);
            if one.is_some_and(|one| !one.not && one.values.contains(value)) {
                nodes.push(Node::Answer(answer.id.clone()));
            }
        }
        builder.cut_off = nodes.len() > LIMIT;
        nodes.truncate(LIMIT);
        let mut last = 0.0;
        for node in &nodes {
            let node = node.clone();
            last = builder.put(
                Shown {
                    node,
                    pins: Vec::new(),
                },
                1,
                0.0,
            );
        }
        let shown = Shown {
            node: Node::Value,
            pins: vec![(Pin::Asks, nodes)],
        };
        builder.put(shown, 0, last / 2.0);
    }
}

struct Viewer<'a> {
    names: Names<'a>,
    menu: LinkMenu<'a>,
    property: Option<&'a str>,
    value: Option<&'a limb_gameplay::Fact>,
    /// The topic the graph begins with.
    topic: Option<&'a str>,
    selected: Option<Node>,
    selection: &'a Selection,
    framed: &'a BTreeSet<Node>,
    /// The view stays as it was while a frame is drawn.
    hold: Option<TSTransform>,
    wheel: Option<Wheel>,
    writing: Option<Parent>,
    /// What is written in the next frame.
    still_writing: Option<Parent>,
    /// The middle of every choice, from the top.
    rows: Vec<(Parent, f32)>,
    /// The choice that is being dragged, and whether it was let go.
    dragged: Option<(Parent, bool)>,
    expanded: &'a BTreeSet<String>,
    look: Look,
    area: Option<Rect>,
    canvas: Rect,
    /// How far the middle of the canvas went when a window was folded.
    moved: Vec2,
    places: &'a mut BTreeMap<Node, Rect>,
    to_global: TSTransform,
}

impl Viewer<'_> {
    /// The two lines of a node.
    fn lines(&self, node: &Node) -> (String, String) {
        let names = &self.names;
        match node {
            Node::Topic(id) => {
                let topic = names.topics.topic(id);
                let kind = match topic.map(|topic| topic.kind) {
                    Some(Kind::Greeting) => "said first",
                    Some(Kind::Topic) => "topic",
                    Some(Kind::Call) => "call",
                    None => "gone",
                };
                let mut second = kind.to_owned();
                for source in topic.into_iter().flat_map(|topic| &topic.conditions) {
                    second += &format!(" · {}", names.condition(source).1);
                }
                (cut(names.topic(id), LETTERS), cut(&second, LETTERS + 6))
            }
            Node::Answer(id) => {
                let Some((topic, answer)) = names.topics.answer(id) else {
                    return (id.clone(), "gone".to_owned());
                };
                let text = answer.text.shown(names.language);
                let text = match text.trim() {
                    "" => EMPTY.to_owned(),
                    text => cut(text, LETTERS),
                };
                let conditions = answer.conditions.iter();
                let conditions: Vec<String> =
                    conditions.map(|source| names.condition(source).1).collect();
                let mut second = match conditions.is_empty() {
                    true => "anybody".to_owned(),
                    false => conditions.join(" · "),
                };
                if self.topic != Some(topic) {
                    second = format!("{}: {second}", names.topic(topic));
                }
                (text, cut(&second, LETTERS + 6))
            }
            Node::Entry(key) => {
                let text = names.entry(key);
                let text = match text.trim() {
                    "" => EMPTY.to_owned(),
                    text => cut(text, LETTERS),
                };
                (text, "journal".to_owned())
            }
            Node::Quest(id) => {
                let title = self.menu.quests.iter().find(|(quest, _)| quest == id);
                let title = title.map_or(id.as_str(), |(_, title)| title);
                (cut(title, LETTERS), "quest".to_owned())
            }
            Node::Value => {
                let value = self.value.map(|value| names.value(value));
                let name = self.property.unwrap_or_default();
                (value.unwrap_or_default(), name.to_owned())
            }
        }
    }

    fn is_chosen(&self, node: &Node) -> bool {
        let answer = matches!(node, Node::Answer(id) if self.selection.contains(id));
        answer || self.framed.contains(node) || self.selected.as_ref() == Some(node)
    }

    /// The text of a choice: a click opens its field, a drag moves it.
    fn choice_ui(&mut self, ui: &mut Ui, parent: Parent, color: Color32) {
        let (answer, id) = &parent;
        let found = self.names.topics.answer(answer);
        let choice = found.and_then(|(_, answer)| answer.choice(id));
        let language = self.names.language;
        if self.writing.as_ref() == Some(&parent) {
            let mut text = choice.map_or("", |it| it.text.get(language)).to_owned();
            let field = TextEdit::singleline(&mut text)
                .id(Id::new(("topics-graph-choice", &parent)))
                .hint_text("What the player can say")
                .desired_width(TEXT_WIDTH);
            let field = ui.add(field);
            if field.changed() {
                self.menu.acts.push(Act::Write(parent.clone(), text));
            }
            if !field.lost_focus() {
                if !field.has_focus() {
                    field.request_focus();
                }
                self.still_writing.get_or_insert(parent);
            } else if ui.input(|input| input.key_pressed(KeyName::Enter)) {
                self.menu.acts.push(Act::Written(parent));
            }
            return;
        }
        let text = choice.map_or("", |it| it.text.shown(language)).trim();
        let mut text = match text {
            "" => RichText::new("write a choice")
                .italics()
                .color(ui.visuals().weak_text_color()),
            text => RichText::new(cut(text, LETTERS - 6)).color(color),
        };
        if self.selection.choice().as_ref() == Some(&parent) {
            text = text.color(Color32::WHITE).background_color(SELECTED);
        }
        let label = Label::new(fitting(ui, text))
            .selectable(false)
            .sense(Sense::click_and_drag());
        let label = ui.add(label).on_hover_cursor(CursorIcon::Text);
        self.rows
            .push((parent.clone(), (self.to_global * label.rect.center()).y));
        if label.dragged_by(PointerButton::Primary) || label.drag_stopped_by(PointerButton::Primary)
        {
            ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
            self.dragged = Some((parent.clone(), !label.dragged()));
        }
        if label.clicked() {
            self.still_writing = Some(parent.clone());
            self.menu.acts.push(Act::Choose(parent.clone()));
        }
        label.context_menu(|ui| {
            let hint = "Replies that nothing else leads to go as well";
            if ui.button("Write it").clicked() {
                self.still_writing = Some(parent.clone());
                ui.close();
            }
            let button = ui.button("Delete the choice");
            if button.on_hover_text(hint).clicked() {
                self.menu.acts.push(Act::DeleteChoice(parent.clone()));
                ui.close();
            }
        });
        label.on_hover_text("Click to write. Drag to put it higher or lower");
    }

    fn color(&self, ui: &Ui, node: &Node) -> Color32 {
        match node {
            Node::Topic(_) => ui.visuals().hyperlink_color,
            Node::Answer(_) => ui.visuals().text_color(),
            Node::Entry(_) | Node::Quest(_) => Part::Then.color(ui),
            Node::Value => Part::Who.color(ui),
        }
    }

    fn pin(&self, pin: OutPinId, view: &Snarl<Shown>) -> Option<(Node, Pin)> {
        let shown = view.get_node(pin.node)?;
        let (pin, _) = shown.pins.get(pin.output)?;
        Some((shown.node.clone(), pin.clone()))
    }

    fn pin_color(&self, ui: &Ui, pin: &Pin) -> Color32 {
        match pin {
            Pin::Answers | Pin::Opens => ui.visuals().hyperlink_color,
            Pin::Choice(_) | Pin::Asks => Part::Who.color(ui),
            Pin::Writes | Pin::Quest => Part::Then.color(ui),
            Pin::Add => ui.visuals().weak_text_color(),
        }
    }
}

impl SnarlViewer<Shown> for Viewer<'_> {
    fn title(&mut self, shown: &Shown) -> String {
        self.lines(&shown.node).0
    }

    fn current_transform(&mut self, to_global: &mut TSTransform, view: &mut Snarl<Shown>) {
        if let Some(hold) = self.hold {
            *to_global = hold;
            self.to_global = hold;
            return;
        }
        let canvas = self.canvas.shrink(16.0);
        to_global.translation += self.moved;
        match (std::mem::take(&mut self.look), self.area) {
            (Look::Whole, Some(area)) => {
                let fit = canvas.size() / area.size();
                let scale = fit.min_elem().clamp(READABLE, 1.0);
                let size = area.size() * scale;
                // What does not fit is cut at the right and at the bottom.
                let gap = ((canvas.size() - size) / 2.0).max(Vec2::ZERO);
                to_global.scaling = scale;
                to_global.translation = canvas.min.to_vec2() + gap - area.min.to_vec2() * scale;
                let first = view.nodes_pos().find(|(_, it)| self.topic_node(&it.node));
                if size.y > canvas.height()
                    && let Some((pos, _)) = first
                {
                    let middle = canvas.center().y - (pos.y + NODE / 2.0) * scale;
                    let lowest = canvas.bottom() - area.bottom() * scale;
                    let highest = canvas.top() - area.top() * scale;
                    to_global.translation.y = middle.clamp(lowest, highest);
                }
            }
            (Look::Selected, _) => {
                let mut nodes = view.nodes_pos();
                let found = nodes.find(|(_, it)| Some(&it.node) == self.selected.as_ref());
                if let Some((pos, shown)) = found {
                    let size = vec2(WIDTH, height(shown));
                    let rect = *to_global * Rect::from_min_size(pos, size);
                    if !canvas.contains_rect(rect) {
                        to_global.scaling = to_global.scaling.max(READABLE);
                        let center = pos + size / 2.0;
                        to_global.translation =
                            canvas.center().to_vec2() - center.to_vec2() * to_global.scaling;
                    }
                }
            }
            _ => {}
        }
        if let Some(wheel) = self.wheel.take() {
            wheel.zoom(to_global, SCALES);
        }
        self.to_global = *to_global;
    }

    fn final_node_rect(&mut self, id: NodeId, rect: Rect, ui: &mut Ui, view: &mut Snarl<Shown>) {
        let node = view[id].node.clone();
        let rect = self.to_global * rect;
        // Any place of a node will do, not only its name. The second click of
        // two can find another node here.
        let click = ui.input(|input| {
            let pointer = &input.pointer;
            let first = !pointer.button_double_clicked(PointerButton::Primary);
            let pos = pointer.interact_pos();
            pos.filter(|_| pointer.primary_clicked() && first)
        });
        if let Some(pos) = click
            && !matches!(self.menu.acts.last(), Some(Act::Choose(_)))
            && rect.contains(pos)
            && is_over(ui, self.canvas, pos)
        {
            self.menu.acts.push(Act::Select(node.clone()));
        }
        self.places.insert(node, rect);
    }

    fn header_frame(
        &mut self,
        default: Frame,
        id: NodeId,
        _: &[InPin],
        _: &[OutPin],
        view: &Snarl<Shown>,
    ) -> Frame {
        let node = &view[id].node;
        if self.selected.as_ref() == Some(node) {
            default.fill(SELECTED)
        } else if self.is_chosen(node) {
            default.fill(Color32::from_rgb(38, 54, 70))
        } else {
            default
        }
    }

    fn show_header(
        &mut self,
        id: NodeId,
        _: &[InPin],
        _: &[OutPin],
        ui: &mut Ui,
        view: &mut Snarl<Shown>,
    ) {
        let node = view[id].node.clone();
        let (first, second) = self.lines(&node);
        let (color, weak) = match self.is_chosen(&node) {
            true => (Color32::WHITE, Color32::from_gray(210)),
            false => (self.color(ui, &node), ui.visuals().weak_text_color()),
        };
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            let line = |ui: &mut Ui, text: RichText| {
                let label = Label::new(fitting(ui, text));
                ui.add(label.selectable(false).sense(Sense::click()))
            };
            let first = line(ui, RichText::new(first).color(color));
            let second = line(ui, RichText::new(second).small().color(weak));
            let both = first.union(second);
            if both.double_clicked() {
                self.menu.acts.push(Act::Go(node.clone()));
            }
            both.on_hover_text("Double click to go there. Drag from a pin to link");
        });
    }

    fn inputs(&mut self, shown: &Shown) -> usize {
        usize::from(shown.node != Node::Value)
    }

    fn outputs(&mut self, shown: &Shown) -> usize {
        shown.pins.len()
    }

    fn show_input(
        &mut self,
        _: &InPin,
        ui: &mut Ui,
        _: &mut Snarl<Shown>,
    ) -> impl SnarlPin + 'static {
        ui.label("");
        PinInfo::circle().with_fill(ui.visuals().weak_text_color())
    }

    fn show_output(
        &mut self,
        pin: &OutPin,
        ui: &mut Ui,
        view: &mut Snarl<Shown>,
    ) -> impl SnarlPin + 'static {
        let Some((node, kind)) = self.pin(pin.id, view) else {
            return PinInfo::circle();
        };
        let color = self.pin_color(ui, &kind);
        let text = match &kind {
            Pin::Answers => "answers".to_owned(),
            Pin::Opens => "opens".to_owned(),
            Pin::Writes => "writes".to_owned(),
            Pin::Quest => "of".to_owned(),
            Pin::Asks => "asked for by".to_owned(),
            Pin::Add => "add".to_owned(),
            Pin::Choice(_) => String::new(),
        };
        // The row begins at the pin, on the right.
        if kind != Pin::Quest {
            let menu = ui.menu_button(RichText::new("+").small(), |ui| {
                self.menu.show(ui, &node, &kind);
            });
            menu.response.on_hover_text(match &kind {
                Pin::Add => "A choice, a topic to open or a journal entry",
                _ => "Lead it to something",
            });
        }
        match (node, kind) {
            (Node::Answer(answer), Pin::Choice(choice)) => {
                self.choice_ui(ui, (answer, choice), color);
            }
            _ => drop(ui.label(RichText::new(text).color(color))),
        }
        PinInfo::triangle().with_fill(color).with_wire_color(color)
    }

    fn connect(&mut self, from: &OutPin, to: &InPin, view: &mut Snarl<Shown>) {
        if let Some((node, pin)) = self.pin(from.id, view)
            && let Some(to) = view.get_node(to.id.node)
        {
            self.menu.acts.push(Act::Link(node, pin, to.node.clone()));
        }
    }

    fn disconnect(&mut self, from: &OutPin, to: &InPin, view: &mut Snarl<Shown>) {
        if let Some((node, pin)) = self.pin(from.id, view)
            && let Some(to) = view.get_node(to.id.node)
        {
            self.menu.acts.push(Act::Unlink(node, pin, to.node.clone()));
        }
    }

    fn drop_outputs(&mut self, pin: &OutPin, view: &mut Snarl<Shown>) {
        if let [to] = pin.remotes.as_slice() {
            let to = InPin {
                id: *to,
                remotes: Vec::new(),
            };
            self.disconnect(pin, &to, view);
        }
    }

    fn drop_inputs(&mut self, _: &InPin, _: &mut Snarl<Shown>) {}

    fn has_dropped_wire_menu(&mut self, _: AnyPins, _: &mut Snarl<Shown>) -> bool {
        true
    }

    fn show_dropped_wire_menu(
        &mut self,
        _: Pos2,
        ui: &mut Ui,
        pins: AnyPins,
        view: &mut Snarl<Shown>,
    ) {
        match pins {
            AnyPins::Out([pin, ..]) => {
                if let Some((node, pin)) = self.pin(*pin, view) {
                    self.menu.show(ui, &node, &pin);
                }
            }
            AnyPins::In([pin, ..]) => {
                let Some(to) = view.get_node(pin.node).map(|shown| shown.node.clone()) else {
                    return;
                };
                ui.weak("From an answer");
                let known = self.menu.answers(&Node::Quest(String::new()));
                if let Some((id, _)) = menu_list(ui, &known, None) {
                    self.menu
                        .acts
                        .push(Act::Link(Node::Answer(id), Pin::Add, to));
                }
            }
            _ => {}
        }
    }

    fn has_node_menu(&mut self, _: &Shown) -> bool {
        true
    }

    fn show_node_menu(
        &mut self,
        id: NodeId,
        _: &[InPin],
        _: &[OutPin],
        ui: &mut Ui,
        view: &mut Snarl<Shown>,
    ) {
        let node = view[id].node.clone();
        let mut act = None;
        if ui.button("Go there").clicked() {
            act = Some(Act::Go(node.clone()));
        }
        match node {
            Node::Answer(id) => {
                let button = ui.button("Delete the answer");
                let hint = "Replies that nothing else leads to go as well";
                if button.on_hover_text(hint).clicked() {
                    act = Some(Act::Delete(id));
                }
            }
            Node::Topic(id) if self.topic != Some(id.as_str()) => {
                let text = match self.expanded.contains(&id) {
                    true => "Hide its answers",
                    false => "Show its answers",
                };
                if ui.button(text).clicked() {
                    act = Some(Act::Expand(id));
                }
            }
            _ => {}
        }
        if act.is_some() {
            self.menu.acts.extend(act);
            ui.close();
        }
    }
}

impl Viewer<'_> {
    fn topic_node(&self, node: &Node) -> bool {
        match node {
            Node::Topic(id) => self.topic == Some(id.as_str()),
            Node::Value => true,
            _ => false,
        }
    }
}
