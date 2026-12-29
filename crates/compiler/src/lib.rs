//! Compiles `.dmfl` files. The result is a [`Program`], which every client gets once, and a [`Tpl`] that stays on the
//! server. Each `{...}` becomes a WebAssembly function with a list of what it reads, so a change is traced straight to
//! the places it shows. Nothing compares trees at run time.

mod markup;
mod script;
mod style;

use std::{collections::HashMap, fmt, rc::Rc};

use dmfl_scene::{
    Deps, Func, FuncId, Kind, Program, Value, WindowSpec,
    vm::{self, BUILTINS, Bin},
};
use markup::{Attr, Each, Markup, Part};
use script::{Error, Expr, Item, Parser, Res, Side, Stmt, err};
use wasm_encoder as we;
use we::Instruction as I;

/// A part of the interface, with everything the server works out.
#[derive(Clone, Debug)]
pub enum Tpl {
    Element {
        kind: Kind,
        tag: String,
        props: Vec<(String, Value)>,
        /// Worked out on the server.
        server: Vec<(String, FuncId)>,
        /// Worked out on each client.
        binds: Vec<(String, FuncId)>,
        on: Vec<(String, FuncId)>,
        children: Vec<Tpl>,
        deps: Deps,
    },
    If {
        arms: Vec<(Option<FuncId>, Vec<Tpl>)>,
        deps: Deps,
    },
    Each {
        list: FuncId,
        item: u8,
        index: Option<u8>,
        key: Option<FuncId>,
        row: Option<f32>,
        body: Vec<Tpl>,
        deps: Deps,
    },
}

impl Tpl {
    /// What the server needs for this part and everything below.
    pub fn deps(&self) -> &Deps {
        match self {
            Tpl::Element { deps, .. } | Tpl::If { deps, .. } | Tpl::Each { deps, .. } => deps,
        }
    }
}

#[derive(Clone, Debug)]
pub struct App {
    pub program: Program,
    pub root: Tpl,
    pub server_init: Vec<Value>,
    /// Server state that starts from a source such as `watch("/path")`: variable, source, arguments.
    pub sources: Vec<(usize, String, Vec<Value>)>,
    pub server_fns: Vec<(String, usize)>,
    /// Loop variables and server state that functions on the client read.
    pub client_reads: Deps,
    pub warnings: Vec<Message>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Message {
    pub file: String,
    pub line: usize,
    pub column: usize,
    pub text: String,
}

impl fmt::Display for Message {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}:{}: {}", self.file, self.line, self.column, self.text)
    }
}

impl std::error::Error for Message {}

fn message(file: &str, src: &str, e: &Error) -> Message {
    let before = src.get(..e.at.min(src.len())).unwrap_or(src);
    let line = before.matches('\n').count() + 1;
    let column = before.chars().rev().take_while(|c| *c != '\n').count() + 1;
    Message { file: file.into(), line, column, text: e.msg.clone() }
}

/// What every app starts from: colours, spacing and the look of plain elements.
pub const THEME: &str = include_str!("../std/theme.css");

fn std_component(path: &str) -> Option<&'static str> {
    Some(match path {
        "std/row" => include_str!("../std/row.dmfl"),
        "std/icon" => include_str!("../std/icon.dmfl"),
        "std/empty" => include_str!("../std/empty.dmfl"),
        _ => return None,
    })
}

/// Compiles an app. `load` finds the components it imports.
pub fn compile(file: &str, src: &str, load: &dyn Fn(&str) -> Option<String>) -> Result<App, Message> {
    let mut c = Compiler { load, ..Compiler::new() };
    c.style("theme.css", THEME, 0, None).map_err(|e| message("std/theme.css", THEME, &e))?;
    c.app(file, src).map_err(|e| match c.inside.last() {
        Some((f, s)) => message(f, s, &e),
        None => message(file, src, &e),
    })
}

#[derive(Default)]
struct Scope {
    names: HashMap<String, Bind>,
    parent: Option<Rc<Scope>>,
    /// Inside a component, only its own props can be seen.
    sealed: bool,
    slot: Option<(Rc<Vec<Markup>>, Rc<Scope>, String)>,
    /// Class that ties a component's styles to its elements.
    mark: String,
}

#[derive(Clone)]
enum Bind {
    Slot(u8),
    Prop(Expr, Rc<Scope>),
}

enum Found {
    Bind(Bind),
    Global,
    Nothing,
}

impl Scope {
    fn find(&self, name: &str) -> Found {
        if let Some(b) = self.names.get(name) {
            return Found::Bind(b.clone());
        }
        match &self.parent {
            Some(p) => p.find(name),
            None if self.sealed => Found::Nothing,
            None => Found::Global,
        }
    }

    fn slot(&self) -> Option<&(Rc<Vec<Markup>>, Rc<Scope>, String)> {
        self.slot.as_ref().or_else(|| self.parent.as_ref()?.slot())
    }

    fn mark(&self) -> &str {
        match &self.parent {
            _ if !self.mark.is_empty() => &self.mark,
            Some(p) => p.mark(),
            None => "",
        }
    }
}

