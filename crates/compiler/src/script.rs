//! The code in `<script>` and in `{...}`: a small subset of TypeScript's syntax.

use std::rc::Rc;

use dmfl_scene::vm::Bin;

pub type Res<T> = Result<T, Error>;

/// An error at a place in the source, as an offset that `lib.rs` turns into a line.
#[derive(Debug, Clone, PartialEq)]
pub struct Error {
    pub at: usize,
    pub msg: String,
}

pub fn err<T>(at: usize, msg: impl Into<String>) -> Res<T> {
    Err(Error { at, msg: msg.into() })
}

#[derive(Clone, Debug, PartialEq)]
pub enum Expr {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Name(String, usize),
    Member(Rc<Expr>, String),
    Index(Rc<Expr>, Rc<Expr>),
    Call(String, Vec<Expr>, usize),
    Bin(Bin, Rc<Expr>, Rc<Expr>),
    And(Rc<Expr>, Rc<Expr>),
    Or(Rc<Expr>, Rc<Expr>),
    Not(Rc<Expr>),
    Neg(Rc<Expr>),
    Cond(Rc<Expr>, Rc<Expr>, Rc<Expr>),
    List(Vec<Expr>),
    Map(Vec<(String, Expr)>),
    Arrow(Vec<String>, Rc<Vec<Stmt>>),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Stmt {
    Let(String, Expr),
    Set(String, Expr, usize),
    If(Expr, Vec<Stmt>, Vec<Stmt>),
    For(String, Expr, Vec<Stmt>),
    Return(Option<Expr>),
    Expr(Expr),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Client,
    Server,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    Import(String, String, usize),
    Prop(String, Expr),
    Let(Side, String, Expr, usize),
    ClientFn(String, Vec<String>, Vec<Stmt>, usize),
    ServerFn(String, usize, usize),
}

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    Name(String),
    Num(f64),
    Str(String),
    /// A `text ${expr}` literal, already parsed.
    Template(Expr),
    Op(&'static str),
    End,
}

const OPS: &[&str] = &[
    "===", "!==", "=>", "==", "!=", "<=", ">=", "&&", "||", "+=", "-=", "(", ")", "{", "}", "[", "]", ",", ";", ":", ".", "?", "+", "-", "*", "/", "%", "<", ">", "=", "!",
];

pub struct Parser {
    toks: Vec<(Tok, usize)>,
    i: usize,
}

impl Parser {
    /// `base` is where `src` starts in the file.
    pub fn new(src: &str, base: usize) -> Res<Self> {
        let (mut toks, b, mut i) = (vec![], src.as_bytes(), 0);
        'next: while i < b.len() {
            let (c, at) = (b[i], base + i);
            match c {
                b' ' | b'\t' | b'\r' | b'\n' => i += 1,
                b'/' if b.get(i + 1) == Some(&b'/') => i += src[i..].find('\n').unwrap_or(src.len() - i),
                b'/' if b.get(i + 1) == Some(&b'*') => match src[i + 2..].find("*/") {
                    Some(n) => i += n + 4,
                    None => return err(at, "this comment never ends"),
                },
                b'"' | b'\'' => {
                    let mut s = String::new();
                    i += 1 + text(&src[i + 1..], c as char, at, &mut s)?;
                    i += 1;
                    toks.push((Tok::Str(s), at));
                }
                b'`' => {
                    let (e, n) = template(&src[i + 1..], at + 1)?;
                    i += n + 2;
                    toks.push((Tok::Template(e), at));
                }
                b'0'..=b'9' => {
                    let n = src[i..].find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(src.len() - i);
                    match src[i..i + n].parse() {
                        Ok(v) => toks.push((Tok::Num(v), at)),
                        Err(_) => return err(at, "this is not a number"),
                    }
                    i += n;
                }
                b'a'..=b'z' | b'A'..=b'Z' | b'_' | b'$' => {
                    let n = src[i..].find(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '$').unwrap_or(src.len() - i);
                    toks.push((Tok::Name(src[i..i + n].into()), at));
                    i += n;
                }
                _ => {
                    for o in OPS {
                        if src[i..].starts_with(o) {
                            toks.push((Tok::Op(o), at));
                            i += o.len();
                            continue 'next;
                        }
                    }
                    return err(at, format!("unexpected `{}`", src[i..].chars().next().unwrap()));
                }
            }
        }
        toks.push((Tok::End, base + src.len()));
        Ok(Self { toks, i: 0 })
    }

