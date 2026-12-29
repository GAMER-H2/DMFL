//! The part of a file between the scripts and the styles.

use crate::script::{Expr, Parser, Res, braces, err};

#[derive(Clone, Debug)]
pub enum Part {
    Text(String),
    Expr(Expr),
}

#[derive(Clone, Debug)]
pub struct Attr {
    pub name: String,
    pub value: Vec<Part>,
    pub at: usize,
}

#[derive(Clone, Debug)]
pub struct Each {
    pub list: Expr,
    pub item: String,
    pub index: Option<String>,
    pub key: Option<Expr>,
    /// Height of a row, for a virtualised list.
    pub row: Option<f32>,
    pub body: Vec<Markup>,
    pub at: usize,
}

#[derive(Clone, Debug)]
pub enum Markup {
    Element { tag: String, attrs: Vec<Attr>, children: Vec<Markup>, at: usize },
    Text(Vec<Part>),
    If(Vec<(Option<Expr>, Vec<Markup>)>),
    Each(Each),
}

#[derive(Debug, Default)]
pub struct File {
    pub script: (String, usize),
    pub style: (String, usize),
    pub body: Vec<Markup>,
}

struct Reader<'a> {
    src: &'a str,
    i: usize,
}

const VOID: &[&str] = &["input", "img", "slot", "hr"];

pub fn parse(src: &str) -> Res<File> {
    let mut f = File::default();
    let mut r = Reader { src, i: 0 };
    // Scripts and styles are cut out first, since their text isn't markup.
    let mut blank = src.to_string();
    for (tag, into) in [("script", 0), ("style", 1)] {
        let open = format!("<{tag}>");
        let mut from = 0;
        while let Some(a) = src[from..].find(&open).map(|a| a + from) {
            let close = format!("</{tag}>");
            let start = a + open.len();
            let Some(end) = src[start..].find(&close).map(|e| e + start) else {
                return err(a, format!("`{close}` is missing"));
            };
            let slot = if into == 0 { &mut f.script } else { &mut f.style };
            if !slot.0.is_empty() {
                return err(a, format!("there can be only one <{tag}>"));
            }
            *slot = (src[start..end].to_string(), start);
            from = end + close.len();
            // Blanked rather than removed, so places in the rest stay right.
            let gap: String = " ".repeat(from - a);
            blank.replace_range(a..from, &gap);
        }
    }
    r.src = &blank;
    f.body = r.nodes()?;
    if r.i < r.src.len() {
        return err(r.i, "nothing is open here that could be closed");
    }
    Ok(f)
}

