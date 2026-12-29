//! Fonts, line breaking and glyphs.

use std::collections::HashMap;

use dmfl_scene::css::{Align, Color};
use parley::{
    Alignment, AlignmentOptions, FontContext, FontFamily, FontFamilyName, FontStyle, FontWeight, GenericFamily, Layout, LayoutContext, LineHeight, OverflowWrap,
    PositionedLayoutItem, StyleProperty, TextWrapMode,
};
use swash::{
    FontRef,
    scale::{Render, ScaleContext, Source, StrikeWith, image::Content},
    zeno::{Format, Vector},
};
use tiny_skia::PixmapMut;

use crate::style::Computed;

pub type Lines = Layout<()>;

#[derive(Hash, PartialEq, Eq, Clone)]
struct GlyphKey {
    font: (u64, u32),
    glyph: u32,
    size: u32,
    /// Quarter pixels to the right.
    sub: u8,
    bold: bool,
    slant: i8,
    coords: Vec<i16>,
}

struct Glyph {
    left: i32,
    top: i32,
    w: i32,
    h: i32,
    data: Vec<u8>,
    color: bool,
}

pub struct Fonts {
    fonts: FontContext,
    layouts: LayoutContext<()>,
    scale: ScaleContext,
    glyphs: HashMap<GlyphKey, Option<Glyph>>,
}

impl Default for Fonts {
    fn default() -> Self {
        Self { fonts: FontContext::new(), layouts: LayoutContext::new(), scale: ScaleContext::new(), glyphs: HashMap::new() }
    }
}

impl Fonts {
    /// Shapes a text. Lines are broken later, as often as needed.
    pub fn shape(&mut self, text: &str, s: &Computed, wrap: bool) -> Lines {
        let mut b = self.layouts.ranged_builder(&mut self.fonts, text, 1.0, false);
        let ui = [FontFamilyName::named("Inter"), FontFamilyName::Generic(GenericFamily::SansSerif)];
        let mono = [FontFamilyName::named("JetBrains Mono"), FontFamilyName::named("DejaVu Sans Mono"), FontFamilyName::Generic(GenericFamily::Monospace)];
        b.push_default(StyleProperty::FontFamily(FontFamily::List(if s.mono { mono.to_vec().into() } else { ui.to_vec().into() })));
        b.push_default(StyleProperty::FontSize(s.font_size));
        b.push_default(StyleProperty::FontWeight(FontWeight::new(s.weight)));
        b.push_default(StyleProperty::FontStyle(if s.italic { FontStyle::Italic } else { FontStyle::Normal }));
        b.push_default(StyleProperty::LineHeight(LineHeight::FontSizeRelative(s.line_height)));
        b.push_default(StyleProperty::LetterSpacing(s.letter_spacing));
        b.push_default(StyleProperty::OverflowWrap(OverflowWrap::Anywhere));
        if !wrap {
            b.push_default(StyleProperty::TextWrapMode(TextWrapMode::NoWrap));
        }
        let mut l = b.build(text);
        l.break_all_lines(None);
        l
    }

    /// The longest start of a text that fits a width, with an ellipsis.
    pub fn shorten(&mut self, text: &str, s: &Computed, width: f32) -> Lines {
        let cuts: Vec<usize> = text.char_indices().map(|(i, _)| i).collect();
        let (mut lo, mut hi) = (0, cuts.len());
        // The first guess is usually close, since shaping is the slow part.
        let full = self.shape(text, s, false).width().max(1.0);
        let mut mid = (width / full * cuts.len() as f32) as usize;
        let mut best = self.shape("…", s, false);
        while lo < hi {
            mid = mid.clamp(lo, hi - 1);
            let l = self.shape(&format!("{}…", text[..cuts[mid]].trim_end()), s, false);
            if l.width() <= width {
                best = l;
                lo = mid + 1;
                mid = (lo + hi).div_ceil(2).min(lo + 2);
            } else {
                hi = mid;
                mid = ((lo + hi) / 2).max(hi.saturating_sub(2));
            }
        }
        best
    }