struct Built {
    info: Func,
    code: Vec<I<'static>>,
    locals: u32,
    calls_server: bool,
}

/// A function being written.
struct Writer {
    code: Vec<I<'static>>,
    params: u32,
    locals: u32,
    vars: Vec<(String, u32)>,
    deps: Deps,
    calls_server: bool,
}

impl Writer {
    fn new(params: &[String]) -> Self {
        let vars = params.iter().enumerate().map(|(i, p)| (p.clone(), i as u32)).collect();
        Self { code: vec![], params: params.len() as u32, locals: 0, vars, deps: Deps::default(), calls_server: false }
    }

    fn local(&mut self) -> u32 {
        self.locals += 1;
        self.params + self.locals - 1
    }

    fn import(&mut self, name: &str) {
        let i = vm::IMPORTS.iter().position(|x| x.0 == name).expect("known import");
        self.code.push(I::Call(i as u32));
    }

    fn num(&mut self, n: i32) {
        self.code.push(I::I32Const(n));
    }
}

type Shows = Vec<(Expr, bool, Rc<Scope>)>;

struct Compiler<'a> {
    load: &'a dyn Fn(&str) -> Option<String>,
    consts: Vec<Value>,
    client: Vec<(String, Value)>,
    server: Vec<String>,
    client_fns: HashMap<String, (FuncId, usize)>,
    server_fns: Vec<(String, usize)>,
    built: Vec<Built>,
    slots: u8,
    vars: HashMap<String, String>,
    rules: Vec<dmfl_scene::css::Rule>,
    /// Components by the name they were imported as, in each file.
    imports: HashMap<(String, String), String>,
    styled: Vec<String>,
    reads: Deps,
    warnings: Vec<(String, Error)>,
    /// Files being worked on, for messages.
    inside: Vec<(String, String)>,
}

