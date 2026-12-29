//! Drawing. Only what changed is drawn, into one buffer per layer.

use std::collections::{HashMap, HashSet};

use dmfl_scene::{
    Kind, NodeId,
    css::{self, Color, Overflow, Paint},
};
use resvg::usvg;
use tiny_skia::{FillRule, GradientStop, LinearGradient, PathBuilder, Pixmap, PixmapMut, PixmapPaint, Point, Rect, SpreadMode, Stroke, Transform};

use crate::{
    icons,
    ui::{Area, Key, N, Out, Ui},
};

/// Taller content than this gets a buffer that covers what can be seen and some more.
const FULL: i32 = 3000;

impl Ui {
    /// Draws the damaged part of a layer.
    pub(crate) fn paint(&mut self, key: Key) -> Option<Out> {
        let s = self.scale;
        let l = self.layers.get_mut(&key)?;
        let (w, full) = ((l.info.w * s).ceil().clamp(1.0, 16384.0) as u32, (l.info.h * s).ceil().max(1.0) as i32);
        let view = (l.info.viewport.map_or(l.info.h, |v| v.1) * s).ceil() as i32;
        let at = (l.scroll * s) as i32;
        let (mut top, mut h) = (0, full);
        if full > FULL.max(view * 3) {
            h = view * 3;
            top = l.top.clamp(0, full - h);
            // Moves on when less than a third of a screen is left.
            if at < top + view / 3 && top > 0 || at + view > top + h - view / 3 && top + h < full {
                top = (at - view).clamp(0, full - h);
            }
        }
        let fits = l.buf.as_ref().is_some_and(|b| b.width() == w && b.height() == h as u32);
        let mut damage = l.damage;
        let all = Area::new(0.0, top as f32 / s, l.info.w, h as f32 / s);
        if !fits || top != l.top {
            let mut buf = Pixmap::new(w, h as u32)?;
            let old = l.buf.take();
            match old.filter(|b| b.width() == w) {
                Some(old) => {
                    // Keeps the rows both have.
                    let (a, b) = (top.max(l.top), (top + h).min(l.top + old.height() as i32));
                    let row = w as usize * 4;
                    if b > a {
                        let (from, to, n) = ((a - l.top) as usize * row, (a - top) as usize * row, (b - a) as usize * row);
                        buf.data_mut()[to..to + n].copy_from_slice(&old.data()[from..from + n]);
                        for (from, to) in [(top, a), (b, top + h)] {
                            if to > from {
                                damage = damage.union(&Area::new(0.0, from as f32 / s, l.info.w, (to - from) as f32 / s));
                            }
                        }
                    } else {
                        damage = all;
                    }
                }
                None => damage = all,
            }
            l.buf = Some(buf);
            l.top = top;
        }
        l.damage = Area::default();
        let d = damage.meet(&all);
        if d.is_empty() {
            return None;
        }
        // Whole pixels, in the buffer.
        let x0 = (d.x * s).floor().max(0.0) as i32;
        let y0 = ((d.y * s).floor() as i32 - top).max(0);
        let x1 = ((d.x + d.w) * s).ceil().min(w as f32) as i32;
        let y1 = (((d.y + d.h) * s).ceil() as i32 - top).min(h);
        if x1 <= x0 || y1 <= y0 {
            return None;
        }
        let mut part = Pixmap::new((x1 - x0) as u32, (y1 - y0) as u32)?;
        let (root, inside) = (l.root, l.inside);
        let mut p = Painter { ui: self, key, s, x: x0 as f32, y: (y0 + top) as f32 };
        if inside {
            p.inside(root, &mut part.as_mut());
        } else {
            p.node(root, &mut part.as_mut());
        }
        let buf = self.layers.get_mut(&key)?.buf.as_mut()?;
        let (row, len) = (w as usize * 4, (x1 - x0) as usize * 4);
        for (i, src) in part.data().chunks_exact(len).enumerate() {
            let to = (y0 as usize + i) * row + x0 as usize * 4;
            buf.data_mut()[to..to + len].copy_from_slice(src);
        }
        Some(Out::Paint { key, w, h: h as u32, top, damage: [x0 as u32, y0 as u32, (x1 - x0) as u32, (y1 - y0) as u32] })
    }
}

struct Painter<'a> {
    ui: &'a mut Ui,
    key: Key,
    s: f32,
    /// Where the target starts in the layer, in pixels.
    x: f32,
    y: f32,
}