    /// Draws lines with their top left corner at `x`, `y`, in pixels of the target. `scale` is pixels per unit.
    #[allow(clippy::too_many_arguments)]
    pub fn draw(&mut self, to: &mut PixmapMut, lines: &Lines, x: f32, y: f32, scale: f32, color: Color) {
        let h = to.height() as f32;
        for line in lines.lines() {
            let m = line.metrics();
            let (top, bottom) = (y + m.block_min_coord * scale, y + m.block_max_coord * scale);
            if bottom < -8.0 || top > h + 8.0 {
                continue;
            }
            for item in line.items() {
                if let PositionedLayoutItem::GlyphRun(run) = item {
                    self.run(to, &run, x, y, scale, color);
                }
            }
        }
    }

    fn run(&mut self, to: &mut PixmapMut, run: &parley::GlyphRun<'_, ()>, x: f32, y: f32, scale: f32, color: Color) {
        let r = run.run();
        let font = r.font();
        let Some(face) = FontRef::from_index(font.data.data(), font.index as usize) else { return };
        let size = r.font_size() * scale;
        let syn = r.synthesis();
        let coords: Vec<i16> = r.normalized_coords().iter().map(|c| c.to_bits()).collect();
        for g in run.positioned_glyphs() {
            let (gx, gy) = (x + g.x * scale, (y + g.y * scale).round());
            if gx < -size * 2.0 || gx > to.width() as f32 + size {
                continue;
            }
            let sub = ((gx.fract() + 1.0).fract() * 4.0) as u8;
            let key = GlyphKey {
                font: (font.data.id(), font.index),
                glyph: g.id,
                size: size.to_bits(),
                sub,
                bold: syn.embolden(),
                slant: syn.skew().unwrap_or(0.0) as i8,
                coords: coords.clone(),
            };
            if self.glyphs.len() > 20_000 {
                self.glyphs.clear();
            }
            let scale_cx = &mut self.scale;
            let glyph = self.glyphs.entry(key).or_insert_with_key(|k| {
                let mut s = scale_cx.builder(face).size(size).hint(true).normalized_coords(k.coords.iter().copied()).build();
                let sources = [Source::ColorOutline(0), Source::ColorBitmap(StrikeWith::BestFit), Source::Outline];
                let mut r = Render::new(&sources);
                r.format(Format::Alpha).offset(Vector::new(k.sub as f32 / 4.0, 0.0));
                if k.bold {
                    r.embolden(size / 30.0);
                }
                if k.slant != 0 {
                    r.transform(Some(swash::zeno::Transform::skew(swash::zeno::Angle::from_degrees(k.slant as f32), swash::zeno::Angle::ZERO)));
                }
                let i = r.render(&mut s, k.glyph as u16)?;
                let p = i.placement;
                Some(Glyph { left: p.left, top: p.top, w: p.width as i32, h: p.height as i32, data: i.data, color: i.content == Content::Color })
            });
            if let Some(g) = glyph {
                blend(to, g, gx.floor() as i32 + g.left, gy as i32 - g.top, color);
            }
        }
    }
}

fn blend(to: &mut PixmapMut, g: &Glyph, x: i32, y: i32, color: Color) {
    let (w, h) = (to.width() as i32, to.height() as i32);
    let (x0, x1) = (x.max(0), (x + g.w).min(w));
    let [r, gr, b, a] = color.0.map(|c| c as u32);
    let data = to.data_mut();
    let div = |v: u32| (v + 127) / 255;
    for py in y.max(0)..(y + g.h).min(h) {
        for px in x0..x1 {
            let s = ((py - y) * g.w + px - x) as usize;
            let d = ((py * w + px) * 4) as usize;
            let (src, alpha) = if g.color {
                let p = &g.data[s * 4..s * 4 + 4];
                let al = p[3] as u32;
                ([p[0] as u32 * al / 255, p[1] as u32 * al / 255, p[2] as u32 * al / 255], al)
            } else {
                let m = div(g.data[s] as u32 * a);
                if m == 0 {
                    continue;
                }
                ([div(r * m), div(gr * m), div(b * m)], m)
            };
            for (i, s) in src.iter().enumerate() {
                data[d + i] = (s + div(data[d + i] as u32 * (255 - alpha))).min(255) as u8;
            }
            data[d + 3] = (alpha + div(data[d + 3] as u32 * (255 - alpha))).min(255) as u8;
        }
    }
}

pub fn align(l: &mut Lines, a: Align) {
    let a = match a {
        Align::Center => Alignment::Center,
        Align::End => Alignment::Right,
        _ => Alignment::Left,
    };
    l.set_alignment(a, AlignmentOptions::default());
}
