//! What is on screen, kept next to the template it came from. A change visits only parts that read what changed.

use std::collections::HashMap;

use dmfl_compiler::Tpl;
use dmfl_scene::{Deps, FuncId, Kind, Node, NodeId, Op, Value, vm::Vm};

pub enum Live {
    Empty,
    Element { id: NodeId, last: Vec<Value>, kids: Vec<Live> },
    If { arm: Option<usize>, kids: Vec<Live> },
    Each { list: Option<NodeId>, total: usize, rows: Vec<Row> },
}

pub struct Row {
    key: Value,
    value: Value,
    index: usize,
    kids: Vec<Live>,
}

impl Live {
    pub fn id(&self) -> NodeId {
        match self {
            Live::Element { id, .. } => *id,
            _ => 0,
        }
    }

    /// The nodes this part has directly under its parent.
    fn tops(&self, out: &mut Vec<NodeId>) {
        match self {
            Live::Empty => {}
            Live::Element { id, .. } => out.push(*id),
            Live::If { kids, .. } => kids.iter().for_each(|k| k.tops(out)),
            Live::Each { list: Some(id), .. } => out.push(*id),
            Live::Each { rows, .. } => rows.iter().flat_map(|r| &r.kids).for_each(|k| k.tops(out)),
        }
    }
}

fn tops(kids: &[Live]) -> Vec<NodeId> {
    let mut out = vec![];
    kids.iter().for_each(|k| k.tops(&mut out));
    out
}

/// Rows sent before a client has said what it needs.
const FIRST_ROWS: u32 = 40;
/// Most rows one client can ask for in one list.
const MOST_ROWS: u32 = 1000;

pub struct Tree {
    pub vm: Vm,
    pub root: Option<Node>,
    reads: Deps,
    funcs: Vec<Deps>,
    next: NodeId,
    ranges: HashMap<NodeId, HashMap<u32, (u32, u32)>>,
    /// A list is wanted in another range.
    moved: bool,
}

type Locals = [(u8, Value)];

impl Tree {
    pub fn new(vm: Vm, reads: Deps, funcs: Vec<Deps>) -> Self {
        Self { vm, root: None, reads, funcs, next: 1, ranges: HashMap::new(), moved: false }
    }

    pub fn prop(&self, id: NodeId, name: &str) -> Option<Value> {
        let root = self.root.as_ref().filter(|r| r.id == id)?;
        root.props.iter().find(|p| p.0 == name).map(|p| p.1.clone())
    }

    /// Keeps the plain copy that new viewers get.
    pub fn mirror(&mut self, ops: &[Op]) {
        if let Some(root) = &mut self.root {
            for op in ops {
                if !crate::apply(root, op) {
                    tracing::error!("a patch doesn't fit its own tree: {op:?}");
                }
            }
        }
    }

    pub fn range(&mut self, list: NodeId, viewer: u32, first: u32, last: u32) {
        let last = last.clamp(first, first.saturating_add(MOST_ROWS));
        // Ids of lists that are gone would pile up otherwise.
        if self.ranges.contains_key(&list) {
            self.moved |= self.ranges.entry(list).or_default().insert(viewer, (first, last)) != Some((first, last));
        }
    }

    pub fn forget(&mut self, viewer: u32) {
        for r in self.ranges.values_mut() {
            self.moved |= r.remove(&viewer).is_some();
        }
    }

    fn eval(&mut self, f: FuncId) -> Value {
        self.vm.call(f, &[]).unwrap_or_else(|e| {
            tracing::warn!("an expression failed: {e}");
            Value::Null
        })
    }

    fn id(&mut self) -> NodeId {
        self.next += 1;
        self.next - 1
    }

    /// Makes nodes for a template. `attach` are loop variables to put on them.
    pub fn build(&mut self, t: &Tpl, attach: &Locals, out: &mut Vec<Node>) -> Live {
        match t {
            Tpl::Element { kind, tag, props, server, binds, on, children, .. } => {
                let id = self.id();
                let last: Vec<Value> = server.iter().map(|(_, f)| self.eval(*f)).collect();
                let props = props.iter().cloned().chain(server.iter().map(|s| s.0.clone()).zip(last.iter().cloned())).collect();
                let mut nodes = vec![];
                let kids = children.iter().map(|c| self.build(c, &[], &mut nodes)).collect();
                out.push(Node { id, kind: *kind, tag: tag.clone(), props, binds: binds.clone(), on: on.clone(), locals: attach.to_vec(), children: nodes });
                Live::Element { id, last, kids }
            }
            Tpl::If { arms, .. } => {
                let arm = self.arm(arms);
                let kids = arm.map_or(vec![], |a| arms[a].1.iter().map(|c| self.build(c, attach, out)).collect());
                Live::If { arm, kids }
            }
            Tpl::Each { list, row, .. } => {
                let value = self.eval(*list);
                let mut live = Live::Each { list: None, total: value.len(), rows: vec![] };
                let mut nodes = vec![];
                if row.is_some() {
                    let id = self.id();
                    self.ranges.insert(id, HashMap::new());
                    live = Live::Each { list: Some(id), total: value.len(), rows: vec![] };
                }
                for (index, key, value) in self.wanted(t, &live, &value) {
                    let kids = self.row(t, attach, index, &value, &mut nodes);
                    if let Live::Each { rows, .. } = &mut live {
                        rows.push(Row { key, value, index, kids });
                    }
                }
                match (&live, row) {
                    (Live::Each { list: Some(id), total, .. }, Some(h)) => out.push(Node {
                        id: *id,
                        kind: Kind::List,
                        tag: "list".into(),
                        props: vec![("count".into(), (*total).into()), ("height".into(), (*h).into())],
                        binds: vec![],
                        on: vec![],
                        locals: attach.to_vec(),
                        children: nodes,
                    }),
                    _ => out.append(&mut nodes),
                }
                live
            }
        }
    }

