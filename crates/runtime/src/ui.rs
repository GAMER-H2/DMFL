//! One app on this screen: its tree, layout and input. Knows nothing about windows or networks.

use std::{
    collections::{BTreeMap, HashMap},
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use dmfl_scene::{
    Deps, FuncId, Kind, Node, NodeId, Op, Program, Snapshot, Up, Value,
    css::{self, Animated, Color, Cursor, Dim, Easing, Overflow, Paint},
    text::{Edit, Replica},
    vm::{Effect, Vm},
};
use parley::editing::Selection;
use taffy::{AvailableSpace, TaffyTree};
use tiny_skia::Pixmap;

use crate::{
    paint::Images,
    style::{Computed, Subject, matches, sensitive},
    text::{Fonts, Lines, align},
};

/// A surface of its own on the compositor's side. The two numbers for a node are its box, if that can move or fade
/// without being drawn again, and what scrolls inside it.
pub type Key = u64;

fn box_key(id: NodeId) -> Key {
    id as u64 * 2
}

fn scroll_key(id: NodeId) -> Key {
    id as u64 * 2 + 1
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Area {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Area {
    pub fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && y >= self.y && x < self.x + self.w && y < self.y + self.h
    }

    pub fn union(&self, o: &Area) -> Area {
        if self.w <= 0.0 || self.h <= 0.0 {
            return *o;
        }
        if o.w <= 0.0 || o.h <= 0.0 {
            return *self;
        }
        let (x, y) = (self.x.min(o.x), self.y.min(o.y));
        Area::new(x, y, (self.x + self.w).max(o.x + o.w) - x, (self.y + self.h).max(o.y + o.h) - y)
    }

    pub fn meet(&self, o: &Area) -> Area {
        let (x, y) = (self.x.max(o.x), self.y.max(o.y));
        Area::new(x, y, ((self.x + self.w).min(o.x + o.w) - x).max(0.0), ((self.y + self.h).min(o.y + o.h) - y).max(0.0))
    }

    pub fn grow(&self, by: f32) -> Area {
        Area::new(self.x - by, self.y - by, self.w + 2.0 * by, self.h + 2.0 * by)
    }

    pub fn is_empty(&self) -> bool {
        self.w <= 0.0 || self.h <= 0.0
    }
}

/// How the compositor should place a layer. Lengths are in the window's units, before scaling.
#[derive(Clone, Debug, PartialEq)]
pub struct LayerInfo {
    pub key: Key,
    pub parent: Option<Key>,
    /// Higher is nearer. Layers of an app are drawn in this order.
    pub order: u32,
    /// Place in the content of the parent.
    pub x: f32,
    pub y: f32,
    /// Size of the content.
    pub w: f32,
    pub h: f32,
    /// What can be seen of the content, if it scrolls.
    pub viewport: Option<(f32, f32)>,
    /// Set when the app itself scrolls. Otherwise the compositor knows best.
    pub scroll_to: Option<f32>,
    pub opacity: f32,
    pub dx: f32,
    pub dy: f32,
    pub scale: f32,
    /// How long a change of opacity, `dx`, `dy` or `scale` takes.
    pub ms: f32,
    pub easing: Easing,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Out {
    Layer(LayerInfo),
    /// New pixels: size of the buffer, where its top is in the content, and which part changed, in pixels.
    Paint { key: Key, w: u32, h: u32, top: i32, damage: [u32; 4] },
    Remove(Key),
    Cursor(Cursor),
    Copy(String),
    Shell(String, String),
}

pub(crate) struct Layer {
    pub info: LayerInfo,
    pub sent: bool,
    pub root: NodeId,
    /// The node's children only, not its box.
    pub inside: bool,
    /// Room around the box for its shadow.
    pub pad: f32,
    pub scroll: f32,
    pub buf: Option<Pixmap>,
    pub top: i32,
    pub damage: Area,
    seen: bool,
}

/// A colour on its way to another.
#[derive(Clone, Debug)]
struct Fade {
    what: Animated,
    from: Paint,
    to: Paint,
    start: Instant,
    ms: f32,
    easing: Easing,
}

pub(crate) struct Field {
    /// For values. A shared text lives in `docs`.
    text: String,
    pub sel: Selection,
    /// Scrolled to the side, in a one-line field.
    pub shift: f32,
}

pub(crate) struct N {
    pub id: NodeId,
    pub kind: Kind,
    tag: String,
    pub props: HashMap<String, Value>,
    binds: Vec<(String, FuncId)>,
    on: Vec<(String, FuncId)>,
    locals: Vec<(u8, Value)>,
    pub parent: Option<NodeId>,
    pub kids: Vec<NodeId>,
    classes: Vec<String>,
    states: u8,
    pub style: Computed,
    /// Colours as they are right now, which differ from the style during a transition.
    pub shown: (Color, Paint, Color),
    fades: Vec<Fade>,
    taffy: taffy::NodeId,
    pub layer: Key,
    /// In the content of its layer.
    pub area: Area,
    pub visible: bool,
    pub lines: Option<Lines>,
    /// Width the lines were broken for.
    broken: f32,
    pub field: Option<Field>,
}

impl N {
    pub fn prop(&self, name: &str) -> Value {
        self.props.get(name).cloned().unwrap_or_default()
    }

    pub fn scrolls(&self) -> bool {
        self.kind == Kind::TextArea || self.style.overflow == Overflow::Scroll
    }

    fn own_layer(&self) -> bool {
        self.style.composited() || (self.style.absolute && self.style.z > 0)
    }

    /// Everything the box may touch, with its shadow.
    fn extent(&self) -> Area {
        match self.style.shadow {
            Some(s) => self.area.grow(s.blur + s.spread + s.x.abs().max(s.y.abs())),
            None => self.area.grow(1.0),
        }
    }

    pub fn padding(&self) -> [f32; 4] {
        let px = |i: usize| self.style.border[i] + if let Dim::Px(p) = self.style.padding[i] { p } else { 0.0 };
        [px(0), px(1), px(2), px(3)]
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Pointer {
    Move,
    Leave,
    /// With the number of clicks in a row.
    Down(Button, u8),
    Up(Button),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Button {
    Left,
    Right,
    Middle,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Press {
    /// As in browsers: `a`, `Enter`, `ArrowUp`.
    pub key: String,
    pub text: String,
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

const BLINK: Duration = Duration::from_millis(530);

pub struct Ui {
    pub(crate) program: Program,
    vm: Vm,
    pub(crate) fonts: Fonts,
    pub(crate) images: Images,
    pub(crate) nodes: HashMap<NodeId, N>,
    root: NodeId,
    taffy: TaffyTree<NodeId>,
    size: (f32, f32),
    pub(crate) scale: f32,
    pub(crate) docs: HashMap<String, Replica>,
    viewer: u32,
    revision: u64,
    pub(crate) layers: BTreeMap<Key, Layer>,
    out: Vec<Out>,
    ups: Vec<Up>,
    restyle: Vec<NodeId>,
    relayout: bool,
    hover: Vec<NodeId>,
    pressed: Option<NodeId>,
    selecting: Option<NodeId>,
    pub(crate) focus: Option<NodeId>,
    /// The window has the keyboard.
    active: bool,
    at: Option<(f32, f32)>,
    cursor: Cursor,
    ranges: HashMap<NodeId, (u32, u32)>,
    pub(crate) caret_on: bool,
    caret_at: Instant,
    now: Instant,
}

impl Ui {
    pub fn new(s: Snapshot, size: (f32, f32), scale: f32) -> Result<Self> {
        let now = Instant::now();
        let mut rules = s.program.rules.clone();
        rules.sort_by_key(|r| r.weight());
        let mut ui = Self {
            vm: Vm::new(&s.program)?,
            program: Program { rules, ..s.program },
            fonts: Fonts::default(),
            images: Images::default(),
            nodes: HashMap::new(),
            root: s.root.id,
            taffy: TaffyTree::new(),
            size,
            scale,
            docs: s.docs.into_iter().map(|(n, rev, t)| (n, Replica::new(t, rev))).collect(),
            viewer: s.viewer,
            revision: s.revision,
            layers: BTreeMap::new(),
            out: vec![],
            ups: vec![],
            restyle: vec![],
            relayout: true,
            hover: vec![],
            pressed: None,
            selecting: None,
            focus: None,
            active: false,
            at: None,
            cursor: Cursor::Default,
            ranges: HashMap::new(),
            caret_on: false,
            caret_at: now,
            now,
        };
        for (i, v) in s.vars {
            ui.vm.set_server(i as usize, v);
        }
        ui.add(s.root, None, 0)?;
        Ok(ui)
    }

    /// Takes a fresh snapshot of the same app after a reconnect, keeping what the user did on this side.
    pub fn renew(&mut self, s: Snapshot) -> Result<()> {
        let mut new = Ui::new(s, self.size, self.scale)?;
        for i in 0..self.program.client_vars.len() {
            new.vm.set_client(i, self.vm.client(i));
        }
        new.refresh_binds(&Deps { client: u64::MAX, ..Default::default() });
        new.active = self.active;
        new.at = self.at;
        std::mem::swap(&mut new.fonts, &mut self.fonts);
        std::mem::swap(&mut new.images, &mut self.images);
        new.out.extend(self.layers.keys().map(|k| Out::Remove(*k)));
        *self = new;
        Ok(())
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn size(&self) -> (f32, f32) {
        self.size
    }

    pub fn resize(&mut self, size: (f32, f32), scale: f32) {
        if size == self.size && scale == self.scale {
            return;
        }
        if scale != self.scale {
            for l in self.layers.values_mut() {
                l.buf = None;
            }
        }
        (self.size, self.scale) = (size, scale);
        self.relayout = true;
    }

    /// Whether the window has the keyboard.
    pub fn activate(&mut self, on: bool) {
        self.active = on;
        self.blink(true);
    }

    /// The window can be seen again, or for the first time.
    pub fn shown(&mut self) {
        self.settle();
        self.fire_own(self.root, "show");
    }

    /// What to send to the server.
    pub fn ups(&mut self) -> Vec<Up> {
        std::mem::take(&mut self.ups)
    }

    pub fn blob(&mut self, hash: [u8; 32], data: &[u8]) {
        self.images.arrived(hash, data);
        self.damage_all();
    }

    fn damage_all(&mut self) {
        for l in self.layers.values_mut() {
            l.damage = Area::new(0.0, 0.0, l.info.w, l.info.h);
        }
    }

    // ---- Tree --------------------------------------------------------------------------------------------------------

    fn add(&mut self, n: Node, parent: Option<NodeId>, index: usize) -> Result<()> {
        let id = n.id;
        let leaf = matches!(n.kind, Kind::Text | Kind::Image);
        let t = if leaf { self.taffy.new_leaf_with_context(Default::default(), id)? } else { self.taffy.new_leaf(Default::default())? };
        let field = matches!(n.kind, Kind::Input | Kind::TextArea).then(|| Field { text: String::new(), sel: Selection::default(), shift: 0.0 });
        let style = Computed::default();
        self.nodes.insert(
            id,
            N {
                id,
                kind: n.kind,
                tag: n.tag,
                props: n.props.into_iter().collect(),
                binds: n.binds,
                on: n.on,
                locals: n.locals,
                parent,
                kids: vec![],
                classes: vec![],
                states: 0,
                shown: (style.color, Paint::None, Color([0; 4])),
                style,
                fades: vec![],
                taffy: t,
                layer: 0,
                area: Area::default(),
                visible: false,
                lines: None,
                broken: -1.0,
                field,
            },
        );
        if let Some(p) = parent {
            let p = self.nodes.get_mut(&p).context("no parent")?;
            let index = index.min(p.kids.len());
            p.kids.insert(index, id);
            let p = p.taffy;
            self.taffy.insert_child_at_index(p, index, t)?;
        }
        let binds = self.nodes[&id].binds.clone();
        for (prop, f) in binds {
            let v = self.eval(id, f, &[]);
            self.nodes.get_mut(&id).unwrap().props.insert(prop, v);
        }
        for (i, k) in n.children.into_iter().enumerate() {
            self.add(k, Some(id), i)?;
        }
        self.props_changed(id, None);
        self.restyle(id);
        self.relayout = true;
        Ok(())
    }

    fn remove(&mut self, id: NodeId) {
        let Some(n) = self.nodes.get(&id) else { return };
        if let Some(p) = n.parent {
            let (layer, area) = (n.layer, n.extent());
            self.damage(layer, area);
            if let Some(p) = self.nodes.get_mut(&p) {
                p.kids.retain(|k| *k != id);
            }
        }
        let mut stack = vec![id];
        while let Some(id) = stack.pop() {
            let Some(n) = self.nodes.remove(&id) else { continue };
            stack.extend(&n.kids);
            let _ = self.taffy.remove(n.taffy);
            self.hover.retain(|h| *h != id);
            self.ranges.remove(&id);
            for x in [&mut self.focus, &mut self.pressed, &mut self.selecting] {
                if *x == Some(id) {
                    *x = None;
                }
            }
        }
        self.relayout = true;
    }

    /// Applies a patch. An error means this copy is broken and needs a new snapshot.
    pub fn patch(&mut self, from: u64, to: u64, ops: Vec<Op>) -> Result<()> {
        if to <= self.revision {
            return Ok(());
        }
        anyhow::ensure!(from == self.revision, "patch from revision {from}, but this is {}", self.revision);
        self.revision = to;
        for op in ops {
            match op {
                Op::Insert { parent, index, node } => self.add(node, Some(parent), index as usize)?,
                Op::Remove { id } => self.remove(id),
                Op::Move { id, index } => {
                    let n = self.nodes.get(&id).context("no node to move")?;
                    let (t, p) = (n.taffy, n.parent.context("the root can't move")?);
                    let p = self.nodes.get_mut(&p).context("no parent")?;
                    p.kids.retain(|k| *k != id);
                    let index = (index as usize).min(p.kids.len());
                    p.kids.insert(index, id);
                    let p = p.taffy;
                    self.taffy.remove_child(p, t)?;
                    self.taffy.insert_child_at_index(p, index, t)?;
                    self.relayout = true;
                }
                Op::SetProp { id, prop, value } => self.set_prop(id, prop, value),
                Op::SetLocal { id, slot, value } => {
                    let n = self.nodes.get_mut(&id).context("no node")?;
                    match n.locals.iter_mut().find(|l| l.0 == slot) {
                        Some(l) => l.1 = value,
                        None => n.locals.push((slot, value)),
                    }
                    let mut stack = vec![id];
                    let d = Deps { locals: 1 << slot, ..Default::default() };
                    while let Some(i) = stack.pop() {
                        self.rebind(i, &d);
                        stack.extend(&self.nodes[&i].kids);
                    }
                }
                Op::SetVar { var, value } => {
                    self.vm.set_server(var as usize, value);
                    self.refresh_binds(&Deps { server: 1 << var, ..Default::default() });
                }
                Op::Edit { doc, rev, edit, by } => self.remote_edit(&doc, rev, edit, by),
                Op::Doc { doc, rev, text } => {
                    self.docs.insert(doc.clone(), Replica::new(text, rev));
                    self.doc_changed(&doc, |f| f.sel = Selection::default());
                }
            }
        }
        Ok(())
    }

    fn set_prop(&mut self, id: NodeId, prop: String, value: Value) {
        let Some(n) = self.nodes.get_mut(&id) else { return };
        if n.props.get(&prop) == Some(&value) {
            return;
        }
        n.props.insert(prop.clone(), value);
        self.props_changed(id, Some(&prop));
    }

    /// Works out what follows from a new value, or from all of them.
    fn props_changed(&mut self, id: NodeId, prop: Option<&str>) {
        let n = self.nodes.get_mut(&id).unwrap();
        let is = |p: &str| prop.is_none_or(|x| x == p);
        if is("class") {
            n.classes = n.prop("class").text().split_whitespace().map(Into::into).collect();
        }
        if is("disabled") {
            n.states = n.states & !css::DISABLED | if n.prop("disabled").truthy() { css::DISABLED } else { 0 };
        }
        if is("text") && n.kind == Kind::Text {
            n.lines = None;
            let _ = self.taffy.mark_dirty(n.taffy);
            self.relayout = true;
            let (l, a) = (n.layer, n.extent());
            self.damage(l, a);
        } else if is("value") && n.field.is_some() {
            let v = n.prop("value").text();
            let f = n.field.as_mut().unwrap();
            if f.text != v {
                f.text = v;
                f.sel = Selection::default();
                n.lines = None;
                self.reflow_field(id);
                self.caret_to_end(id);
            }
        } else if prop.is_some_and(|p| ["label", "role", "tip", "title", "autofocus", "value"].contains(&p)) {
            return;
        }
        let n = &self.nodes[&id];
        if is("src") || is("count") || is("placeholder") || is("row") {
            let (l, a) = (n.layer, n.extent());
            self.damage(l, a);
            self.relayout = true;
        }
        self.restyle.push(id);
    }

    // ---- Code --------------------------------------------------------------------------------------------------------

    fn eval(&mut self, id: NodeId, f: FuncId, args: &[Value]) -> Value {
        let mut slots = self.program.funcs.get(f as usize).map_or(0, |f| f.deps.locals);
        let mut at = Some(id);
        while let (Some(i), true) = (at, slots != 0) {
            let n = &self.nodes[&i];
            for (s, v) in &n.locals {
                if slots >> s & 1 == 1 {
                    self.vm.set_local(*s as usize, v.clone());
                    slots &= !(1 << s);
                }
            }
            at = n.parent;
        }
        self.vm.call(f, args).unwrap_or_else(|e| {
            tracing::warn!("{}: {e}", self.program.funcs.get(f as usize).map_or("", |f| &f.name));
            Value::Null
        })
    }

    fn rebind(&mut self, id: NodeId, changed: &Deps) {
        let n = &self.nodes[&id];
        if n.binds.is_empty() {
            return;
        }
        let due: Vec<_> = n.binds.iter().filter(|(_, f)| self.program.funcs[*f as usize].deps.meets(changed)).cloned().collect();
        for (prop, f) in due {
            let v = self.eval(id, f, &[]);
            self.set_prop(id, prop, v);
        }
    }

    fn refresh_binds(&mut self, changed: &Deps) {
        let ids: Vec<NodeId> = self.nodes.values().filter(|n| !n.binds.is_empty()).map(|n| n.id).collect();
        for id in ids {
            self.rebind(id, changed);
        }
    }

    /// Hands an event to the nearest node that wants it.
    fn fire(&mut self, from: NodeId, event: &str, payload: &[(&str, Value)]) -> bool {
        let mut at = Some(from);
        while let Some(id) = at {
            let Some(n) = self.nodes.get(&id) else { return false };
            at = n.parent;
            if n.states & css::DISABLED != 0 && event != "hover" {
                return true;
            }
            if let Some((_, f)) = n.on.iter().find(|(e, _)| e == event) {
                let f = *f;
                self.eval(id, f, &[Value::map(payload.iter().map(|(k, v)| (*k, v.clone())))]);
                self.after_code();
                return true;
            }
        }
        false
    }

    fn after_code(&mut self) {
        let changed = self.vm.changed();
        if changed.client != 0 {
            self.refresh_binds(&changed);
        }
        for e in self.vm.effects() {
            match e {
                Effect::Call(func, args) => self.ups.push(Up::Call { func, args, seen: self.revision }),
                Effect::Copy(t) => self.out.push(Out::Copy(t)),
                Effect::Shell(c, a) => self.out.push(Out::Shell(c, a)),
                Effect::Focus(id) => {
                    let n = self.named(&id);
                    self.settle();
                    self.set_focus(n);
                }
                Effect::ScrollToEnd(id) => {
                    self.settle();
                    if let Some(id) = self.named(&id) {
                        self.scroll_to(id, f32::MAX);
                    }
                }
            }
        }
    }

    fn named(&self, id: &str) -> Option<NodeId> {
        self.nodes.values().find(|n| n.props.get("id").and_then(Value::as_str) == Some(id)).map(|n| n.id)
    }

    // ---- Style -------------------------------------------------------------------------------------------------------

    fn compute(&self, id: NodeId) -> Computed {
        let n = &self.nodes[&id];
        let parent = n.parent.map(|p| &self.nodes[&p]);
        let mut c = parent.map_or_else(Computed::default, |p| Computed::inherit(&p.style));
        if n.kind == Kind::Text {
            return c;
        }
        let mut chain = vec![];
        let mut at = Some(id);
        while let Some(i) = at {
            let n = &self.nodes[&i];
            chain.push(Subject { tag: &n.tag, classes: &n.classes, states: n.states });
            at = n.parent;
        }
        for r in &self.program.rules {
            if matches(r, &chain) {
                r.decls.iter().for_each(|d| c.apply(d));
            }
        }
        for (k, v) in &n.props {
            if let Some(p) = k.strip_prefix("style:") {
                let text = match v {
                    Value::Num(n) if p != "opacity" && p != "z-index" && !p.starts_with("flex") => format!("{n}px"),
                    v => v.text(),
                };
                match css::declaration(p, &text) {
                    Ok(d) => d.iter().for_each(|d| c.apply(d)),
                    Err(e) => tracing::debug!("style:{p}: {e}"),
                }
            }
        }
        if n.kind == Kind::List {
            c.size = [Dim::Pct(1.0), Dim::Px((n.prop("count").num() * n.prop("height").num()) as f32)];
            c.shrink = 0.0;
        }
        if let Some(p) = parent.filter(|p| p.kind == Kind::List) {
            let h = p.prop("height").num() as f32;
            c.absolute = true;
            c.inset = [Dim::Px(n.prop("row").num() as f32 * h), Dim::Auto, Dim::Auto, Dim::Px(0.0)];
            c.size = [Dim::Pct(1.0), Dim::Px(h)];
        }
        if n.props.get("show").is_some_and(|s| !s.truthy()) {
            c.display = css::Display::None;
        }
        c
    }

    fn restyle(&mut self, id: NodeId) {
        let Some(n) = self.nodes.get(&id) else { return };
        if n.parent.is_some_and(|p| !self.nodes.contains_key(&p)) {
            return;
        }
        let new = self.compute(id);
        let now = self.now;
        let n = self.nodes.get_mut(&id).unwrap();
        if new != n.style || !n.visible {
            let old = std::mem::replace(&mut n.style, new);
            let s = &n.style;
            let changes = [
                (Animated::Color, Paint::Solid(old.color), Paint::Solid(s.color), Paint::Solid(n.shown.0)),
                (Animated::Background, old.background.clone(), s.background.clone(), n.shown.1.clone()),
                (Animated::Border, Paint::Solid(old.border_color[0]), Paint::Solid(s.border_color[0]), Paint::Solid(n.shown.2)),
            ];
            for (what, was, to, from) in changes {
                if was == to && n.visible {
                    continue;
                }
                n.fades.retain(|f| f.what != what);
                let flat = |p: &Paint| !matches!(p, Paint::Linear(..));
                match s.transition(what) {
                    Some(t) if n.visible && flat(&from) && flat(&to) => {
                        n.fades.push(Fade { what, from, to, start: now, ms: t.ms, easing: t.easing });
                    }
                    _ => set_shown(&mut n.shown, what, to),
                }
            }
            if n.style.text_differs(&old) || (n.kind == Kind::Text && n.lines.is_none()) {
                n.lines = None;
                let _ = self.taffy.mark_dirty(n.taffy);
            }
            let mut t = n.style.taffy();
            if n.kind == Kind::Text && n.style.ellipsis {
                t.min_size.width = taffy::LengthPercentageAuto::length(0.0);
            }
            if self.taffy.style(n.taffy).ok() != Some(&t) {
                let _ = self.taffy.set_style(n.taffy, t);
                self.relayout = true;
            }
            // Position, layers and cursors are settled together with layout.
            if old.composited() != n.style.composited() || old.transform != n.style.transform || old.opacity != n.style.opacity || old.z != n.style.z {
                self.relayout = true;
            }
            let (l, a, kids) = (n.layer, n.extent(), n.kids.clone());
            self.damage(l, a);
            kids.into_iter().for_each(|k| self.restyle(k));
        } else {
            // This node looks the same, but a selector may reach through it.
            let kids = n.kids.clone();
            kids.into_iter().for_each(|k| self.restyle(k));
        }
    }

    fn set_state(&mut self, id: NodeId, bit: u8, on: bool) {
        let Some(n) = self.nodes.get_mut(&id) else { return };
        let states = if on { n.states | bit } else { n.states & !bit };
        if states != n.states {
            n.states = states;
            let s = Subject { tag: &n.tag, classes: &n.classes, states };
            if sensitive(&self.program.rules, &s, bit) {
                self.restyle.push(id);
            }
        }
    }

    pub(crate) fn damage(&mut self, layer: Key, a: Area) {
        if let Some(l) = self.layers.get_mut(&layer) {
            l.damage = l.damage.union(&a);
        }
    }

    // ---- Layout ------------------------------------------------------------------------------------------------------

    /// Brings styles and layout up to date.
    fn settle(&mut self) {
        let mut due = std::mem::take(&mut self.restyle);
        due.sort_unstable();
        due.dedup();
        // Restyling goes down the tree, so a node whose ancestor is due as well is done already.
        let set: std::collections::HashSet<NodeId> = due.iter().copied().collect();
        for id in due {
            let mut up = self.nodes.get(&id).and_then(|n| n.parent);
            let covered = std::iter::from_fn(|| {
                let p = up?;
                up = self.nodes.get(&p).and_then(|n| n.parent);
                Some(p)
            })
            .any(|p| set.contains(&p));
            if !covered {
                self.restyle(id);
            }
        }
        if !std::mem::take(&mut self.relayout) {
            return;
        }
        let root = self.nodes[&self.root].taffy;
        let space = taffy::Size { width: AvailableSpace::Definite(self.size.0), height: AvailableSpace::Definite(self.size.1) };
        let (nodes, fonts, images) = (&mut self.nodes, &mut self.fonts, &mut self.images);
        let done = self.taffy.compute_layout_with_measure(root, space, |input, _, cx, style| {
            taffy::compute_leaf_layout(input, style, |_, _| 0.0, |known, avail| match cx.and_then(|id| nodes.get_mut(id)) {
                Some(n) => measure(n, fonts, images, known, avail),
                None => taffy::Size::ZERO,
            })
        });
        if let Err(e) = done {
            tracing::error!("layout failed: {e}");
        }
        let eager = |n: &&N| n.visible && n.prop("autofocus").truthy();
        let before: Vec<NodeId> = self.nodes.values().filter(eager).map(|n| n.id).collect();
        for n in self.nodes.values_mut() {
            n.visible = false;
        }
        for l in self.layers.values_mut() {
            l.seen = false;
        }
        let mut order = 0;
        self.place(self.root, None, (0.0, 0.0), &mut order);
        // A field that asks for the focus gets it when it appears, and again when the one that has it goes away.
        let eager: Vec<NodeId> = self.nodes.values().filter(eager).map(|n| n.id).collect();
        let lost = self.focus.is_none_or(|f| !self.nodes[&f].visible);
        if let Some(id) = eager.iter().find(|i| !before.contains(i)).or(eager.first().filter(|_| lost && !before.is_empty())) {
            self.set_focus(Some(*id));
        } else if lost && self.focus.is_some() {
            self.set_focus(None);
        }
        let gone: Vec<Key> = self.layers.iter().filter(|(_, l)| !l.seen).map(|(k, _)| *k).collect();
        for k in gone {
            self.layers.remove(&k);
            self.out.push(Out::Remove(k));
        }
        self.ask_for_rows();
        if let Some((x, y)) = self.at {
            self.rehover(x, y);
        }
    }

    fn layer(&mut self, key: Key, root: NodeId, inside: bool, pad: f32, info: LayerInfo) {
        match self.layers.get_mut(&key) {
            Some(l) => {
                if (l.info.w, l.info.h) != (info.w, info.h) || l.pad != pad {
                    // Growing at the end, as a list or text does, keeps what is there.
                    let from = if l.info.w == info.w && l.pad == pad { l.info.h.min(info.h) - 1.0 } else { 0.0 };
                    l.damage = l.damage.union(&Area::new(0.0, from, info.w, info.h - from));
                }
                let max = (info.h - info.viewport.map_or(info.h, |v| v.1)).max(0.0);
                let mut info = info;
                if l.scroll > max {
                    l.scroll = max;
                    info.scroll_to = Some(max);
                }
                if info != l.info {
                    l.info = info;
                    l.sent = false;
                }
                (l.seen, l.root, l.inside, l.pad) = (true, root, inside, pad);
            }
            None => {
                let damage = Area::new(0.0, 0.0, info.w, info.h);
                let l = Layer { info, sent: false, root, inside, pad, scroll: 0.0, buf: None, top: 0, damage, seen: true };
                self.layers.insert(key, l);
            }
        }
    }

    /// Puts a node and its children in place. Returns how far down the node reaches.
    fn place(&mut self, id: NodeId, layer: Option<Key>, (ox, oy): (f32, f32), order: &mut u32) -> f32 {
        let n = &self.nodes[&id];
        if n.style.display == css::Display::None {
            return 0.0;
        }
        let Ok(l) = self.taffy.layout(n.taffy) else { return 0.0 };
        let (x, y, w, h) = (ox + l.location.x, oy + l.location.y, l.size.width, l.size.height);
        let bottom = y + h + l.margin.bottom;
        let (mut key, mut x, mut y) = (layer.unwrap_or(0), x, y);
        if layer.is_none() || n.own_layer() {
            let s = &n.style;
            let pad = if layer.is_some() { s.shadow.map_or(0.0, |s| (s.blur + s.spread + s.x.abs().max(s.y.abs())).ceil()) } else { 0.0 };
            let part = |d: Dim, of: f32| match d {
                Dim::Px(v) => v,
                Dim::Pct(v) => v * of,
                Dim::Auto => 0.0,
            };
            let t = s.transition(Animated::Transform).or(s.transition(Animated::Opacity));
            let info = LayerInfo {
                key: box_key(id),
                parent: layer,
                order: *order,
                x: x - pad,
                y: y - pad,
                w: w.max(l.scroll_width()) + 2.0 * pad,
                h: h.max(l.scroll_height()) + 2.0 * pad,
                viewport: None,
                scroll_to: None,
                opacity: s.opacity,
                dx: part(s.transform.x, w),
                dy: part(s.transform.y, h),
                scale: s.transform.scale,
                ms: t.map_or(0.0, |t| t.ms),
                easing: t.map_or(Easing::Ease, |t| t.easing),
            };
            *order += 1;
            key = info.key;
            (x, y) = (pad, pad);
            self.layer(key, id, false, pad, info);
        }
        let n = self.nodes.get_mut(&id).unwrap();
        let area = Area::new(x, y, w, h);
        let moved = n.layer != key || n.area != area;
        let old = (n.layer, n.extent());
        (n.layer, n.area, n.visible) = (key, area, true);
        let new = n.extent();
        if n.kind == Kind::Text && n.broken != w {
            break_text(n, &mut self.fonts, w);
        }
        if moved {
            self.damage(old.0, old.1);
            self.damage(key, new);
        }
        let n = &self.nodes[&id];
        if n.field.is_some() && (moved || n.lines.is_none()) {
            self.reflow_field(id);
        }
        let n = &self.nodes[&id];
        let mut kids = n.kids.clone();
        if kids.iter().any(|k| self.nodes[k].style.z != 0) {
            kids.sort_by_key(|k| self.nodes[k].style.z);
        }
        if !n.scrolls() {
            let mut low = bottom;
            for k in kids {
                low = self.place(k, Some(key), (x, y), order).max(low);
            }
            return if self.nodes[&id].style.overflow == Overflow::Hidden { bottom } else { low };
        }
        let (b, p) = (n.style.border, n.padding());
        let view = ((w - b[1] - b[3]).max(0.0), (h - b[0] - b[2]).max(0.0));
        let inner = scroll_key(id);
        let mine = *order;
        *order += 1;
        // Made first, so children have a layer to be in. Its height follows.
        let known = self.layers.get(&inner).map_or(view.1, |l| l.info.h);
        let mut info = LayerInfo {
            key: inner,
            parent: Some(key),
            order: mine,
            x: x + b[3],
            y: y + b[0],
            w: view.0,
            h: known,
            viewport: Some(view),
            scroll_to: None,
            opacity: 1.0,
            dx: 0.0,
            dy: 0.0,
            scale: 1.0,
            ms: 0.0,
            easing: Easing::Linear,
        };
        if !self.layers.contains_key(&inner) {
            self.layer(inner, id, true, 0.0, info.clone());
        }
        let mut low = 0.0f32;
        for k in kids {
            low = self.place(k, Some(inner), (-b[3], -b[0]), order).max(low);
        }
        if let Some(l) = self.nodes[&id].lines.as_ref().filter(|_| self.nodes[&id].kind == Kind::TextArea) {
            low = p[0] - b[0] + l.height();
        }
        info.h = (low + p[2] - b[2]).ceil().max(view.1);
        self.layer(inner, id, true, 0.0, info);
        bottom
    }

    /// Asks the server for the rows of long lists that can be seen, and some around them.
    fn ask_for_rows(&mut self) {
        let lists: Vec<NodeId> = self.nodes.values().filter(|n| n.kind == Kind::List && n.visible).map(|n| n.id).collect();
        for id in lists {
            let n = &self.nodes[&id];
            let Some(l) = self.layers.get(&n.layer) else { continue };
            let (row, count) = (n.prop("height").num().max(1.0) as f32, n.prop("count").num() as u32);
            let view = l.info.viewport.map_or(l.info.h, |v| v.1);
            let first = ((l.scroll - n.area.y) / row).floor().max(0.0) as u32;
            let last = (((l.scroll + view - n.area.y) / row).ceil().max(0.0) as u32).min(count);
            // One more screen on each side, and asked for again when half of that is used up.
            let page = ((view / row) as u32).max(8);
            let have = self.ranges.get(&id).copied().unwrap_or((0, 0));
            let enough = have.0 <= first.saturating_sub(page / 2) && have.1 >= (last + page / 2).min(count);
            if !enough && last > first {
                let want = (first.saturating_sub(page), (last + page).min(count));
                self.ranges.insert(id, want);
                self.ups.push(Up::Range { list: id, first: want.0, last: want.1 });
            }
        }
    }

    /// The compositor scrolled a layer.
    pub fn scrolled(&mut self, key: Key, to: f32) {
        let Some(l) = self.layers.get_mut(&key) else { return };
        if l.scroll == to {
            return;
        }
        l.scroll = to;
        let root = l.root;
        self.ask_for_rows();
        if let Some((x, y)) = self.at {
            self.rehover(x, y);
        }
        self.fire(root, "scroll", &[("top", to.into())]);
    }

    fn scroll_to(&mut self, id: NodeId, to: f32) {
        if let Some(l) = self.layers.get_mut(&scroll_key(id)) {
            let to = to.clamp(0.0, (l.info.h - l.info.viewport.map_or(0.0, |v| v.1)).max(0.0));
            l.scroll = to;
            l.info.scroll_to = Some(to);
            l.sent = false;
            self.ask_for_rows();
        }
    }

    // ---- Input -------------------------------------------------------------------------------------------------------

    /// Where a layer's content starts in the window, and what part of the window can show it.
    fn origin(&self, key: Key) -> (f32, f32, Area) {
        let Some(l) = self.layers.get(&key) else { return (0.0, 0.0, Area::default()) };
        let (px, py, clip) = match l.info.parent {
            Some(p) => self.origin(p),
            None => (0.0, 0.0, Area::new(0.0, 0.0, self.size.0, self.size.1)),
        };
        let (x, y) = (px + l.info.x + l.info.dx, py + l.info.y + l.info.dy);
        match l.info.viewport {
            Some((w, h)) => (x, y - l.scroll, clip.meet(&Area::new(x, y, w, h))),
            None => (x, y, clip),
        }
    }

    /// The nearest node at a place in the window.
    fn hit(&self, x: f32, y: f32) -> Option<NodeId> {
        let mut layers: Vec<&Layer> = self.layers.values().collect();
        layers.sort_by_key(|l| std::cmp::Reverse(l.info.order));
        layers.into_iter().find_map(|l| {
            let (ox, oy, clip) = self.origin(l.info.key);
            if !clip.contains(x, y) {
                return None;
            }
            let (x, y) = (x - ox, y - oy);
            if l.inside {
                let kids = &self.nodes[&l.root].kids;
                return kids.iter().rev().find_map(|k| self.hit_node(*k, l.info.key, x, y)).or(Some(l.root));
            }
            self.hit_node(l.root, l.info.key, x, y)
        })
    }

    fn hit_node(&self, id: NodeId, layer: Key, x: f32, y: f32) -> Option<NodeId> {
        let n = &self.nodes[&id];
        if !n.visible || n.layer != layer || !n.style.pointer_events {
            return None;
        }
        let inside = n.area.contains(x, y);
        if !n.scrolls() && (inside || n.style.overflow == Overflow::Visible) {
            let mut kids = n.kids.clone();
            kids.sort_by_key(|k| self.nodes[k].style.z);
            if let Some(h) = kids.iter().rev().find_map(|k| self.hit_node(*k, layer, x, y)) {
                return Some(h);
            }
        }
        inside.then_some(id)
    }

    fn rehover(&mut self, x: f32, y: f32) {
        let mut chain = vec![];
        let mut at = self.hit(x, y);
        while let Some(id) = at {
            chain.push(id);
            at = self.nodes[&id].parent;
        }
        let cursor = chain.first().map_or(Cursor::Default, |id| {
            let n = &self.nodes[id];
            if n.states & css::DISABLED != 0 { Cursor::NotAllowed } else { n.style.cursor }
        });
        if cursor != self.cursor {
            self.cursor = cursor;
            self.out.push(Out::Cursor(cursor));
        }
        if chain == self.hover {
            return;
        }
        let old = std::mem::replace(&mut self.hover, chain.clone());
        for id in old.iter().filter(|i| !chain.contains(i)) {
            self.set_state(*id, css::HOVER, false);
            self.fire_own(*id, "leave");
        }
        for id in chain.iter().filter(|i| !old.contains(i)) {
            self.set_state(*id, css::HOVER, true);
            self.fire_own(*id, "hover");
        }
    }

    fn fire_own(&mut self, id: NodeId, event: &str) {
        if self.nodes.get(&id).is_some_and(|n| n.on.iter().any(|(e, _)| e == event)) {
            self.fire(id, event, &[]);
        }
    }

    pub fn pointer(&mut self, x: f32, y: f32, what: Pointer) {
        self.settle();
        self.at = (what != Pointer::Leave).then_some((x, y));
        if what == Pointer::Leave {
            for id in std::mem::take(&mut self.hover) {
                self.set_state(id, css::HOVER, false);
                self.fire_own(id, "leave");
            }
            return;
        }
        self.rehover(x, y);
        let place = |ui: &Self, id: NodeId| {
            let n = &ui.nodes[&id];
            let (ox, oy, _) = ui.origin(n.layer);
            (x - ox - n.area.x, y - oy - n.area.y)
        };
        let spot = |ui: &Self, id: NodeId| {
            let (x, y) = place(ui, id);
            [("x", Value::from(x)), ("y", y.into())]
        };
        match what {
            Pointer::Move => {
                if let Some(id) = self.selecting {
                    self.point_caret(id, place(self, id), 1, true);
                } else if let Some(id) = self.pressed {
                    let p = spot(self, id);
                    self.fire(id, "drag", &p);
                }
            }
            Pointer::Down(Button::Left, clicks) => {
                let hit = self.hover.first().copied();
                self.pressed = hit;
                for id in self.hover.clone() {
                    self.set_state(id, css::ACTIVE, true);
                }
                let target = self.hover.iter().find(|i| self.focusable(**i)).copied();
                self.set_focus(target);
                if let Some(id) = target.filter(|i| self.nodes[i].field.is_some()) {
                    self.selecting = Some(id);
                    self.point_caret(id, place(self, id), clicks, false);
                }
                if let Some(id) = hit {
                    let p = spot(self, id);
                    self.fire(id, "press", &p);
                }
            }
            Pointer::Up(Button::Left) => {
                self.selecting = None;
                let active: Vec<NodeId> = self.nodes.values().filter(|n| n.states & css::ACTIVE != 0).map(|n| n.id).collect();
                for id in active {
                    self.set_state(id, css::ACTIVE, false);
                }
                if let Some(id) = self.pressed.take().filter(|p| self.hover.contains(p) || self.hover.first().is_some_and(|h| self.within(*h, *p))) {
                    let p = spot(self, id);
                    self.fire(id, "click", &p);
                }
            }
            Pointer::Down(Button::Right, _) => {
                if let Some(id) = self.hover.first().copied() {
                    let p = [("x", x.into()), ("y", y.into())];
                    self.fire(id, "context", &p);
                }
            }
            _ => {}
        }
        if let (Pointer::Down(Button::Left, 2), Some(id)) = (what, self.hover.first().copied()) {
            let p = spot(self, id);
            self.fire(id, "dblclick", &p);
        }
    }

    fn within(&self, mut id: NodeId, of: NodeId) -> bool {
        loop {
            if id == of {
                return true;
            }
            match self.nodes[&id].parent {
                Some(p) => id = p,
                None => return false,
            }
        }
    }

    fn focusable(&self, id: NodeId) -> bool {
        let n = &self.nodes[&id];
        matches!(n.kind, Kind::Button | Kind::Input | Kind::TextArea) && n.visible && n.states & css::DISABLED == 0
    }

    fn set_focus(&mut self, id: Option<NodeId>) {
        if self.focus != id {
            if let Some(old) = self.focus.take() {
                self.set_state(old, css::FOCUS, false);
                self.damage_field(old);
            }
            self.focus = id;
            if let Some(id) = id {
                // Rings around clicked buttons only distract; fields need them.
                self.set_state(id, css::FOCUS, self.nodes[&id].field.is_some());
            }
        }
        self.blink(true);
    }

    fn tab(&mut self, back: bool) {
        let (mut all, mut stack) = (vec![], vec![self.root]);
        while let Some(id) = stack.pop() {
            if self.focusable(id) {
                all.push(id);
            }
            stack.extend(self.nodes[&id].kids.iter().rev());
        }
        if all.is_empty() {
            return;
        }
        let at = self.focus.and_then(|f| all.iter().position(|a| *a == f));
        let next = match (at, back) {
            (None, false) => 0,
            (None, true) => all.len() - 1,
            (Some(i), false) => (i + 1) % all.len(),
            (Some(i), true) => (i + all.len() - 1) % all.len(),
        };
        self.set_focus(Some(all[next]));
        self.set_state(all[next], css::FOCUS, true);
    }

    pub fn key(&mut self, k: &Press) {
        self.settle();
        let from = self.focus.unwrap_or(self.root);
        if let Some(id) = self.focus.filter(|f| self.nodes[f].field.is_some())
            && self.field_key(id, k)
        {
            return;
        }
        let payload = [("key", k.key.as_str().into()), ("text", k.text.as_str().into()), ("ctrl", k.ctrl.into()), ("shift", k.shift.into()), ("alt", k.alt.into())];
        if self.focus.is_some_and(|f| self.nodes[&f].kind == Kind::Button) && (k.key == "Enter" || k.key == " ") {
            self.fire(from, "click", &[]);
            return;
        }
        if self.fire(from, "key", &payload) {
            return;
        }
        if k.key == "Tab" {
            self.tab(k.shift);
        }
    }

    // ---- Text fields -------------------------------------------------------------------------------------------------

    pub(crate) fn field_text(&self, id: NodeId) -> String {
        let n = &self.nodes[&id];
        match n.props.get("doc").and_then(Value::as_str) {
            Some(d) => self.docs.get(d).map(|d| d.text.clone()).unwrap_or_default(),
            None => n.field.as_ref().map(|f| f.text.clone()).unwrap_or_default(),
        }
    }

    fn reflow_field(&mut self, id: NodeId) {
        let mut text = self.field_text(id);
        let n = &self.nodes[&id];
        if n.prop("password").truthy() {
            text = "•".repeat(text.chars().count());
        }
        let p = n.padding();
        let area = n.kind == Kind::TextArea;
        let width = (n.area.w - p[1] - p[3]).max(10.0);
        let mut l = self.fonts.shape(&text, &n.style, area && !n.style.nowrap);
        if area && !n.style.nowrap {
            l.break_all_lines(Some(width));
        }
        let n = self.nodes.get_mut(&id).unwrap();
        if area && n.lines.as_ref().map(|l| l.height()) != Some(l.height()) {
            self.relayout = true;
        }
        if let Some(f) = &mut n.field {
            f.sel = f.sel.refresh(&l);
        }
        n.lines = Some(l);
        self.damage_field(id);
    }

    fn damage_field(&mut self, id: NodeId) {
        let Some(n) = self.nodes.get(&id) else { return };
        let (layer, area) = (n.layer, n.area.grow(1.0));
        let inner = scroll_key(id);
        self.damage(layer, area);
        if let Some(l) = self.layers.get(&inner) {
            let a = Area::new(0.0, 0.0, l.info.w, l.info.h);
            self.damage(inner, a);
        }
    }

    fn caret_to_end(&mut self, id: NodeId) {
        let n = self.nodes.get_mut(&id).unwrap();
        if let (Some(l), Some(f)) = (&n.lines, &mut n.field) {
            f.sel = Selection::from_byte_index(l, l.text_len(), parley::Affinity::Upstream);
        }
    }

    fn point_caret(&mut self, id: NodeId, (x, y): (f32, f32), clicks: u8, extend: bool) {
        let scroll = self.layers.get(&scroll_key(id)).map_or(0.0, |l| l.scroll);
        let n = self.nodes.get_mut(&id).unwrap();
        let p = n.padding();
        if let (Some(l), Some(f)) = (&n.lines, &mut n.field) {
            let top = if n.kind == Kind::Input { (n.area.h - l.height()) / 2.0 } else { p[0] - scroll };
            let (x, y) = (x - p[3] + f.shift, y - top);
            f.sel = match (extend, clicks) {
                (true, _) => f.sel.extend_to_point(l, x, y),
                (_, 2) => Selection::word_from_point(l, x, y),
                (_, 3..) => Selection::hard_line_from_point(l, x, y),
                _ => Selection::from_point(l, x, y),
            };
        }
        self.blink(true);
        self.show_caret(id);
    }

    /// Scrolls so that the caret can be seen.
    fn show_caret(&mut self, id: NodeId) {
        self.settle();
        let scroll = self.layers.get(&scroll_key(id)).map(|l| (l.scroll, l.info.viewport.map_or(0.0, |v| v.1)));
        let n = self.nodes.get_mut(&id).unwrap();
        let p = n.padding();
        let (Some(l), Some(f)) = (&n.lines, &mut n.field) else { return };
        let c = f.sel.focus().geometry(l, 1.0);
        let mut to = None;
        if n.kind == Kind::Input {
            let room = n.area.w - p[1] - p[3];
            f.shift = f.shift.min(c.x0 as f32).max(c.x1 as f32 - room).min((l.full_width() + 2.0 - room).max(0.0)).max(0.0);
        } else if let Some((at, view)) = scroll {
            let (top, bottom) = (c.y0 as f32, c.y1 as f32 + p[0] + p[2]);
            if top < at {
                to = Some(top);
            } else if bottom > at + view {
                to = Some(bottom - view);
            }
        }
        if let Some(to) = to {
            self.scroll_to(id, to);
        }
        self.damage_field(id);
    }

    /// Replaces the selection.
    fn insert(&mut self, id: NodeId, ins: &str) {
        let n = &self.nodes[&id];
        let f = n.field.as_ref().unwrap();
        let mut r = f.sel.text_range();
        if n.prop("password").truthy() {
            // The selection counts dots, which take three bytes each.
            let at = |i: usize| f.text.char_indices().map(|(i, _)| i).nth(i / 3).unwrap_or(f.text.len());
            r = at(r.start)..at(r.end);
        }
        let ins: String = if n.kind == Kind::Input { ins.chars().filter(|c| !c.is_control()).collect() } else { ins.replace("\r\n", "\n") };
        if r.is_empty() && ins.is_empty() {
            return;
        }
        let text = self.field_text(id);
        let (from, to) = (r.start.min(text.len()), r.end.min(text.len()));
        let e = Edit::replace(text.len(), from, to - from, &ins);
        let caret = from + ins.len();
        if let Some(d) = self.nodes[&id].props.get("doc").and_then(Value::as_str).map(str::to_string) {
            if let Some((base, edit)) = self.docs.get_mut(&d).and_then(|r| r.local(e)) {
                self.ups.push(Up::Edit { doc: d.clone(), base, edit });
            }
            self.doc_changed(&d, |_| {});
        } else if let Some(text) = e.apply(&text) {
            self.nodes.get_mut(&id).unwrap().field.as_mut().unwrap().text = text;
            self.reflow_field(id);
        }
        let n = self.nodes.get_mut(&id).unwrap();
        let caret = if n.prop("password").truthy() { n.field.as_ref().unwrap().text[..caret].chars().count() * 3 } else { caret };
        if let (Some(l), Some(f)) = (&n.lines, &mut n.field) {
            f.sel = Selection::from_byte_index(l, caret, parley::Affinity::Downstream);
        }
        self.show_caret(id);
        let v = [("value", Value::from(self.field_text(id)))];
        for event in ["bind", "input"] {
            self.fire(id, event, &v);
        }
    }

    pub fn paste(&mut self, text: &str) {
        if let Some(id) = self.focus.filter(|f| self.nodes[f].field.is_some()) {
            self.insert(id, text);
        } else {
            self.fire(self.root, "key", &[("key", "Paste".into()), ("text", text.into())]);
        }
    }

    fn selected(&self, id: NodeId) -> String {
        let n = &self.nodes[&id];
        if n.prop("password").truthy() {
            return String::new();
        }
        let r = n.field.as_ref().map(|f| f.sel.text_range()).unwrap_or_default();
        self.field_text(id).get(r).unwrap_or_default().into()
    }

    /// Returns whether the field used the key.
    fn field_key(&mut self, id: NodeId, k: &Press) -> bool {
        let n = self.nodes.get_mut(&id).unwrap();
        let area = n.kind == Kind::TextArea;
        let (Some(l), Some(f)) = (&n.lines, &mut n.field) else { return false };
        let s = f.sel;
        let moved = match (k.key.as_str(), k.ctrl) {
            ("ArrowLeft", false) => Some(s.previous_visual(l, k.shift)),
            ("ArrowRight", false) => Some(s.next_visual(l, k.shift)),
            ("ArrowLeft", true) => Some(s.previous_visual_word(l, k.shift)),
            ("ArrowRight", true) => Some(s.next_visual_word(l, k.shift)),
            ("ArrowUp", _) if area => Some(s.previous_line(l, k.shift)),
            ("ArrowDown", _) if area => Some(s.next_line(l, k.shift)),
            ("PageUp", _) if area => Some(s.move_lines(l, -20, k.shift)),
            ("PageDown", _) if area => Some(s.move_lines(l, 20, k.shift)),
            ("Home", false) => Some(s.line_start(l, k.shift)),
            ("End", false) => Some(s.line_end(l, k.shift)),
            ("Home", true) => Some(s.move_lines(l, isize::MIN / 2, k.shift)),
            ("End", true) => Some(s.move_lines(l, isize::MAX / 2, k.shift)),
            ("a", true) => Some(Selection::from_byte_index(l, 0, parley::Affinity::Downstream).move_lines(l, isize::MAX / 2, true)),
            _ => None,
        };
        if let Some(sel) = moved {
            f.sel = sel;
            self.blink(true);
            self.show_caret(id);
            return true;
        }
        match (k.key.as_str(), k.ctrl) {
            ("Backspace" | "Delete", word) => {
                if s.is_collapsed() {
                    f.sel = match (k.key == "Backspace", word) {
                        (true, false) => s.previous_visual(l, true),
                        (true, true) => s.previous_visual_word(l, true),
                        (false, false) => s.next_visual(l, true),
                        (false, true) => s.next_visual_word(l, true),
                    };
                }
                self.insert(id, "");
                true
            }
            ("Enter", _) if area => {
                self.insert(id, "\n");
                true
            }
            ("Enter", _) => {
                let v = [("value", Value::from(self.field_text(id)))];
                self.fire(id, "submit", &v)
            }
            ("c" | "x", true) => {
                let t = self.selected(id);
                if !t.is_empty() {
                    self.out.push(Out::Copy(t));
                    if k.key == "x" {
                        self.insert(id, "");
                    }
                }
                true
            }
            ("Tab", _) => false,
            (_, true) => false,
            _ if !k.text.is_empty() && !k.text.chars().any(char::is_control) => {
                self.insert(id, &k.text.clone());
                true
            }
            _ => false,
        }
    }

    fn remote_edit(&mut self, doc: &str, rev: u64, e: Edit, by: u32) {
        let Some(r) = self.docs.get_mut(doc) else { return };
        if by == self.viewer && r.pending() {
            if let Some((base, edit)) = r.ack(rev) {
                self.ups.push(Up::Edit { doc: doc.into(), base, edit });
            }
            return;
        }
        if let Some(e) = r.remote(rev, e) {
            let fields: Vec<NodeId> = self.fields_of(doc);
            let sels: Vec<_> = fields.iter().map(|id| self.nodes[id].field.as_ref().unwrap().sel).collect();
            self.doc_changed(doc, |_| {});
            for (id, s) in fields.into_iter().zip(sels) {
                let n = self.nodes.get_mut(&id).unwrap();
                if let (Some(l), Some(f)) = (&n.lines, &mut n.field) {
                    let at = |c: parley::editing::Cursor| parley::editing::Cursor::from_byte_index(l, e.shift(c.index()), c.affinity());
                    f.sel = Selection::new(at(s.anchor()), at(s.focus()));
                }
            }
        }
    }

    fn fields_of(&self, doc: &str) -> Vec<NodeId> {
        self.nodes.values().filter(|n| n.field.is_some() && n.props.get("doc").and_then(Value::as_str) == Some(doc)).map(|n| n.id).collect()
    }

    fn doc_changed(&mut self, doc: &str, f: impl Fn(&mut Field)) {
        for id in self.fields_of(doc) {
            f(self.nodes.get_mut(&id).unwrap().field.as_mut().unwrap());
            self.reflow_field(id);
        }
    }

    fn blink(&mut self, on: bool) {
        (self.caret_on, self.caret_at) = (on && self.active, self.now);
        if let Some(id) = self.focus.filter(|f| self.nodes.get(f).is_some_and(|n| n.field.is_some())) {
            self.damage_caret(id);
        }
    }

    fn damage_caret(&mut self, id: NodeId) {
        match self.caret(id) {
            Some((key, a)) => self.damage(key, a.grow(1.0)),
            None => self.damage_field(id),
        }
    }

    /// The caret's place, and the layer it is drawn in.
    pub(crate) fn caret(&self, id: NodeId) -> Option<(Key, Area)> {
        let n = self.nodes.get(&id)?;
        let (l, f) = (n.lines.as_ref()?, n.field.as_ref()?);
        let c = f.sel.focus().geometry(l, 1.5);
        let p = n.padding();
        let (key, x, y) = if n.kind == Kind::Input {
            (n.layer, n.area.x + p[3] - f.shift, n.area.y + (n.area.h - l.height()) / 2.0)
        } else {
            (scroll_key(id), p[3] - n.style.border[3], p[0] - n.style.border[0])
        };
        Some((key, Area::new(x + c.x0 as f32, y + c.y0 as f32, 1.5, (c.y1 - c.y0) as f32)))
    }

    // ---- Frames ------------------------------------------------------------------------------------------------------

    /// When `frame` should be called next, if nothing else happens.
    pub fn wake(&self) -> Option<Duration> {
        if self.nodes.values().any(|n| !n.fades.is_empty()) {
            return Some(Duration::ZERO);
        }
        let typing = self.active && self.focus.is_some_and(|f| self.nodes.get(&f).is_some_and(|n| n.field.is_some()));
        typing.then(|| BLINK.saturating_sub(self.now.elapsed().max(self.caret_at.elapsed())).max(Duration::from_millis(1)))
    }

    /// Settles everything that changed, draws it, and says what the compositor needs to know.
    pub fn frame(&mut self, now: Instant) -> Vec<Out> {
        self.now = now;
        self.fade();
        if self.active && now.duration_since(self.caret_at) >= BLINK {
            let on = !self.caret_on;
            self.blink(on);
        }
        // Laying out text can change heights, which asks for one more round.
        for _ in 0..4 {
            self.settle();
            if !self.relayout && self.restyle.is_empty() {
                break;
            }
        }
        let keys: Vec<Key> = self.layers.keys().copied().collect();
        for k in keys {
            let l = self.layers.get_mut(&k).unwrap();
            if !l.sent {
                l.sent = true;
                self.out.push(Out::Layer(l.info.clone()));
                l.info.scroll_to = None;
            }
            if let Some(p) = self.paint(k) {
                self.out.push(p);
            }
        }
        for hash in self.images.wanted() {
            self.ups.push(Up::Blob { hash });
        }
        std::mem::take(&mut self.out)
    }

    fn fade(&mut self) {
        let now = self.now;
        let mut dirty = vec![];
        for n in self.nodes.values_mut().filter(|n| !n.fades.is_empty()) {
            for f in std::mem::take(&mut n.fades) {
                let t = now.saturating_duration_since(f.start).as_secs_f32() * 1000.0 / f.ms;
                set_shown(&mut n.shown, f.what, mix(&f.from, &f.to, f.easing.at(t)));
                if t < 1.0 {
                    n.fades.push(f);
                }
            }
            dirty.push((n.layer, n.extent()));
        }
        for (l, a) in dirty {
            self.damage(l, a);
        }
    }

    /// The pixels of a layer, as red, green, blue and alpha, premultiplied.
    pub fn pixels(&self, key: Key) -> Option<&Pixmap> {
        self.layers.get(&key)?.buf.as_ref()
    }

    /// Finds a visible text, for tests: the middle of it in the window.
    pub fn find(&self, text: &str) -> Option<(f32, f32)> {
        let mut found: Vec<&N> = self.nodes.values().filter(|n| n.visible && n.kind == Kind::Text && n.prop("text").text() == text).collect();
        found.sort_by_key(|n| n.id);
        let n = found.first()?;
        let (x, y, _) = self.origin(n.layer);
        Some((x + n.area.x + n.area.w / 2.0, y + n.area.y + n.area.h / 2.0))
    }

    /// The value of a client variable, for tests.
    pub fn client_var(&self, name: &str) -> Value {
        self.program.client_vars.iter().position(|v| v.0 == name).map(|i| self.vm.client(i)).unwrap_or_default()
    }
}

fn set_shown(shown: &mut (Color, Paint, Color), what: Animated, p: Paint) {
    let flat = |p: &Paint| match p {
        Paint::Solid(c) => *c,
        _ => Color([0; 4]),
    };
    match what {
        Animated::Color => shown.0 = flat(&p),
        Animated::Background => shown.1 = p,
        _ => shown.2 = flat(&p),
    }
}

fn mix(a: &Paint, b: &Paint, t: f32) -> Paint {
    if t >= 1.0 {
        return b.clone();
    }
    let color = |p: &Paint, other: &Paint| match (p, other) {
        (Paint::Solid(c), _) => *c,
        // Fades from the same colour, not from black.
        (_, Paint::Solid(c)) => Color([c.0[0], c.0[1], c.0[2], 0]),
        _ => Color([0; 4]),
    };
    let (mut x, mut y) = (color(a, b), color(b, a));
    if x.0[3] == 0 {
        x = Color([y.0[0], y.0[1], y.0[2], 0]);
    }
    if y.0[3] == 0 {
        y = Color([x.0[0], x.0[1], x.0[2], 0]);
    }
    Paint::Solid(Color(std::array::from_fn(|i| (x.0[i] as f32 + (y.0[i] as f32 - x.0[i] as f32) * t).round() as u8)))
}

fn measure(n: &mut N, fonts: &mut Fonts, images: &mut Images, known: taffy::Size<Option<f32>>, avail: taffy::Size<AvailableSpace>) -> taffy::Size<f32> {
    if n.kind == Kind::Image {
        let (w, h) = images.size(&n.prop("src").text());
        return taffy::Size { width: known.width.unwrap_or(w), height: known.height.unwrap_or(h) };
    }
    let text = n.prop("text").text();
    // Shaped once; `broken` below zero marks lines that hold the whole text.
    if n.lines.is_none() || (n.style.ellipsis && n.broken >= 0.0) {
        n.lines = Some(fonts.shape(&text, &n.style, !n.style.nowrap));
    }
    n.broken = -1.0;
    let l = n.lines.as_mut().unwrap();
    let limit = known.width.or(match avail.width {
        AvailableSpace::Definite(w) => Some(w),
        AvailableSpace::MinContent => Some(0.0),
        AvailableSpace::MaxContent => None,
    });
    if n.style.nowrap {
        l.break_all_lines(None);
        let w = l.width().ceil();
        let w = if n.style.ellipsis { limit.map_or(w, |m| w.min(m)) } else { w };
        return taffy::Size { width: known.width.unwrap_or(w), height: l.height() };
    }
    let limit = match avail.width {
        AvailableSpace::MinContent if known.width.is_none() => Some(l.calculate_content_widths().min),
        _ => limit,
    };
    // A hair more, so that a width that was just measured is not too narrow after rounding.
    l.break_all_lines(limit.map(|w| w + 0.01));
    taffy::Size { width: known.width.unwrap_or(l.width().ceil()), height: l.height() }
}

/// Breaks a text for the width it finally got.
fn break_text(n: &mut N, fonts: &mut Fonts, w: f32) {
    let Some(l) = n.lines.as_mut() else { return };
    if n.style.nowrap && n.style.ellipsis && l.width() > w + 1.0 {
        n.lines = Some(fonts.shorten(&n.props["text"].text(), &n.style, w));
    } else {
        l.break_all_lines(if n.style.nowrap { None } else { Some(w + 0.01) });
    }
    // Lines are aligned in the width they were broken for, so this is told again for a single line.
    if n.style.text_align != css::Align::Start {
        let l = n.lines.as_mut().unwrap();
        align(l, n.style.text_align);
        l.break_all_lines(Some(w.max(l.width()) + 0.01));
    }
    n.broken = w;
}