impl Painter<'_> {
    /// From the layer's units to pixels of the target.
    fn to(&self, a: Area) -> Area {
        // Edges on whole pixels stay sharp.
        let (x0, y0) = ((a.x * self.s).round(), (a.y * self.s).round());
        let (x1, y1) = (((a.x + a.w) * self.s).round(), ((a.y + a.h) * self.s).round());
        Area::new(x0 - self.x, y0 - self.y, x1 - x0, y1 - y0)
    }

    fn outside(&self, n: &N, to: &PixmapMut) -> bool {
        let grow = n.style.shadow.map_or(1.0, |s| s.blur + s.spread + s.x.abs().max(s.y.abs()) + 1.0);
        let a = self.to(n.area.grow(grow));
        a.x + a.w < 0.0 || a.y + a.h < 0.0 || a.x > to.width() as f32 || a.y > to.height() as f32
    }

    fn node(&mut self, id: NodeId, to: &mut PixmapMut) {
        let n = &self.ui.nodes[&id];
        if !n.visible || n.layer != self.key {
            return;
        }
        let out = self.outside(n, to);
        if !out {
            self.decorate(id, to);
        }
        let n = &self.ui.nodes[&id];
        match n.kind {
            Kind::Text if !out => {
                let a = self.to(n.area);
                let color = n.parent.and_then(|p| self.ui.nodes.get(&p)).map_or(n.style.color, |p| p.shown.0);
                if let Some(l) = &n.lines {
                    self.ui.fonts.draw(to, l, a.x, a.y, self.s, color);
                }
            }
            Kind::Image if !out => {
                let (a, color, src) = (self.to(n.area), n.style.color, n.prop("src").text());
                self.ui.images.draw(to, &src, a, color);
            }
            Kind::Input if !out => self.input(id, to),
            _ if n.scrolls() => {}
            _ if n.style.overflow == Overflow::Hidden => {
                if !out {
                    self.clipped(id, to);
                }
            }
            _ => self.kids(id, to),
        }
    }

    fn kids(&mut self, id: NodeId, to: &mut PixmapMut) {
        let n = &self.ui.nodes[&id];
        let mut kids = n.kids.clone();
        if n.kind == Kind::List {
            // Rows are many, and mostly out of sight.
            let (y0, y1) = (self.y / self.s, (self.y + to.height() as f32) / self.s);
            kids.retain(|k| {
                let a = self.ui.nodes[k].area;
                a.y < y1 && a.y + a.h > y0
            });
        } else if kids.iter().any(|k| self.ui.nodes[k].style.z != 0) {
            kids.sort_by_key(|k| self.ui.nodes[k].style.z);
        }
        for k in kids {
            self.node(k, to);
        }
    }

    /// Draws children that may be larger than the box, through a buffer of its size.
    fn clipped(&mut self, id: NodeId, to: &mut PixmapMut) {
        let a = self.to(self.ui.nodes[&id].area).meet(&Area::new(0.0, 0.0, to.width() as f32, to.height() as f32));
        let Some(mut part) = (!a.is_empty()).then(|| Pixmap::new(a.w as u32, a.h as u32)).flatten() else { return };
        (self.x, self.y) = (self.x + a.x, self.y + a.y);
        self.kids(id, &mut part.as_mut());
        (self.x, self.y) = (self.x - a.x, self.y - a.y);
        to.draw_pixmap(a.x as i32, a.y as i32, part.as_ref(), &PixmapPaint::default(), Transform::identity(), None);
    }

    /// The content of a node that scrolls.
    fn inside(&mut self, id: NodeId, to: &mut PixmapMut) {
        let n = &self.ui.nodes[&id];
        if n.kind != Kind::TextArea {
            return self.kids(id, to);
        }
        let p = n.padding();
        let at = Area::new(p[3] - n.style.border[3], p[0] - n.style.border[0], n.area.w, n.area.h);
        self.field(id, at, to);
    }

    fn input(&mut self, id: NodeId, to: &mut PixmapMut) {
        let n = &self.ui.nodes[&id];
        let (p, a) = (n.padding(), n.area);
        let room = Area::new(a.x + p[3] - 1.0, a.y, a.w - p[1] - p[3] + 3.0, a.h);
        let clip = self.to(room).meet(&Area::new(0.0, 0.0, to.width() as f32, to.height() as f32));
        let Some(mut part) = (!clip.is_empty()).then(|| Pixmap::new(clip.w as u32, clip.h as u32)).flatten() else { return };
        let high = n.lines.as_ref().map_or(0.0, |l| l.height());
        let shift = n.field.as_ref().map_or(0.0, |f| f.shift);
        let at = Area::new(a.x + p[3] - shift, a.y + (a.h - high) / 2.0, a.w, high);
        (self.x, self.y) = (self.x + clip.x, self.y + clip.y);
        self.field(id, at, &mut part.as_mut());
        (self.x, self.y) = (self.x - clip.x, self.y - clip.y);
        to.draw_pixmap(clip.x as i32, clip.y as i32, part.as_ref(), &PixmapPaint::default(), Transform::identity(), None);
    }

    /// The text of a field with its selection and caret.
    fn field(&mut self, id: NodeId, at: Area, to: &mut PixmapMut) {
        let focused = self.ui.focus == Some(id);
        let caret = if focused && self.ui.caret_on { self.ui.caret(id) } else { None };
        let empty = self.ui.field_text(id).is_empty();
        let n = &self.ui.nodes[&id];
        let (color, hint) = (n.shown.0, n.prop("placeholder").text());
        let (Some(l), Some(f)) = (&n.lines, &n.field) else { return };
        if !f.sel.is_collapsed() {
            for (b, _) in f.sel.geometry(l) {
                let a = Area::new(at.x + b.x0 as f32, at.y + b.y0 as f32, (b.x1 - b.x0) as f32, (b.y1 - b.y0) as f32);
                let a = self.to(a);
                fill(to, a, [0.0; 4], &Paint::Solid(Color([240, 160, 75, if focused { 90 } else { 45 }])));
            }
        }
        let p = self.to(Area::new(at.x, at.y, 0.0, 0.0));
        if empty && !hint.is_empty() {
            let style = n.style.clone();
            let l = self.ui.fonts.shape(&hint, &style, false);
            let [r, g, b, a] = color.0;
            self.ui.fonts.draw(to, &l, p.x, p.y, self.s, Color([r, g, b, a / 2]));
        } else {
            self.ui.fonts.draw(to, l, p.x, p.y, self.s, color);
        }
        if let Some((_, a)) = caret {
            let mut a = self.to(a);
            a.w = a.w.max(1.0);
            fill(to, a, [0.0; 4], &Paint::Solid(color));
        }
    }

    fn decorate(&mut self, id: NodeId, to: &mut PixmapMut) {
        let n = &self.ui.nodes[&id];
        let (st, a) = (&n.style, self.to(n.area));
        let r = st.radius.map(|r| (r * self.s).min(a.w / 2.0).min(a.h / 2.0));
        if let Some(s) = st.shadow {
            shadow(to, a, r[0], s, self.s);
        }
        fill(to, a, r, &n.shown.1);
        let b = st.border.map(|w| if w > 0.0 { (w * self.s).round().max(1.0) } else { 0.0 });
        if b == [0.0; 4] {
            return;
        }
        if b.iter().all(|w| *w == b[0]) && st.border_color.iter().all(|c| *c == st.border_color[0]) {
            let half = b[0] / 2.0;
            let inner = Area::new(a.x + half, a.y + half, a.w - b[0], a.h - b[0]);
            if let Some(p) = path(inner, r.map(|r| (r - half).max(0.0))) {
                let stroke = Stroke { width: b[0], ..Default::default() };
                to.stroke_path(&p, &solid(n.shown.2), &stroke, Transform::identity(), None);
            }
            return;
        }
        let edges = [
            Area::new(a.x, a.y, a.w, b[0]),
            Area::new(a.x + a.w - b[1], a.y, b[1], a.h),
            Area::new(a.x, a.y + a.h - b[2], a.w, b[2]),
            Area::new(a.x, a.y, b[3], a.h),
        ];
        for (i, e) in edges.into_iter().enumerate() {
            if b[i] > 0.0 {
                fill(to, e, [0.0; 4], &Paint::Solid(st.border_color[i]));
            }
        }
    }
}

