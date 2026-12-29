//! Runs the server's half of an app. [`Instance`] holds its state and turns every change into a small patch, the same
//! one for each client that shows the app.

mod live;

use std::{
    any::Any,
    collections::{BTreeMap, HashMap, VecDeque},
    sync::Arc,
};

use anyhow::{Result, anyhow};
pub use dmfl_compiler::{App, compile};
pub use dmfl_scene as scene;
use dmfl_scene::{Deps, Down, NodeId, Op, Snapshot, Up, Value, text::Master, vm::Vm};
use live::Live;

/// An app's logic. Everything here runs on the server.
pub trait Logic: Send {
    fn start(&mut self, _cx: &mut Cx) {}

    /// A `server fn` was called by someone. `viewer` is the client they sit at.
    fn call(&mut self, cx: &mut Cx, func: &str, args: &[Value], viewer: u32);

    /// Something the app was waiting for, from [`Host::post`].
    fn event(&mut self, _cx: &mut Cx, _event: Box<dyn Any + Send>) {}

    /// Someone typed into a shared text.
    fn edited(&mut self, _cx: &mut Cx, _doc: &str) {}
}

/// What the logic can reach while it runs.
#[derive(Default)]
pub struct Cx {
    set: Vec<(String, Value)>,
    docs: BTreeMap<String, Master>,
    replaced: Vec<String>,
    asks: Vec<Box<dyn Any + Send>>,
    vars: HashMap<String, Value>,
}

impl Cx {
    /// Changes `server` state. Every client sees it in the next patch.
    pub fn set(&mut self, var: &str, v: impl Into<Value>) {
        let v = v.into();
        self.vars.insert(var.into(), v.clone());
        self.set.push((var.into(), v));
    }

    pub fn get(&self, var: &str) -> Value {
        self.vars.get(var).cloned().unwrap_or_default()
    }

    /// Puts a text behind `<textarea doc=NAME>`, replacing what was there.
    pub fn open_doc(&mut self, name: &str, text: String) {
        // The revision goes on, so edits of the old text that are still on their way are not mixed into this one.
        let rev = self.docs.get(name).map_or(0, |d| d.rev + 1);
        self.docs.insert(name.into(), Master::at(text, rev));
        self.replaced.push(name.into());
    }

    pub fn doc(&self, name: &str) -> Option<&str> {
        self.docs.get(name).map(|d| d.text.as_str())
    }

    /// Asks whoever runs the app for something, such as opening another one.
    pub fn ask(&mut self, what: impl Any + Send) {
        self.asks.push(Box::new(what));
    }
}

/// Patches kept for clients that reconnect.
const HISTORY: usize = 256;

pub struct Instance {
    app: Arc<App>,
    logic: Box<dyn Logic>,
    cx: Cx,
    tree: live::Tree,
    root: Live,
    revision: u64,
    history: VecDeque<(u64, Vec<Op>)>,
}

/// What came of an event.
#[derive(Default)]
pub struct Outcome {
    /// To be sent to every viewer.
    pub patch: Option<Down>,
    pub asks: Vec<Box<dyn Any + Send>>,
}

impl Instance {
    pub fn new(app: Arc<App>, logic: Box<dyn Logic>) -> Result<(Self, Outcome)> {
        let mut vm = Vm::new(&app.program)?;
        let mut cx = Cx::default();
        for (i, (n, v)) in app.program.server_vars.iter().zip(&app.server_init).enumerate() {
            vm.set_server(i, v.clone());
            cx.vars.insert(n.clone(), v.clone());
        }
        let mut s = Self {
            tree: live::Tree::new(vm, app.client_reads, app.program.funcs.iter().map(|f| f.deps).collect()),
            app,
            logic,
            cx,
            root: Live::Empty,
            revision: 1,
            history: VecDeque::new(),
        };
        s.logic.start(&mut s.cx);
        s.take_vars();
        s.cx.replaced.clear();
        let mut out = vec![];
        s.root = s.tree.build(&s.app.root, &[], &mut out);
        s.tree.root = out.pop();
        let asks = std::mem::take(&mut s.cx.asks);
        Ok((s, Outcome { patch: None, asks }))
    }