    fn peek(&self) -> &Tok {
        &self.toks[self.i].0
    }

    pub fn at(&self) -> usize {
        self.toks[self.i].1
    }

    fn next(&mut self) -> Tok {
        let t = self.toks[self.i].0.clone();
        if self.i + 1 < self.toks.len() {
            self.i += 1;
        }
        t
    }

    pub fn is(&self, op: &str) -> bool {
        matches!(self.peek(), Tok::Op(o) if *o == op)
    }

    pub fn eat(&mut self, op: &str) -> bool {
        let y = self.is(op);
        if y {
            self.next();
        }
        y
    }

    pub fn want(&mut self, op: &str) -> Res<()> {
        let at = self.at();
        if self.eat(op) { Ok(()) } else { err(at, format!("`{op}` expected")) }
    }

    pub fn word(&mut self, w: &str) -> bool {
        let y = matches!(self.peek(), Tok::Name(n) if n == w);
        if y {
            self.next();
        }
        y
    }

    pub fn name(&mut self) -> Res<String> {
        let at = self.at();
        match self.next() {
            Tok::Name(n) => Ok(n),
            _ => err(at, "a name is expected here"),
        }
    }

    pub fn end(&self) -> Res<()> {
        if *self.peek() == Tok::End { Ok(()) } else { err(self.at(), "unexpected text after this expression") }
    }

    pub fn items(&mut self) -> Res<Vec<Item>> {
        let mut out = vec![];
        while *self.peek() != Tok::End {
            let at = self.at();
            if self.eat(";") {
                continue;
            }
            match self.name()?.as_str() {
                "import" => {
                    let n = self.name()?;
                    if !self.word("from") {
                        return err(self.at(), "`from` expected");
                    }
                    let at = self.at();
                    match self.next() {
                        Tok::Str(s) => out.push(Item::Import(n, s, at)),
                        _ => return err(at, "a path in quotes is expected here"),
                    }
                }
                "prop" => {
                    let n = self.name()?;
                    let e = if self.eat("=") { self.expr()? } else { Expr::Null };
                    out.push(Item::Prop(n, e));
                }
                s @ ("client" | "server") => {
                    let side = if s == "client" { Side::Client } else { Side::Server };
                    if self.word("let") {
                        let n = self.name()?;
                        let e = if self.eat("=") { self.expr()? } else { Expr::Null };
                        out.push(Item::Let(side, n, e, at));
                    } else if self.word("fn") {
                        let n = self.name()?;
                        self.want("(")?;
                        let p = self.params()?;
                        if side == Side::Server {
                            out.push(Item::ServerFn(n, p.len(), at));
                        } else {
                            out.push(Item::ClientFn(n, p, self.block()?, at));
                        }
                    } else {
                        return err(self.at(), "`let` or `fn` expected");
                    }
                }
                "let" | "const" | "var" | "function" | "fn" => return err(at, "say where this lives: start with `client` or `server`"),
                w => return err(at, format!("`{w}` can't start a line here; use import, prop, client or server")),
            }
        }
        Ok(out)
    }

    /// After the opening bracket.
    fn params(&mut self) -> Res<Vec<String>> {
        let mut p = vec![];
        while !self.eat(")") {
            p.push(self.name()?);
            if !self.is(")") {
                self.want(",")?;
            }
        }
        Ok(p)
    }

    fn block(&mut self) -> Res<Vec<Stmt>> {
        self.want("{")?;
        let mut out = vec![];
        while !self.eat("}") {
            if *self.peek() == Tok::End {
                return err(self.at(), "`}` expected");
            }
            if !self.eat(";") {
                out.push(self.stmt()?);
            }
        }
        Ok(out)
    }

    /// A block, or one statement without brackets.
    fn body(&mut self) -> Res<Vec<Stmt>> {
        if self.is("{") { self.block() } else { Ok(vec![self.stmt()?]) }
    }