fn color(c: Color) -> tiny_skia::Color {
    let [r, g, b, a] = c.0;
    tiny_skia::Color::from_rgba8(r, g, b, a)
}

fn solid(c: Color) -> tiny_skia::Paint<'static> {
    let mut p = tiny_skia::Paint { anti_alias: true, ..Default::default() };
    p.set_color(color(c));
    p
}

fn path(a: Area, r: [f32; 4]) -> Option<tiny_skia::Path> {
    if a.is_empty() {
        return None;
    }
    let mut p = PathBuilder::new();
    let (x0, y0, x1, y1) = (a.x, a.y, a.x + a.w, a.y + a.h);
    // Distance of the control points of a quarter circle from its corner.
    let k = 1.0 - 0.552_284_8;
    p.move_to(x0 + r[0], y0);
    p.line_to(x1 - r[1], y0);
    p.cubic_to(x1 - r[1] * k, y0, x1, y0 + r[1] * k, x1, y0 + r[1]);
    p.line_to(x1, y1 - r[2]);
    p.cubic_to(x1, y1 - r[2] * k, x1 - r[2] * k, y1, x1 - r[2], y1);
    p.line_to(x0 + r[3], y1);
    p.cubic_to(x0 + r[3] * k, y1, x0, y1 - r[3] * k, x0, y1 - r[3]);
    p.line_to(x0, y0 + r[0]);
    p.cubic_to(x0, y0 + r[0] * k, x0 + r[0] * k, y0, x0 + r[0], y0);
    p.close();
    p.finish()
}

