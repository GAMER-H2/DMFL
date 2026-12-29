//! Styles. Anything outside the supported subset is an error, so an app never looks different from what was written.

use std::collections::HashMap;

use dmfl_scene::css::{self, Compound, Rule};

use crate::script::{Res, err};

/// `mark` is a class that every selector gets, so a component's styles stay its own.
pub fn parse(src: &str, base: usize, vars: &mut HashMap<String, String>, mark: Option<&str>) -> Res<Vec<Rule>> {
    let clean = blank_comments(src);
    let (mut out, mut i) = (vec![], 0);
    while let Some(open) = clean[i..].find('{').map(|n| n + i) {
        let head = clean[i..open].trim();
        let at = base + open - clean[i..open].trim_start().len();
        let Some(close) = clean[open..].find('}').map(|n| n + open) else {
            return err(at, "`}` is missing");
        };
        if head.starts_with('@') {
            return err(at, format!("`{}` is not supported", head.split_whitespace().next().unwrap_or(head)));
        }
        if clean[open + 1..close].contains('{') {
            return err(at, "rules can't be nested");
        }
        let mut decls = vec![];
        let mut from = open + 1;
        for d in clean[open + 1..close].split(';') {
            let at = base + from + (d.len() - d.trim_start().len());
            from += d.len() + 1;
            if d.trim().is_empty() {
                continue;
            }
            let Some((name, value)) = d.split_once(':') else {
                return err(at, "`:` is missing");
            };
            let (name, value) = (name.trim(), resolve(value.trim(), vars, at)?);
            if head == ":root" {
                if !name.starts_with("--") {
                    return err(at, "`:root` can only hold variables");
                }
                vars.insert(name.into(), value);
            } else {
                decls.extend(css::declaration(name, &value).or_else(|m| err(at, m))?);
            }
        }
        if head != ":root" {
            for sel in head.split(',') {
                out.push(Rule { selector: selector(sel, at, mark)?, decls: decls.clone() });
            }
        }
        i = close + 1;
    }
    if !clean[i..].trim().is_empty() {
        return err(base + i, "`{` is missing");
    }
    Ok(out)
}

fn blank_comments(src: &str) -> String {
    let mut s = src.to_string();
    while let Some(a) = s.find("/*") {
        let b = s[a..].find("*/").map(|n| a + n + 2).unwrap_or(s.len());
        let gap = " ".repeat(b - a);
        s.replace_range(a..b, &gap);
    }
    s
}

fn resolve(value: &str, vars: &HashMap<String, String>, at: usize) -> Res<String> {
    let mut v = value.to_string();
    while let Some(a) = v.find("var(") {
        let Some(b) = v[a..].find(')').map(|n| n + a) else {
            return err(at, "`)` is missing");
        };
        let name = v[a + 4..b].trim();
        let Some(with) = vars.get(name) else {
            return err(at, format!("there is no variable `{name}`"));
        };
        let with = with.clone();
        v.replace_range(a..=b, &with);
    }
    Ok(v)
}

fn selector(s: &str, at: usize, mark: Option<&str>) -> Res<Vec<Compound>> {
    let (mut out, mut child) = (vec![], false);
    for word in s.replace('>', " > ").split_whitespace() {
        if word == ">" {
            child = true;
            continue;
        }
        let mut c = Compound { child: std::mem::take(&mut child), ..Default::default() };
        let mut rest = word;
        while !rest.is_empty() {
            let n = rest[1..].find(['.', ':', '#', '[', '*', '+', '~']).map(|n| n + 1).unwrap_or(rest.len());
            let (part, tail) = rest.split_at(n);
            match part.as_bytes()[0] {
                b'.' => c.classes.push(part[1..].into()),
                b':' => {
                    c.states |= match part {
                        ":hover" => css::HOVER,
                        ":active" => css::ACTIVE,
                        ":focus" => css::FOCUS,
                        ":disabled" => css::DISABLED,
                        _ => return err(at, format!("`{part}` is not supported; use :hover, :active, :focus or :disabled")),
                    }
                }
                b if b.is_ascii_alphabetic() => c.tag = Some(part.into()),
                _ => return err(at, format!("`{part}` is not supported in selectors")),
            }
            rest = tail;
        }
        c.classes.extend(mark.map(Into::into));
        out.push(c);
    }
    if out.is_empty() || child {
        return err(at, "a selector is expected before `{`");
    }
    Ok(out)
}