    fn stmt(&mut self) -> Res<Stmt> {
        if self.word("let") || self.word("const") {
            let n = self.name()?;
            self.want("=")?;
            return Ok(Stmt::Let(n, self.expr()?));
        }
        if self.word("return") {
            let none = self.is("}") || self.is(";");
            return Ok(Stmt::Return(if none { None } else { Some(self.expr()?) }));
        }
        if self.word("if") {
            self.want("(")?;
            let c = self.expr()?;
            self.want(")")?;
            let a = self.body()?;
            self.eat(";");
            let b = if self.word("else") { self.body()? } else { vec![] };
            return Ok(Stmt::If(c, a, b));
        }
        if self.word("for") {
            self.want("(")?;
            let _ = self.word("let") || self.word("const");
            let n = self.name()?;
            if !self.word("of") {
                return err(self.at(), "only `for (x of list)` is supported");
            }
            let l = self.expr()?;
            self.want(")")?;
            return Ok(Stmt::For(n, l, self.body()?));
        }
        let at = self.at();
        let e = self.expr()?;
        for (op, how) in [("=", None), ("+=", Some(Bin::Add)), ("-=", Some(Bin::Sub))] {
            if self.eat(op) {
                let v = self.expr()?;
                let Expr::Name(n, _) = &e else {
                    return err(at, "only a variable can be set. Values don't change in place, so set the whole variable");
                };
                let v = match how {
                    Some(op) => Expr::Bin(op, Rc::new(e.clone()), Rc::new(v)),
                    None => v,
                };
                return Ok(Stmt::Set(n.clone(), v, at));
            }
        }
        Ok(Stmt::Expr(e))
    }

    pub fn expr(&mut self) -> Res<Expr> {
        if let Some(a) = self.arrow()? {
            return Ok(a);
        }
        let c = self.or()?;
        if !self.eat("?") {
            return Ok(c);
        }
        let a = self.expr()?;
        self.want(":")?;
        Ok(Expr::Cond(Rc::new(c), Rc::new(a), Rc::new(self.expr()?)))
    }

    fn arrow(&mut self) -> Res<Option<Expr>> {
        let from = self.i;
        let params = if self.eat("(") {
            self.params().ok()
        } else {
            self.name().ok().map(|n| vec![n])
        };
        let (Some(params), true) = (params, self.eat("=>")) else {
            self.i = from;
            return Ok(None);
        };
        let body = if self.is("{") { self.block()? } else { vec![self.stmt()?] };
        Ok(Some(Expr::Arrow(params, Rc::new(body))))
    }

    fn or(&mut self) -> Res<Expr> {
        let mut a = self.and()?;
        while self.eat("||") {
            a = Expr::Or(Rc::new(a), Rc::new(self.and()?));
        }
        Ok(a)
    }

    fn and(&mut self) -> Res<Expr> {
        let mut a = self.binary(0)?;
        while self.eat("&&") {
            a = Expr::And(Rc::new(a), Rc::new(self.binary(0)?));
        }
        Ok(a)
    }