fn fill(to: &mut PixmapMut, a: Area, r: [f32; 4], with: &Paint) {
    let paint = match with {
        Paint::None => return,
        Paint::Solid(c) if c.0[3] == 0 => return,
        Paint::Solid(c) => solid(*c),
        Paint::Linear(angle, stops) => {
            let (sin, cos) = angle.to_radians().sin_cos();
            // As in CSS, the line is as long as it takes for the corners to get the first and last colour.
            let half = ((a.w * sin).abs() + (a.h * cos).abs()) / 2.0;
            let (cx, cy) = (a.x + a.w / 2.0, a.y + a.h / 2.0);
            let (p0, p1) = (Point::from_xy(cx - sin * half, cy + cos * half), Point::from_xy(cx + sin * half, cy - cos * half));
            let stops = stops.iter().map(|(at, c)| GradientStop::new(*at, color(*c))).collect();
            match LinearGradient::new(p0, p1, stops, SpreadMode::Pad, Transform::identity()) {
                Some(shader) => tiny_skia::Paint { shader, anti_alias: true, ..Default::default() },
                None => return,
            }
        }
    };
    if r == [0.0; 4] {
        if let Some(rect) = Rect::from_xywh(a.x, a.y, a.w, a.h) {
            to.fill_rect(rect, &paint, Transform::identity(), None);
        }
    } else if let Some(p) = path(a, r) {
        to.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), None);
    }
}

/// A soft edge worked out from the distance to the box, which looks like a blur and is much cheaper.
fn shadow(to: &mut PixmapMut, a: Area, radius: f32, s: css::Shadow, scale: f32) {
    let blur = (s.blur * scale).max(0.5);
    let a = Area::new(a.x + s.x * scale, a.y + s.y * scale, a.w, a.h).grow(s.spread * scale);
    let reach = a.grow(blur);
    let (w, h) = (to.width() as i32, to.height() as i32);
    let (x0, x1) = ((reach.x as i32).max(0), ((reach.x + reach.w).ceil() as i32).min(w));
    let (y0, y1) = ((reach.y as i32).max(0), ((reach.y + reach.h).ceil() as i32).min(h));
    let (cx, cy) = (a.x + a.w / 2.0, a.y + a.h / 2.0);
    let r = (radius + blur * 0.5).min(a.w / 2.0).min(a.h / 2.0);
    let c = s.color.0.map(|c| c as f32 / 255.0);
    let data = to.data_mut();
    for y in y0..y1 {
        for x in x0..x1 {
            let (dx, dy) = ((x as f32 + 0.5 - cx).abs() - a.w / 2.0 + r, (y as f32 + 0.5 - cy).abs() - a.h / 2.0 + r);
            let d = dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - r;
            let t = (0.5 - d / (2.0 * blur)).clamp(0.0, 1.0);
            let alpha = t * t * (3.0 - 2.0 * t) * c[3];
            if alpha <= 0.002 {
                continue;
            }
            let i = ((y * w + x) * 4) as usize;
            for k in 0..4 {
                let src = if k == 3 { alpha } else { c[k] * alpha } * 255.0;
                data[i + k] = (src + data[i + k] as f32 * (1.0 - alpha)).round().min(255.0) as u8;
            }
        }
    }
}

enum Image {
    Svg(Box<usvg::Tree>),
    Bitmap(Pixmap),
    Bad,
}