    fn arm(&mut self, arms: &[(Option<FuncId>, Vec<Tpl>)]) -> Option<usize> {
        arms.iter().position(|(c, _)| c.is_none_or(|c| self.eval(c).truthy()))
    }

    fn row(&mut self, t: &Tpl, attach: &Locals, index: usize, value: &Value, out: &mut Vec<Node>) -> Vec<Live> {
        let Tpl::Each { item, index: slot, row, body, .. } = t else { return vec![] };
        self.enter(t, index, value);
        let mut locals = if row.is_some() { vec![] } else { attach.to_vec() };
        if self.reads.locals >> item & 1 == 1 {
            locals.push((*item, value.clone()));
        }
        if let Some(s) = slot.filter(|s| self.reads.locals >> s & 1 == 1) {
            locals.push((s, index.into()));
        }
        let from = out.len();
        let kids = body.iter().map(|c| self.build(c, &locals, out)).collect();
        if row.is_some() {
            out[from].props.push(("row".into(), index.into()));
        }
        kids
    }

    fn enter(&mut self, t: &Tpl, i: usize, value: &Value) {
        if let Tpl::Each { item, index, .. } = t {
            self.vm.set_local(*item as usize, value.clone());
            if let Some(s) = index {
                self.vm.set_local(*s as usize, i.into());
            }
        }
    }

    /// The rows a list should have now: place, key and value.
    fn wanted(&mut self, t: &Tpl, live: &Live, value: &Value) -> Vec<(usize, Value, Value)> {
        let (Tpl::Each { key, .. }, Live::Each { list, .. }) = (t, live) else { return vec![] };
        let total = value.len();
        let places: Vec<usize> = match list {
            None => (0..total).collect(),
            Some(id) => {
                let r = self.ranges.get(id);
                let mut all: Vec<usize> = match r {
                    Some(r) if !r.is_empty() => r.values().flat_map(|(a, b)| *a as usize..(*b as usize).min(total)).collect(),
                    _ => (0..total.min(FIRST_ROWS as usize)).collect(),
                };
                all.sort_unstable();
                all.dedup();
                all
            }
        };
        let mut seen: HashMap<String, usize> = HashMap::new();
        places
            .into_iter()
            .map(|i| {
                let v = value.at(i);
                self.enter(t, i, &v);
                let mut k = key.map_or(i.into(), |k| self.eval(k));
                // The same key twice is a mistake in the app, but must not mix up rows.
                let n = seen.entry(k.text()).or_default();
                if *n > 0 {
                    k = Value::list([k, (*n).into()]);
                }
                *n += 1;
                (i, k, v)
            })
            .collect()
    }

