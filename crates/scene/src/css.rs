//! The supported part of CSS. Parsing happens in the compiler, which refuses anything not listed here, and on the
//! client only for `style:` values that change while the app runs.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Color(pub [u8; 4]);

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Dim {
    Px(f32),
    /// 1.0 is 100%.
    Pct(f32),
    Auto,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Track {
    Px(f32),
    Pct(f32),
    Fr(f32),
    Auto,
    /// `minmax(Npx, 1fr)`
    MinFr(f32, f32),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Tracks {
    List(Vec<Track>),
    /// `repeat(auto-fill, ...)`
    Fill(Track),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Paint {
    None,
    Solid(Color),
    /// Angle in degrees, then colours with their places from 0 to 1.
    Linear(f32, Vec<(f32, Color)>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Align {
    Start,
    Center,
    End,
    Stretch,
    Between,
    Around,
    Evenly,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Cursor {
    Default,
    Pointer,
    Text,
    Grab,
    Grabbing,
    Wait,
    NotAllowed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Display {
    Block,
    Flex,
    Grid,
    None,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Overflow {
    Visible,
    Hidden,
    Scroll,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Shadow {
    pub x: f32,
    pub y: f32,
    pub blur: f32,
    pub spread: f32,
    pub color: Color,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Transform {
    pub x: Dim,
    pub y: Dim,
    pub scale: f32,
}

impl Default for Transform {
    fn default() -> Self {
        Self { x: Dim::Px(0.0), y: Dim::Px(0.0), scale: 1.0 }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Animated {
    All,
    Opacity,
    Transform,
    Color,
    Background,
    Border,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Easing {
    Linear,
    Ease,
    EaseIn,
    EaseOut,
    EaseInOut,
}

impl Easing {
    pub fn at(self, t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        match self {
            Easing::Linear => t,
            Easing::EaseIn => t * t * t,
            Easing::EaseOut => 1.0 - (1.0 - t).powi(3),
            Easing::Ease | Easing::EaseInOut if t < 0.5 => 4.0 * t * t * t,
            Easing::Ease | Easing::EaseInOut => 1.0 - (-2.0 * t + 2.0).powi(3) / 2.0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Transition {
    pub what: Animated,
    pub ms: f32,
    pub easing: Easing,
}

/// Bits for the edges of a box, so `margin: 0 4px` is two declarations.
pub const TOP: u8 = 1;
pub const RIGHT: u8 = 2;
pub const BOTTOM: u8 = 4;
pub const LEFT: u8 = 8;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Decl {
    Display(Display),
    Column(bool),
    Wrap(bool),
    Justify(Align),
    AlignItems(Align),
    AlignSelf(Align),
    Grow(f32),
    Shrink(f32),
    Basis(Dim),
    Width(Dim),
    Height(Dim),
    MinWidth(Dim),
    MinHeight(Dim),
    MaxWidth(Dim),
    MaxHeight(Dim),
    Margin(u8, Dim),
    Padding(u8, Dim),
    Inset(u8, Dim),
    RowGap(f32),
    ColumnGap(f32),
    Absolute(bool),
    Columns(Tracks),
    Rows(Tracks),
    ColumnSpan(u16),
    Overflow(Overflow),
    Color(Color),
    Background(Paint),
    BorderWidth(u8, f32),
    BorderColor(u8, Color),
    Radius([f32; 4]),
    Shadow(Option<Shadow>),
    FontSize(f32),
    FontWeight(f32),
    Mono(bool),
    Italic(bool),
    LineHeight(f32),
    LetterSpacing(f32),
    TextAlign(Align),
    NoWrap(bool),
    Ellipsis(bool),
    Opacity(f32),
    Transform(Transform),
    Transition(Vec<Transition>),
    Cursor(Cursor),
    PointerEvents(bool),
    ZIndex(i32),
}

pub const HOVER: u8 = 1;
pub const ACTIVE: u8 = 2;
pub const FOCUS: u8 = 4;
pub const DISABLED: u8 = 8;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Compound {
    pub tag: Option<String>,
    pub classes: Vec<String>,
    pub states: u8,
    /// How this one relates to the compound before it: direct child, or anywhere below.
    pub child: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Rule {
    /// Outermost first. The last one is the element itself.
    pub selector: Vec<Compound>,
    pub decls: Vec<Decl>,
}

impl Rule {
    pub fn weight(&self) -> u32 {
        self.selector.iter().map(|c| c.tag.is_some() as u32 + 100 * (c.classes.len() as u32 + c.states.count_ones())).sum()
    }
}

type R<T> = Result<T, String>;

pub fn color(s: &str) -> R<Color> {
    let s = s.trim();
    let bad = || format!("`{s}` is not a colour");
    if let Some(h) = s.strip_prefix('#') {
        let d: Vec<u8> = h.chars().map(|c| c.to_digit(16).map(|d| d as u8)).collect::<Option<_>>().ok_or_else(bad)?;
        return Ok(Color(match d.len() {
            3 => [d[0] * 17, d[1] * 17, d[2] * 17, 255],
            4 => [d[0] * 17, d[1] * 17, d[2] * 17, d[3] * 17],
            6 => [d[0] << 4 | d[1], d[2] << 4 | d[3], d[4] << 4 | d[5], 255],
            8 => [d[0] << 4 | d[1], d[2] << 4 | d[3], d[4] << 4 | d[5], d[6] << 4 | d[7]],
            _ => return Err(bad()),
        }));
    }
    if let Some(b) = s.strip_prefix("rgba(").or(s.strip_prefix("rgb(")).and_then(|b| b.strip_suffix(')')) {
        let p: Vec<f32> = b.split([',', '/', ' ']).filter(|p| !p.is_empty()).map(|p| match p.strip_suffix('%') {
            Some(p) => p.parse::<f32>().map(|v| v / 100.0),
            None => p.parse(),
        }).collect::<Result<_, _>>().map_err(|_| bad())?;
        if !(3..=4).contains(&p.len()) {
            return Err(bad());
        }
        let a = p.get(3).copied().unwrap_or(1.0);
        return Ok(Color([p[0] as u8, p[1] as u8, p[2] as u8, (a * 255.0).round() as u8]));
    }
    match s {
        "transparent" => Ok(Color([0; 4])),
        "white" => Ok(Color([255; 4])),
        "black" => Ok(Color([0, 0, 0, 255])),
        _ => Err(bad()),
    }
}

fn num(s: &str) -> R<f32> {
    s.trim().parse().map_err(|_| format!("`{s}` is not a number"))
}

fn px(s: &str) -> R<f32> {
    match s.trim() {
        "0" => Ok(0.0),
        t => t.strip_suffix("px").ok_or_else(|| format!("`{t}` needs a length in px")).and_then(num),
    }
}

fn dim(s: &str) -> R<Dim> {
    match s.trim() {
        "auto" => Ok(Dim::Auto),
        t => match t.strip_suffix('%') {
            Some(p) => Ok(Dim::Pct(num(p)? / 100.0)),
            None => px(t).map(Dim::Px),
        },
    }
}

fn track(s: &str) -> R<Track> {
    let s = s.trim();
    if let Some(b) = s.strip_prefix("minmax(").and_then(|b| b.strip_suffix(')')) {
        let (a, b) = b.split_once(',').ok_or("minmax needs two values")?;
        return match track(b)? {
            Track::Fr(f) => Ok(Track::MinFr(px(a)?, f)),
            _ => Err("the second value of minmax must be in fr".into()),
        };
    }
    if let Some(f) = s.strip_suffix("fr") {
        return num(f).map(Track::Fr);
    }
    Ok(match dim(s)? {
        Dim::Px(p) => Track::Px(p),
        Dim::Pct(p) => Track::Pct(p),
        Dim::Auto => Track::Auto,
    })
}

fn tracks(s: &str) -> R<Tracks> {
    if let Some(b) = s.trim().strip_prefix("repeat(").and_then(|b| b.strip_suffix(')')) {
        let (n, t) = b.split_once(',').ok_or("repeat needs a count and a size")?;
        let t = track(t)?;
        return match n.trim() {
            "auto-fill" => Ok(Tracks::Fill(t)),
            n => match n.parse::<usize>() {
                Ok(n) if n <= 100 => Ok(Tracks::List(vec![t; n])),
                _ => Err(format!("`{n}` is not a count")),
            },
        };
    }
    Ok(Tracks::List(split(s, ' ').iter().map(|t| track(t)).collect::<R<_>>()?))
}

/// Splits, but not inside brackets.
fn split(s: &str, at: char) -> Vec<&str> {
    let (mut out, mut depth, mut from) = (vec![], 0, 0);
    for (i, c) in s.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            c if c == at && depth == 0 => {
                out.push(&s[from..i]);
                from = i + c.len_utf8();
            }
            _ => {}
        }
    }
    out.push(&s[from..]);
    out.into_iter().map(str::trim).filter(|p| !p.is_empty()).collect()
}

fn align(s: &str) -> R<Align> {
    Ok(match s {
        "start" | "flex-start" | "left" => Align::Start,
        "center" => Align::Center,
        "end" | "flex-end" | "right" => Align::End,
        "stretch" => Align::Stretch,
        "space-between" => Align::Between,
        "space-around" => Align::Around,
        "space-evenly" => Align::Evenly,
        _ => return Err(format!("`{s}` is not an alignment")),
    })
}

fn edges(s: &str, f: impl Fn(u8, &str) -> R<Decl>) -> R<Vec<Decl>> {
    let p = split(s, ' ');
    let e: &[(u8, usize)] = match p.len() {
        1 => &[(15, 0)],
        2 => &[(TOP | BOTTOM, 0), (LEFT | RIGHT, 1)],
        3 => &[(TOP, 0), (LEFT | RIGHT, 1), (BOTTOM, 2)],
        4 => &[(TOP, 0), (RIGHT, 1), (BOTTOM, 2), (LEFT, 3)],
        _ => return Err("one to four values expected".into()),
    };
    e.iter().map(|(b, i)| f(*b, p[*i])).collect()
}

fn border(edge: u8, v: &str) -> R<Vec<Decl>> {
    if v == "none" || v == "0" {
        return Ok(vec![Decl::BorderWidth(edge, 0.0)]);
    }
    match split(v, ' ')[..] {
        [w, "solid", c] => Ok(vec![Decl::BorderWidth(edge, px(w)?), Decl::BorderColor(edge, color(c)?)]),
        _ => Err("write borders as `1px solid COLOUR`".into()),
    }
}

fn paint(v: &str) -> R<Paint> {
    if v == "none" {
        return Ok(Paint::None);
    }
    let Some(b) = v.strip_prefix("linear-gradient(").and_then(|b| b.strip_suffix(')')) else {
        return color(v).map(Paint::Solid);
    };
    let mut p = split(b, ',');
    let angle = match p.first().copied().unwrap_or_default() {
        a if a.ends_with("deg") => num(&a[..a.len() - 3])?,
        "to bottom" => 180.0,
        "to top" => 0.0,
        "to right" => 90.0,
        "to left" => 270.0,
        _ => {
            p.insert(0, "");
            180.0
        }
    };
    let stops = &p[1..];
    if stops.len() < 2 {
        return Err("a gradient needs at least two colours".into());
    }
    let last = (stops.len() - 1) as f32;
    let stops = stops.iter().enumerate().map(|(i, s)| match split(s, ' ')[..] {
        [c] => Ok((i as f32 / last, color(c)?)),
        [c, at] => match dim(at)? {
            Dim::Pct(p) => Ok((p, color(c)?)),
            _ => Err("places of colours must be in %".to_string()),
        },
        _ => Err(format!("`{s}` is not a colour with a place")),
    });
    Ok(Paint::Linear(angle, stops.collect::<R<_>>()?))
}

fn shadow(v: &str) -> R<Option<Shadow>> {
    if v == "none" {
        return Ok(None);
    }
    let p = split(v, ' ');
    let (c, l) = p.split_last().ok_or("empty shadow")?;
    let l: Vec<f32> = l.iter().map(|s| px(s)).collect::<R<_>>()?;
    if !(2..=4).contains(&l.len()) {
        return Err("write shadows as `X Y BLUR SPREAD COLOUR`".into());
    }
    let at = |i: usize| l.get(i).copied().unwrap_or(0.0);
    Ok(Some(Shadow { x: l[0], y: l[1], blur: at(2), spread: at(3), color: color(c)? }))
}

fn transform(v: &str) -> R<Transform> {
    let mut t = Transform::default();
    if v == "none" {
        return Ok(t);
    }
    for f in split(v, ' ') {
        let (name, arg) = f.strip_suffix(')').and_then(|f| f.split_once('(')).ok_or("not a transform")?;
        match name {
            "translate" => {
                let (x, y) = arg.split_once(',').unwrap_or((arg, "0"));
                (t.x, t.y) = (dim(x)?, dim(y)?);
            }
            "translateX" => t.x = dim(arg)?,
            "translateY" => t.y = dim(arg)?,
            "scale" => t.scale = num(arg)?,
            _ => return Err(format!("`{name}` is not supported in transform; use translate and scale")),
        }
    }
    Ok(t)
}

fn ms(s: &str) -> Option<f32> {
    match s.strip_suffix("ms") {
        Some(n) => n.parse().ok(),
        None => s.strip_suffix('s')?.parse::<f32>().ok().map(|n| n * 1000.0),
    }
}

fn transitions(v: &str) -> R<Vec<Transition>> {
    if v == "none" {
        return Ok(vec![]);
    }
    split(v, ',')
        .into_iter()
        .map(|t| {
            let mut out = Transition { what: Animated::All, ms: 0.0, easing: Easing::Ease };
            for w in split(t, ' ') {
                match w {
                    "all" => out.what = Animated::All,
                    "opacity" => out.what = Animated::Opacity,
                    "transform" => out.what = Animated::Transform,
                    "color" => out.what = Animated::Color,
                    "background" | "background-color" => out.what = Animated::Background,
                    "border-color" => out.what = Animated::Border,
                    "linear" => out.easing = Easing::Linear,
                    "ease" => out.easing = Easing::Ease,
                    "ease-in" => out.easing = Easing::EaseIn,
                    "ease-out" => out.easing = Easing::EaseOut,
                    "ease-in-out" => out.easing = Easing::EaseInOut,
                    w => out.ms = ms(w).ok_or_else(|| format!("`{w}` can't be animated"))?,
                }
            }
            Ok(out)
        })
        .collect()
}

fn pick<T: Copy>(v: &str, of: &[(&str, T)]) -> R<T> {
    of.iter().find(|(k, _)| *k == v).map(|(_, t)| *t).ok_or_else(|| {
        format!("`{v}` is not supported here; use {}", of.iter().map(|(k, _)| *k).collect::<Vec<_>>().join(", "))
    })
}

/// Parses one declaration. The error says what is wrong in words a developer can act on.
pub fn declaration(name: &str, value: &str) -> R<Vec<Decl>> {
    let v = value.trim();
    let one = |d: Decl| Ok(vec![d]);
    match name {
        "display" => one(Decl::Display(pick(v, &[("block", Display::Block), ("flex", Display::Flex), ("grid", Display::Grid), ("none", Display::None)])?)),
        "flex-direction" => one(Decl::Column(pick(v, &[("row", false), ("column", true)])?)),
        "flex-wrap" => one(Decl::Wrap(pick(v, &[("nowrap", false), ("wrap", true)])?)),
        "justify-content" => one(Decl::Justify(align(v)?)),
        "align-items" => one(Decl::AlignItems(align(v)?)),
        "align-self" => one(Decl::AlignSelf(align(v)?)),
        "flex" => match split(v, ' ')[..] {
            ["none"] => Ok(vec![Decl::Grow(0.0), Decl::Shrink(0.0), Decl::Basis(Dim::Auto)]),
            [g] => Ok(vec![Decl::Grow(num(g)?), Decl::Shrink(1.0), Decl::Basis(Dim::Px(0.0))]),
            [g, s, b] => Ok(vec![Decl::Grow(num(g)?), Decl::Shrink(num(s)?), Decl::Basis(dim(b)?)]),
            _ => Err("write flex as one or three values".into()),
        },
        "flex-grow" => one(Decl::Grow(num(v)?)),
        "flex-shrink" => one(Decl::Shrink(num(v)?)),
        "flex-basis" => one(Decl::Basis(dim(v)?)),
        "width" => one(Decl::Width(dim(v)?)),
        "height" => one(Decl::Height(dim(v)?)),
        "min-width" => one(Decl::MinWidth(dim(v)?)),
        "min-height" => one(Decl::MinHeight(dim(v)?)),
        "max-width" => one(Decl::MaxWidth(dim(v)?)),
        "max-height" => one(Decl::MaxHeight(dim(v)?)),
        "margin" => edges(v, |e, s| Ok(Decl::Margin(e, dim(s)?))),
        "margin-top" => one(Decl::Margin(TOP, dim(v)?)),
        "margin-right" => one(Decl::Margin(RIGHT, dim(v)?)),
        "margin-bottom" => one(Decl::Margin(BOTTOM, dim(v)?)),
        "margin-left" => one(Decl::Margin(LEFT, dim(v)?)),
        "padding" => edges(v, |e, s| Ok(Decl::Padding(e, dim(s)?))),
        "padding-top" => one(Decl::Padding(TOP, dim(v)?)),
        "padding-right" => one(Decl::Padding(RIGHT, dim(v)?)),
        "padding-bottom" => one(Decl::Padding(BOTTOM, dim(v)?)),
        "padding-left" => one(Decl::Padding(LEFT, dim(v)?)),
        "gap" => match split(v, ' ')[..] {
            [a] => Ok(vec![Decl::RowGap(px(a)?), Decl::ColumnGap(px(a)?)]),
            [r, c] => Ok(vec![Decl::RowGap(px(r)?), Decl::ColumnGap(px(c)?)]),
            _ => Err("one or two values expected".into()),
        },
        "row-gap" => one(Decl::RowGap(px(v)?)),
        "column-gap" => one(Decl::ColumnGap(px(v)?)),
        "position" => one(Decl::Absolute(pick(v, &[("relative", false), ("absolute", true)])?)),
        "inset" => edges(v, |e, s| Ok(Decl::Inset(e, dim(s)?))),
        "top" => one(Decl::Inset(TOP, dim(v)?)),
        "right" => one(Decl::Inset(RIGHT, dim(v)?)),
        "bottom" => one(Decl::Inset(BOTTOM, dim(v)?)),
        "left" => one(Decl::Inset(LEFT, dim(v)?)),
        "grid-template-columns" => one(Decl::Columns(tracks(v)?)),
        "grid-template-rows" => one(Decl::Rows(tracks(v)?)),
        "grid-column" => match v.strip_prefix("span ").and_then(|n| n.trim().parse().ok()) {
            Some(n) => one(Decl::ColumnSpan(n)),
            None => Err("only `span N` is supported".into()),
        },
        "overflow" | "overflow-y" => one(Decl::Overflow(pick(v, &[("visible", Overflow::Visible), ("hidden", Overflow::Hidden), ("auto", Overflow::Scroll), ("scroll", Overflow::Scroll)])?)),
        "color" => one(Decl::Color(color(v)?)),
        "background" | "background-color" => one(Decl::Background(paint(v)?)),
        "border" => border(15, v),
        "border-top" => border(TOP, v),
        "border-right" => border(RIGHT, v),
        "border-bottom" => border(BOTTOM, v),
        "border-left" => border(LEFT, v),
        "border-width" => edges(v, |e, s| Ok(Decl::BorderWidth(e, px(s)?))),
        "border-color" => edges(v, |e, s| Ok(Decl::BorderColor(e, color(s)?))),
        "border-radius" => {
            let p: Vec<f32> = split(v, ' ').iter().map(|s| px(s)).collect::<R<_>>()?;
            one(Decl::Radius(match p[..] {
                [a] => [a; 4],
                [a, b] => [a, b, a, b],
                [a, b, c, d] => [a, b, c, d],
                _ => return Err("one, two or four values expected".into()),
            }))
        }
        "box-shadow" => one(Decl::Shadow(shadow(v)?)),
        "font-size" => one(Decl::FontSize(px(v)?)),
        "font-weight" => one(Decl::FontWeight(match v {
            "normal" => 400.0,
            "bold" => 700.0,
            n => num(n)?,
        })),
        "font-family" => one(Decl::Mono(pick(v, &[("ui", false), ("mono", true)])?)),
        "font-style" => one(Decl::Italic(pick(v, &[("normal", false), ("italic", true)])?)),
        "line-height" => one(Decl::LineHeight(num(v)?)),
        "letter-spacing" => one(Decl::LetterSpacing(px(v)?)),
        "text-align" => one(Decl::TextAlign(pick(v, &[("left", Align::Start), ("center", Align::Center), ("right", Align::End)])?)),
        "white-space" => one(Decl::NoWrap(pick(v, &[("normal", false), ("nowrap", true)])?)),
        "text-overflow" => one(Decl::Ellipsis(pick(v, &[("clip", false), ("ellipsis", true)])?)),
        "opacity" => one(Decl::Opacity(num(v)?.clamp(0.0, 1.0))),
        "transform" => one(Decl::Transform(transform(v)?)),
        "transition" => one(Decl::Transition(transitions(v)?)),
        "cursor" => one(Decl::Cursor(pick(v, &[("default", Cursor::Default), ("pointer", Cursor::Pointer), ("text", Cursor::Text), ("grab", Cursor::Grab), ("grabbing", Cursor::Grabbing), ("wait", Cursor::Wait), ("not-allowed", Cursor::NotAllowed)])?)),
        "pointer-events" => one(Decl::PointerEvents(pick(v, &[("auto", true), ("none", false)])?)),
        "z-index" => one(Decl::ZIndex(v.parse().map_err(|_| "a whole number expected")?)),
        _ => Err(format!("`{name}` is not supported")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_what_it_supports() {
        assert_eq!(color("#fff").unwrap(), Color([255; 4]));
        assert_eq!(color("rgba(1, 2, 3, 0.5)").unwrap(), Color([1, 2, 3, 128]));
        assert_eq!(declaration("margin", "0 4px").unwrap(), [Decl::Margin(5, Dim::Px(0.0)), Decl::Margin(10, Dim::Px(4.0))]);
        assert_eq!(declaration("grid-template-columns", "repeat(auto-fill, minmax(80px, 1fr))").unwrap(), [Decl::Columns(Tracks::Fill(Track::MinFr(80.0, 1.0)))]);
        assert!(matches!(&declaration("background", "linear-gradient(90deg, #000, rgba(1,2,3,0.4) 80%)").unwrap()[..], [Decl::Background(Paint::Linear(a, s))] if *a == 90.0 && s[1].0 == 0.8));
        assert!(matches!(&declaration("transition", "opacity 200ms ease-out, transform .3s").unwrap()[..], [Decl::Transition(t)] if t.len() == 2 && t[1].ms == 300.0));
    }

    #[test]
    fn refuses_the_rest() {
        for (n, v) in [("float", "left"), ("width", "3em"), ("color", "reddish"), ("transform", "rotate(3deg)"), ("display", "table"), ("grid-template-columns", "repeat(99999999, 1fr)")] {
            assert!(declaration(n, v).is_err(), "{n}: {v}");
        }
    }
}