/// Images by the text of `src`: `icon:NAME`, or a hash that is fetched from the server.
#[derive(Default)]
pub struct Images {
    all: HashMap<String, Image>,
    wanted: HashSet<String>,
    asked: HashSet<String>,
    drawn: HashMap<(String, u32, u32, [u8; 4]), Pixmap>,
}

impl Images {
    pub fn wanted(&mut self) -> Vec<[u8; 32]> {
        let new: Vec<String> = self.wanted.drain().filter(|w| self.asked.insert(w.clone())).collect();
        new.iter().filter_map(|w| bytes(w)).collect()
    }

    pub fn arrived(&mut self, hash: [u8; 32], data: &[u8]) {
        let name: String = hash.iter().map(|b| format!("{b:02x}")).collect();
        self.all.insert(name, decode(data));
    }

    fn find(&mut self, src: &str) -> Option<&Image> {
        if !self.all.contains_key(src) {
            if let Some(i) = src.strip_prefix("icon:") {
                let i = icons::shape(i).unwrap_or(icons::shape("app")?);
                let svg = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" color="white" fill="none" stroke="currentColor" stroke-width="1.700" stroke-linecap="round" stroke-linejoin="round">{i}</svg>"#);
                self.all.insert(src.into(), decode(svg.as_bytes()));
            } else {
                if bytes(src).is_some() {
                    self.wanted.insert(src.into());
                }
                return None;
            }
        }
        self.all.get(src)
    }

    pub fn size(&mut self, src: &str) -> (f32, f32) {
        match self.find(src) {
            Some(Image::Svg(t)) => (t.size().width(), t.size().height()),
            Some(Image::Bitmap(p)) => (p.width() as f32, p.height() as f32),
            _ => (24.0, 24.0),
        }
    }

    fn draw(&mut self, to: &mut PixmapMut, src: &str, a: Area, c: Color) {
        if a.w < 1.0 || a.h < 1.0 || a.w > 4096.0 || a.h > 4096.0 {
            return;
        }
        let icon = src.starts_with("icon:");
        let key = (src.to_string(), a.w as u32, a.h as u32, if icon { c.0 } else { [0; 4] });
        if !self.drawn.contains_key(&key) {
            let Some(mut p) = Pixmap::new(a.w as u32, a.h as u32) else { return };
            match self.find(src) {
                Some(Image::Svg(t)) => {
                    let s = (a.w / t.size().width()).min(a.h / t.size().height());
                    let (x, y) = ((a.w - t.size().width() * s) / 2.0, (a.h - t.size().height() * s) / 2.0);
                    resvg::render(t, Transform::from_row(s, 0.0, 0.0, s, x, y), &mut p.as_mut());
                }
                Some(Image::Bitmap(b)) => {
                    let s = (a.w / b.width() as f32).min(a.h / b.height() as f32);
                    let (x, y) = ((a.w - b.width() as f32 * s) / 2.0, (a.h - b.height() as f32 * s) / 2.0);
                    let q = PixmapPaint { quality: tiny_skia::FilterQuality::Bicubic, ..Default::default() };
                    p.draw_pixmap(0, 0, b.as_ref(), &q, Transform::from_row(s, 0.0, 0.0, s, x, y), None);
                }
                _ => return,
            }
            if icon {
                // Drawn in white, so its alpha is what takes the colour.
                for px in p.data_mut().chunks_exact_mut(4) {
                    let al = px[3] as u32 * c.0[3] as u32 / 255;
                    for i in 0..3 {
                        px[i] = (c.0[i] as u32 * al / 255) as u8;
                    }
                    px[3] = al as u8;
                }
            }
            if self.drawn.len() > 500 {
                self.drawn.clear();
            }
            self.drawn.insert(key.clone(), p);
        }
        to.draw_pixmap(a.x as i32, a.y as i32, self.drawn[&key].as_ref(), &PixmapPaint::default(), Transform::identity(), None);
    }
}

fn bytes(hex: &str) -> Option<[u8; 32]> {
    if hex.len() != 64 || !hex.is_ascii() {
        return None;
    }
    let mut out = [0; 32];
    for (i, b) in out.iter_mut().enumerate() {
        *b = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(out)
}

fn decode(data: &[u8]) -> Image {
    if data.starts_with(b"\x89PNG") {
        return Pixmap::decode_png(data).map_or(Image::Bad, Image::Bitmap);
    }
    match usvg::Tree::from_data(data, &usvg::Options::default()) {
        Ok(t) => Image::Svg(Box::new(t)),
        Err(_) => Image::Bad,
    }
}