impl Compiler<'_> {
    fn new() -> Self {
        Self {
            load: &|_| None,
            consts: vec![],
            client: vec![],
            server: vec![],
            client_fns: HashMap::new(),
            server_fns: vec![],
            built: vec![],
            slots: 0,
            vars: HashMap::new(),
            rules: vec![],
            imports: HashMap::new(),
            styled: vec![],
            reads: Deps::default(),
            warnings: vec![],
            inside: vec![],
        }
    }

    fn style(&mut self, _file: &str, css: &str, base: usize, mark: Option<&str>) -> Res<()> {
        self.rules.extend(style::parse(css, base, &mut self.vars, mark)?);
        Ok(())
    }

    fn app(&mut self, file: &str, src: &str) -> Res<App> {
        self.inside.push((file.into(), src.into()));
        let f = markup::parse(src)?;
        self.style(file, &f.style.0, f.style.1, None)?;
        let (mut fns, mut init, mut sources) = (vec![], vec![], vec![]);
        for item in Parser::new(&f.script.0, f.script.1)?.items()? {
            match item {
                Item::Import(n, p, _) => drop(self.imports.insert((file.into(), n), p)),
                Item::Prop(..) => return err(f.script.1, "an app has no props; only components do"),
                Item::Let(side, n, e, at) => {
                    if self.client.iter().any(|x| x.0 == n) || self.server.contains(&n) {
                        return err(at, format!("`{n}` exists already"));
                    }
                    if self.client.len() == 64 || self.server.len() == 64 {
                        return err(at, "an app can have at most 64 variables on each side");
                    }
                    match (side, e) {
                        (Side::Client, e) => self.client.push((n, constant(&e, at)?)),
                        (Side::Server, Expr::Call(s, a, _)) => {
                            sources.push((self.server.len(), s, a.iter().map(|a| constant(a, at)).collect::<Res<_>>()?));
                            self.server.push(n);
                            init.push(Value::Null);
                        }
                        (Side::Server, e) => {
                            self.server.push(n);
                            init.push(constant(&e, at)?);
                        }
                    }
                }
                Item::ServerFn(n, p, _) => self.server_fns.push((n, p)),
                Item::ClientFn(n, p, body, at) => {
                    if BUILTINS.iter().any(|b| b.0 == n) {
                        return err(at, format!("`{n}` is part of the language; choose another name"));
                    }
                    self.client_fns.insert(n.clone(), (fns.len() as FuncId, p.len()));
                    fns.push((n, p, body));
                }
            }
        }
        // The functions people wrote come first, so calls between them have fixed numbers.
        let top = Rc::new(Scope::default());
        for (n, p, body) in fns {
            let mut w = Writer::new(&p);
            self.stmts(&mut w, &top, &body)?;
            self.finish(w, n);
        }
        self.settle();

        let mut roots = f.body.iter().filter(|m| !matches!(m, Markup::Text(_)));
        let (Some(root @ Markup::Element { tag, attrs, .. }), None) = (roots.next(), roots.next()) else {
            return err(0, "an app is one <window> with everything inside");
        };
        if tag != "window" {
            return err(0, "an app is one <window> with everything inside");
        }
        let mut window = WindowSpec::default();
        for a in attrs {
            match (a.name.as_str(), &a.value[..]) {
                ("title", [Part::Text(t)]) => window.title = t.clone(),
                ("width", [Part::Expr(Expr::Num(n))]) => window.width = *n as f32,
                ("height", [Part::Expr(Expr::Num(n))]) => window.height = *n as f32,
                _ => {}
            }
        }
        let mut out = vec![];
        self.nodes(std::slice::from_ref(root), &top, &vec![], &mut out)?;
        let root = out.pop().expect("one element");
        let wasm = self.module();
        let warnings = std::mem::take(&mut self.warnings);
        Ok(App {
            program: Program {
                name: file.rsplit('/').next().unwrap_or(file).trim_end_matches(".dmfl").into(),
                window,
                rules: std::mem::take(&mut self.rules),
                wasm,
                consts: std::mem::take(&mut self.consts),
                client_vars: std::mem::take(&mut self.client),
                server_vars: std::mem::take(&mut self.server),
                funcs: self.built.iter().map(|b| b.info.clone()).collect(),
            },
            root,
            server_init: init,
            sources,
            server_fns: std::mem::take(&mut self.server_fns),
            client_reads: self.reads,
            warnings: warnings.iter().map(|(f, e)| message(f, if f == file { src } else { "" }, e)).collect(),
        })
    }

    // ---- Markup ------------------------------------------------------------------------------------------------------

    fn nodes(&mut self, list: &[Markup], scope: &Rc<Scope>, show: &Shows, out: &mut Vec<Tpl>) -> Res<()> {
        for m in list {
            match m {
                Markup::Text(parts) => {
                    let mut t = Attrs::default();
                    self.attr(&mut t, "text", &concat(parts), scope)?;
                    self.show(&mut t, show)?;
                    out.push(t.element(Kind::Text, "text", vec![]));
                }
                Markup::Element { tag, attrs, children, at } => self.element(tag, attrs, children, *at, scope, show, out)?,
                Markup::If(arms) => self.cond(arms, scope, show, out)?,
                Markup::Each(e) => out.push(self.each(e, scope, show)?),
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn element(&mut self, tag: &str, attrs: &[Attr], children: &[Markup], at: usize, scope: &Rc<Scope>, show: &Shows, out: &mut Vec<Tpl>) -> Res<()> {
        if tag == "slot" {
            if let Some((kids, outer, file)) = scope.slot().cloned() {
                self.inside.push((file, String::new()));
                self.nodes(&kids, &outer, show, out)?;
                self.inside.pop();
            }
            return Ok(());
        }
        if tag.starts_with(|c: char| c.is_ascii_uppercase()) {
            return self.component(tag, attrs, children, at, scope, show, out);
        }
        let kind = match tag {
            "button" => Kind::Button,
            "input" => Kind::Input,
            "textarea" => Kind::TextArea,
            "img" => Kind::Image,
            "script" | "style" | "iframe" | "video" | "table" | "a" => return err(at, format!("<{tag}> is not supported")),
            _ => Kind::Box,
        };
        let mut a = Attrs::default();
        let mut class = vec![];
        if !scope.mark().is_empty() {
            class.push(Part::Text(format!("{} ", scope.mark())));
        }
        for x in attrs {
            let value = concat(&x.value);
            let known = |list: &[&str]| list.contains(&x.name.as_str());
            if x.name == "class" {
                class.extend(x.value.iter().cloned());
            } else if let Some(c) = x.name.strip_prefix("class:") {
                let on = Expr::Str(format!(" {c}"));
                class.push(Part::Expr(Expr::Cond(Rc::new(value), Rc::new(on), Rc::new(Expr::Str(String::new())))));
            } else if let Some(p) = x.name.strip_prefix("style:") {
                if let Expr::Str(v) = &value {
                    dmfl_scene::css::declaration(p, v).map_err(|msg| Error { at: x.at, msg })?;
                }
                self.attr(&mut a, &x.name, &value, scope)?;
            } else if let Some(p) = x.name.strip_prefix("bind:") {
                let Expr::Name(n, _) = &value else { return err(x.at, "bind needs the name of a client variable") };
                if !matches!(scope.find(n), Found::Global) || !self.client.iter().any(|c| c.0 == *n) {
                    return err(x.at, format!("`{n}` is not a client variable, so it can't be bound"));
                }
                if p != "value" {
                    return err(x.at, "only bind:value is supported");
                }
                self.attr(&mut a, "value", &value, scope)?;
                let set = Stmt::Set(n.clone(), Expr::Member(Rc::new(Expr::Name("$e".into(), x.at)), "value".into()), x.at);
                self.handler(&mut a, "bind", &Expr::Arrow(vec!["$e".into()], Rc::new(vec![set])), x.at, scope)?;
            } else if let Some(ev) = x.name.strip_prefix("on") {
                const EVENTS: &[&str] = &["click", "dblclick", "context", "key", "input", "submit", "hover", "leave", "scroll", "drag", "press", "show"];
                if !EVENTS.contains(&ev) {
                    return err(x.at, format!("`{}` is not an event; there are {}", x.name, EVENTS.iter().map(|e| format!("on{e}")).collect::<Vec<_>>().join(", ")));
                }
                self.handler(&mut a, ev, &value, x.at, scope)?;
            } else if known(&["id", "label", "role", "disabled", "placeholder", "value", "src", "doc", "autofocus", "title", "width", "height", "password", "tip"]) {
                self.attr(&mut a, &x.name, &value, scope)?;
            } else {
                return err(x.at, format!("<{tag}> has no attribute `{}`", x.name));
            }
        }
        if !class.is_empty() {
            self.attr(&mut a, "class", &concat(&class), scope)?;
        }
        self.show(&mut a, show)?;
        if kind == Kind::Image && !attrs.iter().any(|a| a.name == "label") {
            self.warn(at, "this image has no `label`, so people who can't see it won't know what it is");
        }
        let mut kids = vec![];
        self.nodes(children, scope, &vec![], &mut kids)?;
        if matches!(kind, Kind::Input | Kind::TextArea | Kind::Image) && !kids.is_empty() {
            return err(at, format!("<{tag}> can't contain anything"));
        }
        out.push(a.element(kind, tag, kids));
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn component(&mut self, name: &str, attrs: &[Attr], children: &[Markup], at: usize, scope: &Rc<Scope>, show: &Shows, out: &mut Vec<Tpl>) -> Res<()> {
        let here = self.inside.last().map(|f| f.0.clone()).unwrap_or_default();
        let Some(path) = self.imports.get(&(here.clone(), name.to_string())).cloned() else {
            return err(at, format!("<{name}> is not imported"));
        };
        if self.inside.iter().filter(|f| f.0 == path).count() > 0 {
            return err(at, format!("<{name}> contains itself"));
        }
        let Some(src) = std_component(&path).map(Into::into).or_else(|| (self.load)(&path)) else {
            return err(at, format!("there is no component at `{path}`"));
        };
        let mark = format!("_{}", path.trim_end_matches(".dmfl").replace(['/', '.'], "-"));
        self.inside.push((path.clone(), src.clone()));
        let f = markup::parse(&src)?;
        if !self.styled.contains(&path) {
            self.styled.push(path.clone());
            self.style(&path, &f.style.0, f.style.1, Some(&mark))?;
        }
        let mut names = HashMap::new();
        for item in Parser::new(&f.script.0, f.script.1)?.items()? {
            match item {
                Item::Import(n, p, _) => drop(self.imports.insert((path.clone(), n), p)),
                Item::Prop(n, e) => drop(names.insert(n, Bind::Prop(e, Rc::new(Scope { sealed: true, ..Default::default() })))),
                Item::Let(_, n, _, at) => return err(at, format!("components have no state yet; pass `{n}` as a prop")),
                Item::ClientFn(_, _, _, at) | Item::ServerFn(_, _, at) => return err(at, "components have no functions yet; pass a handler as a prop"),
            }
        }
        for a in attrs {
            if !names.contains_key(&a.name) {
                self.inside.pop();
                return err(a.at, format!("<{name}> has no prop `{}`", a.name));
            }
            names.insert(a.name.clone(), Bind::Prop(concat(&a.value), scope.clone()));
        }
        let slot = Some((Rc::new(children.to_vec()), scope.clone(), here));
        let inner = Rc::new(Scope { names, parent: None, sealed: true, slot, mark });
        self.nodes(&f.body, &inner, show, out)?;
        self.inside.pop();
        Ok(())
    }

    fn cond(&mut self, arms: &[(Option<Expr>, Vec<Markup>)], scope: &Rc<Scope>, show: &Shows, out: &mut Vec<Tpl>) -> Res<()> {
        let mut on_client = false;
        for (c, _) in arms {
            if let Some(c) = c {
                on_client |= self.probe(c, scope)?.client != 0;
            }
        }
        if on_client {
            // Every arm is sent, and the client shows the right one at once.
            let mut before: Shows = show.clone();
            for (c, kids) in arms {
                let mut s = before.clone();
                if let Some(c) = c {
                    s.push((c.clone(), true, scope.clone()));
                    before.push((c.clone(), false, scope.clone()));
                }
                self.nodes(kids, scope, &s, out)?;
            }
            return Ok(());
        }
        let (mut list, mut deps) = (vec![], Deps::default());
        for (c, kids) in arms {
            let c = match c {
                Some(c) => {
                    let f = self.func(c, scope)?;
                    deps.join(&self.built[f as usize].info.deps);
                    Some(f)
                }
                None => None,
            };
            let mut t = vec![];
            self.nodes(kids, scope, show, &mut t)?;
            t.iter().for_each(|t| deps.join(t.deps()));
            list.push((c, t));
        }
        out.push(Tpl::If { arms: list, deps });
        Ok(())
    }

    fn each(&mut self, e: &Each, scope: &Rc<Scope>, show: &Shows) -> Res<Tpl> {
        let list = self.func(&e.list, scope)?;
        if self.built[list as usize].info.deps.client != 0 {
            return err(e.at, "this list depends on client state, but the server builds lists. Use {#if} inside {#each} to hide items");
        }
        let mut names = HashMap::new();
        let mut slot = |n: &String| {
            self.slots += 1;
            names.insert(n.clone(), Bind::Slot(self.slots - 1));
            self.slots - 1
        };
        let item = slot(&e.item);
        let index = e.index.as_ref().map(&mut slot);
        if self.slots >= 64 {
            return err(e.at, "an app can have at most 64 loop variables");
        }
        let scope = Rc::new(Scope { names, parent: Some(scope.clone()), ..Default::default() });
        let key = e.key.as_ref().map(|k| self.func(k, &scope)).transpose()?;
        if e.row.is_some() && key.is_none() {
            return err(e.at, "a virtual list needs a key: {#each list as item (item.id) virtual 28}");
        }
        let mut body = vec![];
        self.nodes(&e.body, &scope, show, &mut body)?;
        if e.row.is_some() && !matches!(body[..], [Tpl::Element { .. }]) {
            return err(e.at, "a row of a virtual list must be exactly one element");
        }
        let mut deps = self.built[list as usize].info.deps;
        body.iter().for_each(|t| deps.join(t.deps()));
        Ok(Tpl::Each { list, item, index, key, row: e.row, body, deps })
    }

    fn show(&mut self, a: &mut Attrs, show: &Shows) -> Res<()> {
        if show.is_empty() {
            return Ok(());
        }
        let mut w = Writer::new(&[]);
        for (i, (e, want, scope)) in show.iter().enumerate() {
            self.expr(&mut w, scope, false, e)?;
            w.import("truthy");
            if !want {
                w.code.push(I::I32Eqz);
            }
            if i > 0 {
                w.code.push(I::I32And);
            }
        }
        w.code.push(I::If(we::BlockType::Result(we::ValType::I32)));
        w.num(vm::TRUE);
        w.code.push(I::Else);
        w.num(vm::FALSE);
        w.code.push(I::End);
        let f = self.finish(w, "show".into());
        self.client_reads(f);
        a.binds.push(("show".into(), f));
        Ok(())
    }

    fn attr(&mut self, a: &mut Attrs, name: &str, e: &Expr, scope: &Rc<Scope>) -> Res<()> {
        if let Ok(v) = constant(e, 0) {
            a.props.push((name.into(), v));
            return Ok(());
        }
        let f = self.func(e, scope)?;
        let deps = self.built[f as usize].info.deps;
        if deps.client != 0 {
            self.client_reads(f);
            a.binds.push((name.into(), f));
        } else {
            a.deps.join(&deps);
            a.server.push((name.into(), f));
        }
        Ok(())
    }

    fn handler(&mut self, a: &mut Attrs, event: &str, e: &Expr, at: usize, scope: &Rc<Scope>) -> Res<()> {
        let f = match e {
            Expr::Null => return Ok(()),
            Expr::Arrow(p, body) => {
                if p.len() > 1 {
                    return err(at, "a handler gets one value, the event");
                }
                let mut w = Writer::new(p);
                self.stmts(&mut w, scope, body)?;
                self.finish(w, format!("on{event}"))
            }
            Expr::Name(n, at) => match scope.find(n) {
                Found::Bind(Bind::Prop(e, s)) => return self.handler(a, event, &e, *at, &s),
                Found::Global if self.client_fns.contains_key(n) || self.server_fns.iter().any(|f| f.0 == *n) => {
                    let args = match self.client_fns.get(n) {
                        Some((_, 1)) => vec![Expr::Name("$e".into(), *at)],
                        _ => vec![],
                    };
                    let call = Stmt::Expr(Expr::Call(n.clone(), args, *at));
                    return self.handler(a, event, &Expr::Arrow(vec!["$e".into()], Rc::new(vec![call])), *at, scope);
                }
                _ => return err(*at, format!("`{n}` is not a function")),
            },
            _ => return err(at, "write a handler as `() => ...`"),
        };
        if self.built[f as usize].calls_server && ["hover", "leave", "scroll", "drag", "input"].contains(&event) {
            self.warn(at, &format!("on{event} calls the server, so what it changes shows only after a round trip"));
        }
        self.client_reads(f);
        a.on.push((event.into(), f));
        Ok(())
    }

    fn warn(&mut self, at: usize, msg: &str) {
        let file = self.inside.last().map(|f| f.0.clone()).unwrap_or_default();
        self.warnings.push((file, Error { at, msg: msg.into() }));
    }

    fn client_reads(&mut self, f: FuncId) {
        let d = self.built[f as usize].info.deps;
        self.reads.join(&Deps { client: 0, ..d });
    }

    // ---- Code --------------------------------------------------------------------------------------------------------

    fn func(&mut self, e: &Expr, scope: &Rc<Scope>) -> Res<FuncId> {
        let mut w = Writer::new(&[]);
        self.expr(&mut w, scope, false, e)?;
        Ok(self.finish(w, String::new()))
    }

    /// What an expression reads, without keeping its code.
    fn probe(&mut self, e: &Expr, scope: &Rc<Scope>) -> Res<Deps> {
        let mut w = Writer::new(&[]);
        self.expr(&mut w, scope, false, e)?;
        Ok(w.deps)
    }

    fn finish(&mut self, mut w: Writer, name: String) -> FuncId {
        w.code.push(I::End);
        self.built.push(Built {
            info: Func { name, params: w.params as u8, deps: w.deps },
            code: w.code,
            locals: w.locals,
            calls_server: w.calls_server,
        });
        self.built.len() as FuncId - 1
    }

    /// Passes on what functions read to those that call them.
    fn settle(&mut self) {
        let base = vm::IMPORTS.len() as u32;
        loop {
            let mut changed = false;
            for i in 0..self.built.len() {
                let (mut d, mut s) = (self.built[i].info.deps, self.built[i].calls_server);
                for c in &self.built[i].code {
                    if let I::Call(f) = c
                        && *f >= base
                    {
                        let o = &self.built[(f - base) as usize];
                        d.join(&o.info.deps);
                        s |= o.calls_server;
                    }
                }
                if d != self.built[i].info.deps || s != self.built[i].calls_server {
                    (self.built[i].info.deps, self.built[i].calls_server) = (d, s);
                    changed = true;
                }
            }
            if !changed {
                return;
            }
        }
    }

    fn constant(&mut self, v: Value) -> i32 {
        let i = self.consts.iter().position(|c| *c == v).unwrap_or_else(|| {
            self.consts.push(v);
            self.consts.len() - 1
        });
        i as i32
    }

    /// Statements, and a null result in case none of them returns.
    fn stmts(&mut self, w: &mut Writer, scope: &Rc<Scope>, list: &[Stmt]) -> Res<()> {
        self.run(w, scope, list)?;
        w.num(vm::NULL);
        Ok(())
    }

    fn run(&mut self, w: &mut Writer, scope: &Rc<Scope>, list: &[Stmt]) -> Res<()> {
        let outer = w.vars.len();
        for s in list {
            match s {
                Stmt::Let(n, e) => {
                    self.expr(w, scope, true, e)?;
                    let l = w.local();
                    w.vars.push((n.clone(), l));
                    w.code.push(I::LocalSet(l));
                }
                Stmt::Set(n, e, at) => {
                    if let Some((_, l)) = w.vars.iter().rev().find(|v| v.0 == *n).cloned() {
                        self.expr(w, scope, true, e)?;
                        w.code.push(I::LocalSet(l));
                        continue;
                    }
                    let i = match scope.find(n) {
                        Found::Global => self.client.iter().position(|c| c.0 == *n),
                        _ => return err(*at, format!("`{n}` can't be set here")),
                    };
                    let Some(i) = i else {
                        return if self.server.contains(n) {
                            err(*at, format!("`{n}` lives on the server; change it in a `server fn`"))
                        } else {
                            err(*at, format!("there is no variable `{n}`"))
                        };
                    };
                    w.num(i as i32);
                    self.expr(w, scope, true, e)?;
                    w.import("set");
                }
                Stmt::If(c, a, b) => {
                    self.expr(w, scope, true, c)?;
                    w.import("truthy");
                    w.code.push(I::If(we::BlockType::Empty));
                    self.run(w, scope, a)?;
                    w.code.push(I::Else);
                    self.run(w, scope, b)?;
                    w.code.push(I::End);
                }
                Stmt::For(n, l, body) => {
                    let (list, i, item) = (w.local(), w.local(), w.local());
                    self.expr(w, scope, true, l)?;
                    w.code.push(I::LocalSet(list));
                    w.num(0);
                    w.code.extend([I::LocalSet(i), I::Block(we::BlockType::Empty), I::Loop(we::BlockType::Empty), I::LocalGet(i), I::LocalGet(list)]);
                    w.import("len");
                    w.code.extend([I::I32GeS, I::BrIf(1), I::LocalGet(list), I::LocalGet(i)]);
                    w.import("at");
                    w.code.push(I::LocalSet(item));
                    w.vars.push((n.clone(), item));
                    self.run(w, scope, body)?;
                    w.vars.pop();
                    w.code.extend([I::LocalGet(i), I::I32Const(1), I::I32Add, I::LocalSet(i), I::Br(0), I::End, I::End]);
                }
                Stmt::Return(e) => {
                    match e {
                        Some(e) => self.expr(w, scope, true, e)?,
                        None => w.num(vm::NULL),
                    }
                    w.code.push(I::Return);
                }
                Stmt::Expr(e) => {
                    self.expr(w, scope, true, e)?;
                    w.code.push(I::Drop);
                }
            }
        }
        w.vars.truncate(outer);
        Ok(())
    }

    /// Leaves the value on the stack. `own` tells whether the function's own variables can be seen from here.
    fn expr(&mut self, w: &mut Writer, scope: &Rc<Scope>, own: bool, e: &Expr) -> Res<()> {
        match e {
            Expr::Null => w.num(vm::NULL),
            Expr::Bool(b) => w.num(if *b { vm::TRUE } else { vm::FALSE }),
            Expr::Num(n) => {
                let c = self.constant(Value::Num(*n));
                w.num(c);
                w.import("const");
            }
            Expr::Str(s) => {
                let c = self.constant(s.as_str().into());
                w.num(c);
                w.import("const");
            }
            Expr::Name(n, at) => {
                if own && let Some((_, l)) = w.vars.iter().rev().find(|v| v.0 == *n) {
                    let l = *l;
                    w.code.push(I::LocalGet(l));
                    return Ok(());
                }
                match scope.find(n) {
                    Found::Bind(Bind::Slot(s)) => {
                        w.deps.locals |= 1 << s;
                        w.num(s as i32);
                        w.import("local");
                    }
                    Found::Bind(Bind::Prop(e, s)) => return self.expr(w, &s, false, &e),
                    Found::Global => {
                        if let Some(i) = self.client.iter().position(|c| c.0 == *n) {
                            w.deps.client |= 1 << i;
                            w.num(i as i32);
                            w.import("client");
                        } else if let Some(i) = self.server.iter().position(|c| c == n) {
                            w.deps.server |= 1 << i;
                            w.num(i as i32);
                            w.import("server");
                        } else {
                            return err(*at, format!("there is no variable `{n}`"));
                        }
                    }
                    Found::Nothing => return err(*at, format!("this component has no prop `{n}`")),
                }
            }
            Expr::Member(a, k) => {
                self.expr(w, scope, own, a)?;
                let c = self.constant(k.as_str().into());
                w.num(c);
                w.import("member");
            }
            Expr::Index(a, i) => {
                self.expr(w, scope, own, a)?;
                self.expr(w, scope, own, i)?;
                w.import("index");
            }
            Expr::Bin(op, a, b) => {
                w.num(*op as i32);
                self.expr(w, scope, own, a)?;
                self.expr(w, scope, own, b)?;
                w.import("bin");
            }
            Expr::Not(a) | Expr::Neg(a) => {
                w.num(matches!(e, Expr::Neg(_)) as i32);
                self.expr(w, scope, own, a)?;
                w.import("un");
            }
            Expr::And(a, b) | Expr::Or(a, b) => {
                let t = w.local();
                self.expr(w, scope, own, a)?;
                w.code.push(I::LocalTee(t));
                w.import("truthy");
                if matches!(e, Expr::Or(..)) {
                    w.code.push(I::I32Eqz);
                }
                w.code.push(I::If(we::BlockType::Result(we::ValType::I32)));
                self.expr(w, scope, own, b)?;
                w.code.extend([I::Else, I::LocalGet(t), I::End]);
            }
            Expr::Cond(c, a, b) => {
                self.expr(w, scope, own, c)?;
                w.import("truthy");
                w.code.push(I::If(we::BlockType::Result(we::ValType::I32)));
                self.expr(w, scope, own, a)?;
                w.code.push(I::Else);
                self.expr(w, scope, own, b)?;
                w.code.push(I::End);
            }
            Expr::List(l) => {
                self.push(w, scope, own, l)?;
                w.import("list");
            }
            Expr::Map(m) => {
                let flat: Vec<Expr> = m.iter().flat_map(|(k, v)| [Expr::Str(k.clone()), v.clone()]).collect();
                self.push(w, scope, own, &flat)?;
                w.import("map");
            }
            Expr::Call(n, args, at) => return self.call(w, scope, own, n, args, *at),
            Expr::Arrow(..) => return err(0, "a function can only be used as a handler"),
        }
        Ok(())
    }

    /// Works out all values first, as they may push some of their own.
    fn push(&mut self, w: &mut Writer, scope: &Rc<Scope>, own: bool, list: &[Expr]) -> Res<()> {
        let mut at = vec![];
        for e in list {
            self.expr(w, scope, own, e)?;
            let l = w.local();
            w.code.push(I::LocalSet(l));
            at.push(l);
        }
        for l in at {
            w.code.push(I::LocalGet(l));
            w.import("push");
        }
        Ok(())
    }

    fn call(&mut self, w: &mut Writer, scope: &Rc<Scope>, own: bool, n: &str, args: &[Expr], at: usize) -> Res<()> {
        if let Found::Bind(Bind::Prop(e, s)) = scope.find(n) {
            // A handler passed to a component, called with values from inside it.
            return match &e {
                Expr::Null => {
                    w.num(vm::NULL);
                    Ok(())
                }
                Expr::Arrow(p, body) => {
                    let mut vars = vec![];
                    for (i, p) in p.iter().enumerate() {
                        self.expr(w, scope, own, args.get(i).unwrap_or(&Expr::Null))?;
                        let l = w.local();
                        w.code.push(I::LocalSet(l));
                        vars.push((p.clone(), l));
                    }
                    let outer = std::mem::replace(&mut w.vars, vars);
                    let r = self.run(w, &s, body);
                    w.vars = outer;
                    w.num(vm::NULL);
                    r
                }
                Expr::Name(inner, at) => self.call(w, &s, own, inner, args, *at),
                _ => err(at, format!("`{n}` is not a function")),
            };
        }
        let count = |least: usize, most: usize| {
            if (least..=most).contains(&args.len()) {
                return Ok(());
            }
            let want = if least == most { least.to_string() } else { format!("{least} to {most}") };
            err(at, format!("`{n}` takes {want} values, not {}", args.len()))
        };
        if let Some((f, params)) = self.client_fns.get(n).copied() {
            count(params, params)?;
            for a in args {
                self.expr(w, scope, own, a)?;
            }
            w.code.push(I::Call(vm::IMPORTS.len() as u32 + f as u32));
            if let Some(b) = self.built.get(f as usize) {
                w.deps.join(&b.info.deps);
                w.calls_server |= b.calls_server;
            }
        } else if let Some((_, params)) = self.server_fns.iter().find(|f| f.0 == n).cloned() {
            count(params, params)?;
            self.push(w, scope, own, args)?;
            let c = self.constant(n.into());
            w.num(c);
            w.import("call");
            w.num(vm::NULL);
            w.calls_server = true;
        } else if let Some(i) = BUILTINS.iter().position(|b| b.0 == n) {
            count(BUILTINS[i].1, BUILTINS[i].2)?;
            self.push(w, scope, own, args)?;
            w.num(i as i32);
            w.import("builtin");
        } else {
            return err(at, format!("there is no function `{n}`"));
        }
        Ok(())
    }

    fn module(&self) -> Vec<u8> {
        let i32s = |n: usize| vec![we::ValType::I32; n];
        let (mut types, mut imports, mut funcs, mut exports, mut code) =
            (we::TypeSection::new(), we::ImportSection::new(), we::FunctionSection::new(), we::ExportSection::new(), we::CodeSection::new());
        for (i, (name, params, result)) in vm::IMPORTS.iter().enumerate() {
            types.ty().function(i32s(*params), i32s(*result as usize));
            imports.import("d", name, we::EntityType::Function(i as u32));
        }
        let base = vm::IMPORTS.len() as u32;
        for (i, b) in self.built.iter().enumerate() {
            types.ty().function(i32s(b.info.params as usize), i32s(1));
            funcs.function(base + i as u32);
            exports.export(&format!("f{i}"), we::ExportKind::Func, base + i as u32);
            let mut f = we::Function::new([(b.locals, we::ValType::I32)]);
            for c in &b.code {
                f.instruction(c);
            }
            code.function(&f);
        }
        let mut m = we::Module::new();
        m.section(&types).section(&imports).section(&funcs).section(&exports).section(&code);
        m.finish()
    }
}

#[derive(Default)]
struct Attrs {
    props: Vec<(String, Value)>,
    server: Vec<(String, FuncId)>,
    binds: Vec<(String, FuncId)>,
    on: Vec<(String, FuncId)>,
    deps: Deps,
}

impl Attrs {
    fn element(self, kind: Kind, tag: &str, children: Vec<Tpl>) -> Tpl {
        let mut deps = self.deps;
        children.iter().for_each(|c| deps.join(c.deps()));
        Tpl::Element { kind, tag: tag.into(), props: self.props, server: self.server, binds: self.binds, on: self.on, children, deps }
    }
}

/// `row {x}` as one expression.
fn concat(parts: &[Part]) -> Expr {
    let one = |p: &Part| match p {
        Part::Text(t) => Expr::Str(t.clone()),
        Part::Expr(e) => e.clone(),
    };
    match parts {
        [] => Expr::Str(String::new()),
        [p] => one(p),
        [first, rest @ ..] => {
            // Starts with a text, so that numbers next to each other aren't added up.
            let start = match one(first) {
                e @ Expr::Str(_) => e,
                e => Expr::Bin(Bin::Add, Rc::new(Expr::Str(String::new())), Rc::new(e)),
            };
            rest.iter().fold(start, |a, p| match (a, one(p)) {
                (Expr::Str(a), Expr::Str(b)) => Expr::Str(a + &b),
                (a, b) => Expr::Bin(Bin::Add, Rc::new(a), Rc::new(b)),
            })
        }
    }
}

/// The value of an expression that needs nothing from a running app.
fn constant(e: &Expr, at: usize) -> Res<Value> {
    Ok(match e {
        Expr::Null => Value::Null,
        Expr::Bool(b) => Value::Bool(*b),
        Expr::Num(n) => Value::Num(*n),
        Expr::Str(s) => s.as_str().into(),
        Expr::List(l) => Value::list(l.iter().map(|e| constant(e, at)).collect::<Res<Vec<_>>>()?),
        Expr::Map(m) => Value::map(m.iter().map(|(k, v)| Ok((k.as_str(), constant(v, at)?))).collect::<Res<Vec<_>>>()?),
        _ => return err(at, "a variable must start with a plain value"),
    })
}
