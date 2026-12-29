//! Runs compiled functions. The WebAssembly module has no memory and sees only the functions below, which pass values
//! as small numbers into a table that lives for one call. Work and memory per call are limited, so a faulty or hostile
//! app can't hang a client. The server uses the same module, so both ends always agree on a result.

use std::sync::Arc;

use anyhow::{Result, anyhow};
use wasmi::{Caller, Config, Engine, Error, Func, Linker, Module, Store, Val};

use crate::{Deps, FuncId, Program, Value};

/// Steps a call may take. An ordinary handler needs a few hundred.
const FUEL: u64 = 2_000_000;
/// Values a call may create.
const MAX_VALUES: usize = 200_000;
/// Longest text a call may build.
const MAX_LEN: usize = 4 << 20;
/// Bytes of text and entries of lists a call may build in total, since copying them takes time that fuel doesn't count.
const MAX_WORK: usize = 64 << 20;

/// The host functions, in import order: name, parameters, whether there is a result.
pub const IMPORTS: &[(&str, usize, bool)] = &[
    ("const", 1, true),
    ("client", 1, true),
    ("set", 2, false),
    ("server", 1, true),
    ("local", 1, true),
    ("bin", 3, true),
    ("un", 2, true),
    ("truthy", 1, true),
    ("member", 2, true),
    ("index", 2, true),
    ("push", 1, false),
    ("call", 1, false),
    ("builtin", 1, true),
    ("len", 1, true),
    ("at", 2, true),
    ("list", 0, true),
    ("map", 0, true),
];