impl<'a> Reader<'a> {
    fn rest(&self) -> &'a str {
        &self.src[self.i..]
    }

    fn eat(&mut self, s: &str) -> bool {
        let y = self.rest().starts_with(s);
        if y {
            self.i += s.len();
        }
        y
    }

    fn space(&mut self) {
        self.i += self.rest().len() - self.rest().trim_start().len();
    }

    /// Up to the next closing tag, `{:` or `{/`.
    fn nodes(&mut self) -> Res<Vec<Markup>> {
        let mut out = vec![];
        let mut run: Vec<Part> = vec![];
        loop {
            let at = self.i;
            if self.eat("<!--") {
                match self.rest().find("-->") {
                    Some(n) => self.i += n + 3,
                    None => return err(at, "this comment never ends"),
                }
                continue;
            }
            let rest = self.rest();
            if rest.is_empty() || rest.starts_with("</") || rest.starts_with("{:") || rest.starts_with("{/") {
                flush(&mut run, &mut out);
                return Ok(out);
            }
            if rest.starts_with("{#") {
                flush(&mut run, &mut out);
                out.push(self.block()?);
            } else if self.eat("{") {
                run.push(Part::Expr(self.braced()?));
            } else if rest.starts_with('<') {
                flush(&mut run, &mut out);
                out.push(self.element()?);
            } else {
                let n = rest.find(['<', '{']).unwrap_or(rest.len());
                run.push(Part::Text(unescape(&rest[..n])));
                self.i += n;
            }
        }
    }

    /// After a `{`.
    fn braced(&mut self) -> Res<Expr> {
        let n = braces(self.rest(), self.i)?;
        let mut p = Parser::new(&self.rest()[..n], self.i)?;
        let e = p.expr()?;
        p.end()?;
        self.i += n + 1;
        Ok(e)
    }

    fn element(&mut self) -> Res<Markup> {
        let at = self.i;
        self.i += 1;
        let tag = self.ident();
        if tag.is_empty() {
            return err(at, "a tag name is expected after `<`");
        }
        let mut attrs = vec![];
        loop {
            self.space();
            let a = self.i;
            if self.eat("/>") {
                return Ok(Markup::Element { tag, attrs, children: vec![], at });
            }
            if self.eat(">") {
                break;
            }
            if self.eat("{") {
                // `{name}` is short for `name={name}`.
                let e = self.braced()?;
                let Expr::Name(n, _) = &e else { return err(a, "only a name can stand here in brackets") };
                attrs.push(Attr { name: n.clone(), value: vec![Part::Expr(e)], at: a });
                continue;
            }
            let name = self.ident();
            if name.is_empty() {
                return err(a, format!("`>` is missing in <{tag}>"));
            }
            let value = if self.eat("=") { self.value()? } else { vec![Part::Expr(Expr::Bool(true))] };
            attrs.push(Attr { name, value, at: a });
        }
        if VOID.contains(&tag.as_str()) {
            return Ok(Markup::Element { tag, attrs, children: vec![], at });
        }
        let children = self.nodes()?;
        if !self.eat(&format!("</{tag}>")) {
            return err(at, format!("<{tag}> is never closed"));
        }
        Ok(Markup::Element { tag, attrs, children, at })
    }

    fn ident(&mut self) -> String {
        let r = self.rest();
        let n = r.find(|c: char| !c.is_ascii_alphanumeric() && !"_-:".contains(c)).unwrap_or(r.len());
        let s = r[..n].to_string();
        self.i += n;
        s
    }

    fn value(&mut self) -> Res<Vec<Part>> {
        let at = self.i;
        if self.eat("{") {
            return Ok(vec![Part::Expr(self.braced()?)]);
        }
        if !self.eat("\"") {
            let r = self.rest();
            let n = r.find(|c: char| c.is_whitespace() || c == '>' || c == '/').unwrap_or(r.len());
            if n == 0 {
                return err(at, "a value is expected after `=`");
            }
            self.i += n;
            // A number stays one, so it can be a length or be counted with.
            return Ok(vec![match r[..n].parse() {
                Ok(x) => Part::Expr(Expr::Num(x)),
                Err(_) => Part::Text(r[..n].to_string()),
            }]);
        }
        let mut out = vec![];
        loop {
            if self.eat("\"") {
                return Ok(out);
            }
            if self.eat("{") {
                out.push(Part::Expr(self.braced()?));
                continue;
            }
            let r = self.rest();
            match r.find(['"', '{']) {
                Some(n) => {
                    out.push(Part::Text(unescape(&r[..n])));
                    self.i += n;
                }
                None => return err(at, "this value never ends"),
            }
        }
    }

    fn block(&mut self) -> Res<Markup> {
        let at = self.i;
        if self.eat("{#if ") {
            let mut arms = vec![(Some(self.braced()?), self.nodes()?)];
            loop {
                if self.eat("{:else if ") {
                    arms.push((Some(self.braced()?), self.nodes()?));
                } else if self.eat("{:else}") {
                    arms.push((None, self.nodes()?));
                } else if self.eat("{/if}") {
                    return Ok(Markup::If(arms));
                } else {
                    return err(at, "`{/if}` is missing");
                }
            }
        }
        if !self.eat("{#each ") {
            return err(at, "only {#if} and {#each} are supported");
        }
        let n = braces(self.rest(), self.i)?;
        let mut p = Parser::new(&self.rest()[..n], self.i)?;
        let list = p.expr()?;
        if !p.word("as") {
            return err(p.at(), "`as` expected: {#each list as item (item.id)}");
        }
        let item = p.name()?;
        let index = if p.eat(",") { Some(p.name()?) } else { None };
        let key = if p.eat("(") {
            let k = p.expr()?;
            p.want(")")?;
            Some(k)
        } else {
            None
        };
        let row = if p.word("virtual") {
            match p.expr()? {
                Expr::Num(h) if h >= 1.0 => Some(h as f32),
                _ => return err(p.at(), "the height of a row in px is expected after `virtual`"),
            }
        } else {
            None
        };
        p.end()?;
        self.i += n + 1;
        let body = self.nodes()?;
        if !self.eat("{/each}") {
            return err(at, "`{/each}` is missing");
        }
        Ok(Markup::Each(Each { list, item, index, key, row, body, at }))
    }
}

/// Ends a run of text and `{...}`. Spaces and line breaks around it that only lay out the source are dropped.
fn flush(run: &mut Vec<Part>, out: &mut Vec<Markup>) {
    let mut parts = std::mem::take(run);
    let last = parts.len().saturating_sub(1);
    for (i, p) in parts.iter_mut().enumerate() {
        if let Part::Text(t) = p {
            let mut s = t.split_whitespace().collect::<Vec<_>>().join(" ");
            if i > 0 && t.starts_with(char::is_whitespace) {
                s.insert(0, ' ');
            }
            if i < last && t.ends_with(char::is_whitespace) && s != " " {
                s.push(' ');
            }
            *t = s;
        }
    }
    parts.retain(|p| !matches!(p, Part::Text(t) if t.is_empty()));
    if !parts.is_empty() {
        out.push(Markup::Text(parts));
    }
}

fn unescape(s: &str) -> String {
    s.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&#123;", "{").replace("&nbsp;", "\u{a0}").replace("&amp;", "&")
}
