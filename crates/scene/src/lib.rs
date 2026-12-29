//! The scene format. The server keeps an app's logic and sends a snapshot of its interface, then patches. Every client
//! that shows the app holds the full tree, so hovering, scrolling, typing and animation never wait for the network.

pub mod css;
pub mod host;
pub mod text;
pub mod value;
pub mod vm;

use serde::{Deserialize, Serialize};
pub use value::Value;

pub type NodeId = u32;
/// Index of a compiled function: an expression, an event handler or a `client fn`.
pub type FuncId = u16;

/// The part of a compiled app that clients need. It never changes while the app runs.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Program {
    pub name: String,
    pub window: WindowSpec,
    pub rules: Vec<css::Rule>,
    #[serde(with = "serde_bytes")]
    pub wasm: Vec<u8>,
    pub consts: Vec<Value>,
    /// Names and first values of `client` state.
    pub client_vars: Vec<(String, Value)>,
    pub server_vars: Vec<String>,
    pub funcs: Vec<Func>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WindowSpec {
    pub title: String,
    pub width: f32,
    pub height: f32,
}

impl Default for WindowSpec {
    fn default() -> Self {
        Self { title: String::new(), width: 640.0, height: 440.0 }
    }
}

/// What a function reads, as bit sets, so a change reaches only what depends on it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Deps {
    pub client: u64,
    pub server: u64,
    pub locals: u64,
}

impl Deps {
    pub fn meets(&self, o: &Deps) -> bool {
        self.client & o.client | self.server & o.server | self.locals & o.locals != 0
    }

    pub fn join(&mut self, o: &Deps) {
        self.client |= o.client;
        self.server |= o.server;
        self.locals |= o.locals;
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Func {
    pub name: String,
    pub params: u8,
    pub deps: Deps,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    Box,
    Text,
    Button,
    Input,
    TextArea,
    Image,
    /// A virtualised list. Its children carry their row number, and only rows someone looks at exist.
    List,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Node {
    pub id: NodeId,
    pub kind: Kind,
    /// Name in the source, for selectors.
    pub tag: String,
    pub props: Vec<(String, Value)>,
    /// Props worked out on the client, because they depend on client state.
    pub binds: Vec<(String, FuncId)>,
    pub on: Vec<(String, FuncId)>,
    /// Values of loop variables, for functions of this node and below.
    pub locals: Vec<(u8, Value)>,
    pub children: Vec<Node>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Op {
    Insert { parent: NodeId, index: u32, node: Node },
    Remove { id: NodeId },
    /// To another place under the same parent. `index` counts without the node itself.
    Move { id: NodeId, index: u32 },
    SetProp { id: NodeId, prop: String, value: Value },
    SetLocal { id: NodeId, slot: u8, value: Value },
    /// Server state that client functions read.
    SetVar { var: u8, value: Value },
    /// A change to a shared text, already transformed to apply to revision `rev - 1`.
    Edit { doc: String, rev: u64, edit: text::Edit, by: u32 },
    /// Replaces a shared text, for example when another file is opened.
    Doc { doc: String, rev: u64, text: String },
}

/// Server to client.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Down {
    Snapshot(Box<Snapshot>),
    Patch { from: u64, to: u64, ops: Vec<Op> },
    Blob { hash: [u8; 32], #[serde(with = "serde_bytes")] data: Vec<u8> },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    pub revision: u64,
    /// This client's number, to recognise its own edits.
    pub viewer: u32,
    pub program: Program,
    pub vars: Vec<(u8, Value)>,
    pub docs: Vec<(String, u64, String)>,
    pub root: Node,
}

/// Client to server.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Up {
    /// A `server fn`, with the revision the user was looking at.
    Call { func: String, args: Vec<Value>, seen: u64 },
    /// Rows this client wants to have, including a margin.
    Range { list: NodeId, first: u32, last: u32 },
    /// An edit made to revision `base` of a shared text.
    Edit { doc: String, base: u64, edit: text::Edit },
    Blob { hash: [u8; 32] },
}

pub fn encode<T: Serialize>(v: &T) -> Vec<u8> {
    postcard::to_stdvec(v).expect("scene messages always encode")
}

pub fn decode<'a, T: Deserialize<'a>>(b: &'a [u8]) -> anyhow::Result<T> {
    Ok(postcard::from_bytes(b)?)
}