    pub fn app(&self) -> &App {
        &self.app
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// The window's title, which can depend on state.
    pub fn title(&self) -> String {
        self.tree.prop(self.root.id(), "title").map(|v| v.text()).unwrap_or_default()
    }

    pub fn call(&mut self, func: &str, args: &[Value], viewer: u32) -> Outcome {
        self.logic.call(&mut self.cx, func, args, viewer);
        self.commit(vec![])
    }

    pub fn event(&mut self, e: Box<dyn Any + Send>) -> Outcome {
        self.logic.event(&mut self.cx, e);
        self.commit(vec![])
    }

    /// Everything a client can send, except requests for blobs.
    pub fn up(&mut self, viewer: u32, m: Up) -> Result<Outcome> {
        match m {
            Up::Call { func, args, .. } => match self.app.server_fns.iter().find(|f| f.0 == func) {
                Some((_, n)) if *n == args.len() => Ok(self.call(&func, &args, viewer)),
                _ => Err(anyhow!("there is no server function {func} with {} values", args.len())),
            },
            Up::Range { list, first, last } => {
                self.tree.range(list, viewer, first, last);
                Ok(self.commit(vec![]))
            }
            Up::Edit { doc, base, edit } => {
                let d = self.cx.docs.get_mut(&doc).ok_or_else(|| anyhow!("no text {doc}"))?;
                let op = match d.edit(base, edit) {
                    Some(edit) => Op::Edit { doc: doc.clone(), rev: d.rev, edit, by: viewer },
                    // Made to a text that is no longer there, or too old. That client gets the current one.
                    None => Op::Doc { doc: doc.clone(), rev: d.rev, text: d.text.clone() },
                };
                if matches!(op, Op::Edit { .. }) {
                    self.logic.edited(&mut self.cx, &doc);
                }
                Ok(self.commit(vec![op]))
            }
            Up::Blob { .. } => Err(anyhow!("blobs are not kept here")),
        }
    }

    /// A client stopped looking. Rows only it wanted are dropped.
    pub fn left(&mut self, viewer: u32) -> Outcome {
        self.tree.forget(viewer);
        self.commit(vec![])
    }

    /// What brings a client up to date: the missing patches if they are still known, or everything.
    pub fn sync(&self, viewer: u32, have: Option<u64>) -> Vec<Down> {
        if let Some(have) = have
            && have <= self.revision
            && self.revision - have <= self.history.len() as u64
        {
            let missing = self.history.iter().filter(|(to, _)| *to > have);
            return missing.map(|(to, ops)| Down::Patch { from: to - 1, to: *to, ops: ops.clone() }).collect();
        }
        let reads = self.app.client_reads.server;
        let vars = (0..self.app.program.server_vars.len()).filter(|i| reads >> i & 1 == 1);
        vec![Down::Snapshot(Box::new(Snapshot {
            revision: self.revision,
            viewer,
            program: self.app.program.clone(),
            vars: vars.map(|i| (i as u8, self.tree.vm.server(i))).collect(),
            docs: self.cx.docs.iter().map(|(n, d)| (n.clone(), d.rev, d.text.clone())).collect(),
            root: self.tree.root.clone().expect("built in new"),
        }))]
    }

    /// Moves changed variables into the VM, and returns which they were.
    fn take_vars(&mut self) -> (Deps, Vec<Op>) {
        let (mut changed, mut ops) = (Deps::default(), vec![]);
        for (n, v) in std::mem::take(&mut self.cx.set) {
            let Some(i) = self.app.program.server_vars.iter().position(|x| *x == n) else {
                tracing::warn!("{} has no server variable {n}", self.app.program.name);
                continue;
            };
            if self.tree.vm.server(i) == v {
                continue;
            }
            self.tree.vm.set_server(i, v.clone());
            changed.server |= 1 << i;
            if self.app.client_reads.server >> i & 1 == 1 {
                ops.push(Op::SetVar { var: i as u8, value: v });
            }
        }
        (changed, ops)
    }

    fn commit(&mut self, mut ops: Vec<Op>) -> Outcome {
        for doc in std::mem::take(&mut self.cx.replaced) {
            if let Some(d) = self.cx.docs.get(&doc) {
                ops.push(Op::Doc { doc, rev: d.rev, text: d.text.clone() });
            }
        }
        let (changed, set) = self.take_vars();
        ops.extend(set);
        let from = ops.len();
        self.tree.update(&self.app.root, &mut self.root, &changed, &mut ops);
        self.tree.mirror(&ops[from..]);
        let asks = std::mem::take(&mut self.cx.asks);
        if ops.is_empty() {
            return Outcome { patch: None, asks };
        }
        self.revision += 1;
        self.history.push_back((self.revision, ops.clone()));
        if self.history.len() > HISTORY {
            self.history.pop_front();
        }
        Outcome { patch: Some(Down::Patch { from: self.revision - 1, to: self.revision, ops }), asks }
    }
}

/// Applies a structural change to a plain tree. Clients have their own, faster one.
pub fn apply(root: &mut scene::Node, op: &Op) -> bool {
    fn find(n: &mut scene::Node, id: NodeId) -> Option<&mut scene::Node> {
        if n.id == id {
            return Some(n);
        }
        n.children.iter_mut().find_map(|c| find(c, id))
    }
    fn parent(n: &mut scene::Node, id: NodeId) -> Option<(&mut scene::Node, usize)> {
        if let Some(i) = n.children.iter().position(|c| c.id == id) {
            return Some((n, i));
        }
        n.children.iter_mut().find_map(|c| parent(c, id))
    }
    let put = |list: &mut Vec<(String, Value)>, k: &str, v: &Value| match list.iter_mut().find(|p| p.0 == k) {
        Some(p) => p.1 = v.clone(),
        None => list.push((k.into(), v.clone())),
    };
    match op {
        Op::Insert { parent, index, node } => find(root, *parent).filter(|p| *index as usize <= p.children.len()).map(|p| p.children.insert(*index as usize, node.clone())),
        Op::Remove { id } => parent(root, *id).map(|(p, i)| drop(p.children.remove(i))),
        Op::Move { id, index } => parent(root, *id).map(|(p, i)| {
            let n = p.children.remove(i);
            p.children.insert((*index as usize).min(p.children.len()), n);
        }),
        Op::SetProp { id, prop, value } => find(root, *id).map(|n| put(&mut n.props, prop, value)),
        Op::SetLocal { id, slot, value } => find(root, *id).map(|n| match n.locals.iter_mut().find(|l| l.0 == *slot) {
            Some(l) => l.1 = value.clone(),
            None => n.locals.push((*slot, value.clone())),
        }),
        _ => Some(()),
    }
    .is_some()
}