/// Functions of the language: name, fewest and most arguments.
pub const BUILTINS: &[(&str, usize, usize)] = &[
    ("contains", 2, 2),
    ("lower", 1, 1),
    ("upper", 1, 1),
    ("trim", 1, 1),
    ("startsWith", 2, 2),
    ("endsWith", 2, 2),
    ("str", 1, 1),
    ("num", 1, 1),
    ("round", 1, 1),
    ("floor", 1, 1),
    ("min", 2, 2),
    ("max", 2, 2),
    ("join", 2, 2),
    ("slice", 2, 3),
    ("bytes", 1, 1),
    ("plural", 3, 3),
    ("focus", 1, 1),
    ("scrollToEnd", 1, 1),
    ("copy", 1, 1),
    ("shell", 2, 2),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub enum Bin {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

/// Something a function asked for beyond its result.
#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    Call(String, Vec<Value>),
    Focus(String),
    ScrollToEnd(String),
    Copy(String),
    /// Something for the desktop itself, such as `shell("close", "launcher")`. Only its own apps are listened to.
    Shell(String, String),
}

#[derive(Default)]
struct Host {
    consts: Arc<Vec<Value>>,
    client: Vec<Value>,
    server: Vec<Value>,
    locals: Vec<Value>,
    table: Vec<Value>,
    pushed: Vec<i32>,
    changed: u64,
    effects: Vec<Effect>,
    work: usize,
}

type Res<T> = std::result::Result<T, Error>;

impl Host {
    fn add(&mut self, v: Value) -> Res<i32> {
        if self.table.len() >= MAX_VALUES {
            return Err(Error::new("too many values in one call"));
        }
        self.work += match &v {
            Value::Str(s) => s.len(),
            Value::List(l) => l.len(),
            _ => 0,
        };
        if self.work > MAX_WORK {
            return Err(Error::new("too much work in one call"));
        }
        self.table.push(v);
        Ok(self.table.len() as i32 - 1)
    }

    fn get(&self, h: i32) -> Value {
        self.table.get(h as usize).cloned().unwrap_or_default()
    }

    fn take(&mut self) -> Vec<Value> {
        std::mem::take(&mut self.pushed).into_iter().map(|h| self.get(h)).collect()
    }
}

/// Fixed places in the value table.
pub const NULL: i32 = 0;
pub const TRUE: i32 = 1;
pub const FALSE: i32 = 2;

pub struct Vm {
    store: Store<Host>,
    funcs: Vec<Func>,
    params: Vec<u8>,
}

impl Vm {
    pub fn new(p: &Program) -> Result<Self> {
        let mut cfg = Config::default();
        cfg.consume_fuel(true);
        let engine = Engine::new(&cfg);
        let module = Module::new(&engine, &p.wasm[..]).map_err(|e| anyhow!("bad module: {e}"))?;
        let host = Host {
            consts: Arc::new(p.consts.clone()),
            client: p.client_vars.iter().map(|(_, v)| v.clone()).collect(),
            server: vec![Value::Null; p.server_vars.len()],
            locals: vec![Value::Null; 64],
            ..Default::default()
        };
        let mut store = Store::new(&engine, host);
        store.set_fuel(FUEL).map_err(|e| anyhow!("{e}"))?;
        let linker = link(&engine).map_err(|e| anyhow!("{e}"))?;
        let inst = linker.instantiate_and_start(&mut store, &module).map_err(|e| anyhow!("bad module: {e}"))?;
        let funcs = (0..p.funcs.len())
            .map(|i| inst.get_func(&store, &format!("f{i}")).ok_or_else(|| anyhow!("function {i} is missing")))
            .collect::<Result<_>>()?;
        Ok(Self { store, funcs, params: p.funcs.iter().map(|f| f.params).collect() })
    }

    pub fn client(&self, var: usize) -> Value {
        self.store.data().client.get(var).cloned().unwrap_or_default()
    }

    pub fn set_client(&mut self, var: usize, v: Value) {
        if let Some(x) = self.store.data_mut().client.get_mut(var) {
            *x = v;
        }
    }

    pub fn server(&self, var: usize) -> Value {
        self.store.data().server.get(var).cloned().unwrap_or_default()
    }

    pub fn set_server(&mut self, var: usize, v: Value) {
        if let Some(x) = self.store.data_mut().server.get_mut(var) {
            *x = v;
        }
    }

    pub fn set_local(&mut self, slot: usize, v: Value) {
        if let Some(x) = self.store.data_mut().locals.get_mut(slot) {
            *x = v;
        }
    }

    /// Runs a function. Missing arguments are null.
    pub fn call(&mut self, f: FuncId, args: &[Value]) -> Result<Value> {
        let func = *self.funcs.get(f as usize).ok_or_else(|| anyhow!("no function {f}"))?;
        let host = self.store.data_mut();
        host.table.clear();
        host.pushed.clear();
        host.work = 0;
        host.table.extend([Value::Null, Value::Bool(true), Value::Bool(false)]);
        let n = self.params[f as usize] as usize;
        let vals: Vec<Val> = (0..n)
            .map(|i| {
                host.table.push(args.get(i).cloned().unwrap_or_default());
                Val::I32(host.table.len() as i32 - 1)
            })
            .collect();
        self.store.set_fuel(FUEL).map_err(|e| anyhow!("{e}"))?;
        let mut out = [Val::I32(0)];
        func.call(&mut self.store, &vals, &mut out).map_err(|e| anyhow!("{e}"))?;
        Ok(match out[0] {
            Val::I32(h) => self.store.data().get(h),
            _ => Value::Null,
        })
    }

    /// Client state changed since the last time, as a bit set.
    pub fn changed(&mut self) -> Deps {
        Deps { client: std::mem::take(&mut self.store.data_mut().changed), ..Default::default() }
    }

    pub fn effects(&mut self) -> Vec<Effect> {
        std::mem::take(&mut self.store.data_mut().effects)
    }
}

fn link(engine: &Engine) -> Res<Linker<Host>> {
    type C<'a> = Caller<'a, Host>;
    let mut l = <Linker<Host>>::new(engine);
    let m = "d";
    l.func_wrap(m, "const", |mut c: C, i: i32| {
        let v = c.data().consts.get(i as usize).cloned().unwrap_or_default();
        c.data_mut().add(v)
    })?;
    l.func_wrap(m, "client", |mut c: C, i: i32| {
        let v = c.data().client.get(i as usize).cloned().unwrap_or_default();
        c.data_mut().add(v)
    })?;
    l.func_wrap(m, "set", |mut c: C, i: i32, h: i32| {
        let h = c.data().get(h);
        let d = c.data_mut();
        if let Some(x) = d.client.get_mut(i as usize)
            && *x != h
        {
            *x = h;
            d.changed |= 1 << i;
        }
    })?;
    l.func_wrap(m, "server", |mut c: C, i: i32| {
        let v = c.data().server.get(i as usize).cloned().unwrap_or_default();
        c.data_mut().add(v)
    })?;
    l.func_wrap(m, "local", |mut c: C, i: i32| {
        let v = c.data().locals.get(i as usize).cloned().unwrap_or_default();
        c.data_mut().add(v)
    })?;
    l.func_wrap(m, "bin", |mut c: C, op: i32, a: i32, b: i32| {
        let v = bin(op, &c.data().get(a), &c.data().get(b))?;
        c.data_mut().add(v)
    })?;
    l.func_wrap(m, "un", |mut c: C, op: i32, a: i32| {
        let a = c.data().get(a);
        c.data_mut().add(if op == 0 { Value::Bool(!a.truthy()) } else { Value::Num(-a.num()) })
    })?;
    l.func_wrap(m, "truthy", |c: C, a: i32| c.data().get(a).truthy() as i32)?;
    l.func_wrap(m, "member", |mut c: C, a: i32, k: i32| {
        let d = c.data();
        let v = d.get(a).get(d.consts.get(k as usize).and_then(Value::as_str).unwrap_or_default());
        c.data_mut().add(v)
    })?;
    l.func_wrap(m, "index", |mut c: C, a: i32, i: i32| {
        let (a, i) = (c.data().get(a), c.data().get(i));
        c.data_mut().add(match &i {
            Value::Str(k) => a.get(k),
            Value::Num(n) if *n >= 0.0 => a.at(*n as usize),
            _ => Value::Null,
        })
    })?;
    l.func_wrap(m, "push", |mut c: C, h: i32| c.data_mut().pushed.push(h))?;
    l.func_wrap(m, "call", |mut c: C, name: i32| {
        let d = c.data_mut();
        let args = d.take();
        let name = d.consts.get(name as usize).map(Value::text).unwrap_or_default();
        if d.effects.len() < 1000 {
            d.effects.push(Effect::Call(name, args));
        }
    })?;
    l.func_wrap(m, "builtin", |mut c: C, id: i32| {
        let d = c.data_mut();
        let args = d.take();
        let v = builtin(id, &args, &mut d.effects)?;
        d.add(v)
    })?;
    l.func_wrap(m, "len", |c: C, a: i32| c.data().get(a).len() as i32)?;
    l.func_wrap(m, "at", |mut c: C, a: i32, i: i32| {
        let v = c.data().get(a).at(i as usize);
        c.data_mut().add(v)
    })?;
    l.func_wrap(m, "list", |mut c: C| {
        let d = c.data_mut();
        let v = d.take();
        d.add(Value::list(v))
    })?;
    l.func_wrap(m, "map", |mut c: C| {
        let d = c.data_mut();
        let v = d.take();
        d.add(Value::Map(Arc::new(v.chunks(2).map(|p| (p[0].text().into(), p[1].clone())).collect())))
    })?;
    Ok(l)
}

fn bin(op: i32, a: &Value, b: &Value) -> Res<Value> {
    let order = || match (a, b) {
        (Value::Str(a), Value::Str(b)) => a.partial_cmp(b),
        _ => a.num().partial_cmp(&b.num()),
    };
    Ok(match op {
        x if x == Bin::Add as i32 => match (a, b) {
            (Value::Str(_), _) | (_, Value::Str(_)) => {
                let s = a.text() + &b.text();
                if s.len() > MAX_LEN {
                    return Err(Error::new("text too long"));
                }
                s.into()
            }
            (Value::List(x), Value::List(y)) if x.len() + y.len() <= MAX_VALUES => Value::list(x.iter().chain(y.iter()).cloned()),
            _ => Value::Num(a.num() + b.num()),
        },
        x if x == Bin::Sub as i32 => Value::Num(a.num() - b.num()),
        x if x == Bin::Mul as i32 => Value::Num(a.num() * b.num()),
        x if x == Bin::Div as i32 => Value::Num(a.num() / b.num()),
        x if x == Bin::Rem as i32 => Value::Num(a.num() % b.num()),
        x if x == Bin::Eq as i32 => Value::Bool(a == b),
        x if x == Bin::Ne as i32 => Value::Bool(a != b),
        x if x == Bin::Lt as i32 => Value::Bool(order().is_some_and(|o| o.is_lt())),
        x if x == Bin::Le as i32 => Value::Bool(order().is_some_and(|o| o.is_le())),
        x if x == Bin::Gt as i32 => Value::Bool(order().is_some_and(|o| o.is_gt())),
        x if x == Bin::Ge as i32 => Value::Bool(order().is_some_and(|o| o.is_ge())),
        _ => return Err(Error::new("unknown operator")),
    })
}

fn builtin(id: i32, a: &[Value], effects: &mut Vec<Effect>) -> Res<Value> {
    let arg = |i: usize| a.get(i).cloned().unwrap_or_default();
    let text = |i: usize| arg(i).text();
    let name = BUILTINS.get(id as usize).map(|b| b.0).unwrap_or_default();
    Ok(match name {
        "contains" => match arg(0) {
            Value::List(l) => Value::Bool(l.contains(&arg(1))),
            v => Value::Bool(v.text().contains(&text(1))),
        },
        "lower" => text(0).to_lowercase().into(),
        "upper" => text(0).to_uppercase().into(),
        "trim" => text(0).trim().into(),
        "startsWith" => text(0).starts_with(&text(1)).into(),
        "endsWith" => text(0).ends_with(&text(1)).into(),
        "str" => text(0).into(),
        "num" => arg(0).num().into(),
        "round" => arg(0).num().round().into(),
        "floor" => arg(0).num().floor().into(),
        "min" => arg(0).num().min(arg(1).num()).into(),
        "max" => arg(0).num().max(arg(1).num()).into(),
        "join" => match arg(0) {
            Value::List(l) => {
                let s = l.iter().map(Value::text).collect::<Vec<_>>().join(&text(1));
                if s.len() > MAX_LEN {
                    return Err(Error::new("text too long"));
                }
                s.into()
            }
            v => v,
        },
        "slice" => {
            let n = arg(0).len() as f64;
            let place = |v: Value, or: f64| match v {
                Value::Null => or,
                v if v.num() < 0.0 => (n + v.num()).max(0.0),
                v => v.num().min(n),
            } as usize;
            let (from, to) = (place(arg(1), 0.0), place(arg(2), n));
            match arg(0) {
                Value::List(l) => Value::list(l.iter().take(to).skip(from).cloned()),
                v => v.text().chars().take(to).skip(from).collect::<String>().into(),
            }
        }
        "bytes" => bytes(arg(0).num()).into(),
        "plural" => format!("{} {}", text(0), if arg(0).num() == 1.0 { text(1) } else { text(2) }).into(),
        "focus" | "scrollToEnd" | "copy" | "shell" => {
            if effects.len() < 1000 {
                effects.push(match name {
                    "focus" => Effect::Focus(text(0)),
                    "copy" => Effect::Copy(text(0)),
                    "shell" => Effect::Shell(text(0), text(1)),
                    _ => Effect::ScrollToEnd(text(0)),
                });
            }
            Value::Null
        }
        _ => return Err(Error::new("unknown function")),
    })
}

/// A size as people read it.
pub fn bytes(n: f64) -> String {
    let (mut n, mut unit) = (n, 0);
    while n >= 1000.0 && unit < 4 {
        n /= 1000.0;
        unit += 1;
    }
    let digits = if unit == 0 || n >= 100.0 { 0 } else { 1 };
    format!("{n:.digits$} {}", ["B", "kB", "MB", "GB", "TB"][unit])
}