    pub fn update(&mut self, t: &Tpl, live: &mut Live, changed: &Deps, ops: &mut Vec<Op>) {
        if changed.server != 0 || self.moved {
            self.visit(t, live, changed, 0, &mut 0, &[], ops);
            self.moved = false;
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn visit(&mut self, t: &Tpl, live: &mut Live, changed: &Deps, parent: NodeId, at: &mut u32, attach: &Locals, ops: &mut Vec<Op>) {
        if !t.deps().meets(changed) && !self.moved {
            let mut n = vec![];
            live.tops(&mut n);
            *at += n.len() as u32;
            return;
        }
        match (t, live) {
            (Tpl::Element { server, children, .. }, Live::Element { id, last, kids }) => {
                for ((prop, f), old) in server.iter().zip(last) {
                    if self.funcs[*f as usize].meets(changed) {
                        let v = self.eval(*f);
                        if v != *old {
                            *old = v.clone();
                            ops.push(Op::SetProp { id: *id, prop: prop.clone(), value: v });
                        }
                    }
                }
                let mut i = 0;
                for (t, l) in children.iter().zip(kids) {
                    self.visit(t, l, changed, *id, &mut i, &[], ops);
                }
                *at += 1;
            }
            (Tpl::If { arms, .. }, Live::If { arm, kids }) => {
                let depends = arms.iter().any(|(c, _)| c.is_some_and(|c| self.funcs[c as usize].meets(changed)));
                let now = if depends { self.arm(arms) } else { *arm };
                if now == *arm {
                    if let Some(a) = now {
                        for (t, l) in arms[a].1.iter().zip(kids) {
                            self.visit(t, l, changed, parent, at, attach, ops);
                        }
                    }
                    return;
                }
                ops.extend(tops(kids).into_iter().map(|id| Op::Remove { id }));
                let mut nodes = vec![];
                *kids = now.map_or(vec![], |a| arms[a].1.iter().map(|c| self.build(c, attach, &mut nodes)).collect());
                *arm = now;
                insert(nodes, parent, at, ops);
            }
            (Tpl::Each { .. }, live) => self.visit_each(t, live, changed, parent, at, attach, ops),
            _ => unreachable!("live parts mirror their template"),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn visit_each(&mut self, t: &Tpl, live: &mut Live, changed: &Deps, parent: NodeId, at: &mut u32, attach: &Locals, ops: &mut Vec<Op>) {
        let Tpl::Each { list: func, item, index: slot, body, .. } = t else { return };
        let again = self.moved || self.funcs[*func as usize].meets(changed);
        let fresh = if again {
            let v = self.eval(*func);
            Some((v.len(), self.wanted(t, live, &v)))
        } else {
            None
        };
        let Live::Each { list, total, rows } = live else { return };
        // Rows of a virtual list have the list itself as their parent.
        let mut inner = 0;
        let (parent, at) = match list {
            Some(id) => {
                *at += 1;
                (*id, &mut inner)
            }
            None => (parent, at),
        };
        let Some((n, fresh)) = fresh else {
            for r in rows {
                self.enter(t, r.index, &r.value);
                for (t, l) in body.iter().zip(&mut r.kids) {
                    self.visit(t, l, changed, parent, at, &[], ops);
                }
            }
            return;
        };
        if let Some(id) = list
            && n != *total
        {
            ops.push(Op::SetProp { id: *id, prop: "count".into(), value: n.into() });
        }
        *total = n;
        let text = |v: &Value| dmfl_scene::encode(v);
        let mut old: HashMap<Vec<u8>, Row> = HashMap::new();
        let mut order: Vec<Vec<u8>> = vec![];
        let keep: std::collections::HashSet<Vec<u8>> = fresh.iter().map(|f| text(&f.1)).collect();
        for r in std::mem::take(rows) {
            let k = text(&r.key);
            if keep.contains(&k) {
                order.push(k.clone());
                old.insert(k, r);
            } else {
                ops.extend(tops(&r.kids).into_iter().map(|id| Op::Remove { id }));
            }
        }
        // `order` from `head` on is what follows in the scene. Rows that were moved ahead are skipped there.
        let mut head = 0;
        for (index, key, value) in fresh {
            let k = text(&key);
            let Some(mut r) = old.remove(&k) else {
                let mut nodes = vec![];
                let kids = self.row(t, attach, index, &value, &mut nodes);
                insert(nodes, parent, at, ops);
                rows.push(Row { key, value, index, kids });
                continue;
            };
            while head < order.len() && order[head] != k && !old.contains_key(&order[head]) {
                head += 1;
            }
            if order.get(head) == Some(&k) {
                head += 1;
            } else {
                for (i, id) in tops(&r.kids).into_iter().enumerate() {
                    ops.push(Op::Move { id, index: *at + i as u32 });
                }
            }
            let mut c = *changed;
            let ids = tops(&r.kids);
            if r.value != value {
                c.locals |= 1 << item;
                r.value = value;
                if self.reads.locals >> item & 1 == 1 {
                    ops.extend(ids.iter().map(|id| Op::SetLocal { id: *id, slot: *item, value: r.value.clone() }));
                }
            }
            if r.index != index {
                r.index = index;
                if list.is_some() {
                    ops.push(Op::SetProp { id: ids[0], prop: "row".into(), value: index.into() });
                }
                if let Some(s) = slot {
                    c.locals |= 1 << s;
                    if self.reads.locals >> s & 1 == 1 {
                        ops.extend(ids.iter().map(|id| Op::SetLocal { id: *id, slot: *s, value: index.into() }));
                    }
                }
            }
            self.enter(t, index, &r.value);
            let mut locals = if list.is_some() { vec![] } else { attach.to_vec() };
            if self.reads.locals >> item & 1 == 1 {
                locals.push((*item, r.value.clone()));
            }
            if let Some(s) = slot.filter(|s| self.reads.locals >> s & 1 == 1) {
                locals.push((s, index.into()));
            }
            for (t, l) in body.iter().zip(&mut r.kids) {
                self.visit(t, l, &c, parent, at, &locals, ops);
            }
            rows.push(r);
        }
    }
}

fn insert(nodes: Vec<Node>, parent: NodeId, at: &mut u32, ops: &mut Vec<Op>) {
    for node in nodes {
        ops.push(Op::Insert { parent, index: *at, node });
        *at += 1;
    }
}