    fn binary(&mut self, level: usize) -> Res<Expr> {
        const LEVELS: &[&[(&str, Bin)]] = &[
            &[("===", Bin::Eq), ("!==", Bin::Ne), ("==", Bin::Eq), ("!=", Bin::Ne)],
            &[("<=", Bin::Le), (">=", Bin::Ge), ("<", Bin::Lt), (">", Bin::Gt)],
            &[("+", Bin::Add), ("-", Bin::Sub)],
            &[("*", Bin::Mul), ("/", Bin::Div), ("%", Bin::Rem)],
        ];
        let Some(ops) = LEVELS.get(level) else { return self.unary() };
        let mut a = self.binary(level + 1)?;
        'more: loop {
            for (s, op) in *ops {
                if self.eat(s) {
                    a = Expr::Bin(*op, Rc::new(a), Rc::new(self.binary(level + 1)?));
                    continue 'more;
                }
            }
            return Ok(a);
        }
    }

    fn unary(&mut self) -> Res<Expr> {
        if self.eat("!") {
            return Ok(Expr::Not(Rc::new(self.unary()?)));
        }
        if self.eat("-") {
            return Ok(match self.unary()? {
                Expr::Num(n) => Expr::Num(-n),
                e => Expr::Neg(Rc::new(e)),
            });
        }
        let mut e = self.atom()?;
        loop {
            let at = self.at();
            if self.eat(".") {
                e = Expr::Member(Rc::new(e), self.name()?);
            } else if self.eat("[") {
                e = Expr::Index(Rc::new(e), Rc::new(self.expr()?));
                self.want("]")?;
            } else if self.eat("(") {
                let Expr::Name(n, at) = e else {
                    return err(at, "values have no methods; use a function, for example `contains(list, item)`");
                };
                let mut args = vec![];
                while !self.eat(")") {
                    args.push(self.expr()?);
                    if !self.is(")") {
                        self.want(",")?;
                    }
                }
                e = Expr::Call(n, args, at);
            } else {
                return Ok(e);
            }
        }
    }

    fn atom(&mut self) -> Res<Expr> {
        let at = self.at();
        Ok(match self.next() {
            Tok::Num(n) => Expr::Num(n),
            Tok::Str(s) => Expr::Str(s),
            Tok::Template(e) => e,
            Tok::Name(n) => match n.as_str() {
                "true" => Expr::Bool(true),
                "false" => Expr::Bool(false),
                "null" | "undefined" => Expr::Null,
                _ => Expr::Name(n, at),
            },
            Tok::Op("(") => {
                let e = self.expr()?;
                self.want(")")?;
                e
            }
            Tok::Op("[") => {
                let mut l = vec![];
                while !self.eat("]") {
                    l.push(self.expr()?);
                    if !self.is("]") {
                        self.want(",")?;
                    }
                }
                Expr::List(l)
            }
            Tok::Op("{") => {
                let mut m = vec![];
                while !self.eat("}") {
                    let at = self.at();
                    let k = match self.next() {
                        Tok::Name(n) | Tok::Str(n) => n,
                        _ => return err(at, "a field name is expected here"),
                    };
                    let v = if self.eat(":") { self.expr()? } else { Expr::Name(k.clone(), at) };
                    m.push((k, v));
                    if !self.is("}") {
                        self.want(",")?;
                    }
                }
                Expr::Map(m)
            }
            _ => return err(at, "a value is expected here"),
        })
    }
}

/// Reads up to the closing quote, and returns how many bytes that were.
fn text(src: &str, quote: char, at: usize, out: &mut String) -> Res<usize> {
    let mut it = src.char_indices();
    while let Some((i, c)) = it.next() {
        match c {
            c if c == quote => return Ok(i),
            '\\' => out.push(match it.next() {
                Some((_, 'n')) => '\n',
                Some((_, 't')) => '\t',
                Some((_, c)) => c,
                None => break,
            }),
            '\n' if quote != '`' => break,
            c => out.push(c),
        }
    }
    err(at, "this text never ends")
}

/// Text with `${...}` in it, up to the closing backtick.
fn template(src: &str, base: usize) -> Res<(Expr, usize)> {
    let (mut e, mut lit, mut i) = (Expr::Str(String::new()), String::new(), 0);
    let join = |e: Expr, x: Expr| Expr::Bin(Bin::Add, Rc::new(e), Rc::new(x));
    while let Some(c) = src[i..].chars().next() {
        if c == '`' {
            return Ok((if lit.is_empty() { e } else { join(e, Expr::Str(lit)) }, i));
        } else if src[i..].starts_with("${") {
            let n = braces(&src[i + 2..], base + i + 2)?;
            let mut p = Parser::new(&src[i + 2..i + 2 + n], base + i + 2)?;
            let x = p.expr()?;
            p.end()?;
            e = join(join(e, Expr::Str(std::mem::take(&mut lit))), x);
            i += n + 3;
        } else {
            lit.push(c);
            i += c.len_utf8();
        }
    }
    err(base, "this text never ends")
}

/// Length of what stands before the `}` that closes an already open `{`.
pub fn braces(src: &str, at: usize) -> Res<usize> {
    let (mut depth, mut quote, mut esc) = (0, None, false);
    for (i, c) in src.char_indices() {
        match (quote, c) {
            _ if esc => esc = false,
            (Some(_), '\\') => esc = true,
            (Some(q), c) if q == c => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'' | '`') => quote = Some(c),
            (None, '{') => depth += 1,
            (None, '}') if depth == 0 => return Ok(i),
            (None, '}') => depth -= 1,
            _ => {}
        }
    }
    err(at, "`}` is missing")
}
