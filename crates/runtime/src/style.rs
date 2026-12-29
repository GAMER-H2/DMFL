//! Which rules apply to a node, and what comes of them.

use dmfl_scene::css::{Display, *};
use taffy::prelude::*;

/// A node's final style. Fields up to `mono` come from the parent unless a rule sets them.
#[derive(Clone, Debug, PartialEq)]
pub struct Computed {
    pub color: Color,
    pub font_size: f32,
    pub weight: f32,
    pub italic: bool,
    pub mono: bool,
    pub line_height: f32,
    pub letter_spacing: f32,
    pub text_align: Align,
    pub nowrap: bool,
    pub ellipsis: bool,
    pub cursor: Cursor,
    pub pointer_events: bool,

    pub background: Paint,
    pub border: [f32; 4],
    pub border_color: [Color; 4],
    pub radius: [f32; 4],
    pub shadow: Option<Shadow>,
    pub opacity: f32,
    pub transform: Transform,
    pub transitions: Vec<Transition>,
    pub overflow: Overflow,
    pub z: i32,

    pub display: Display,
    pub column: bool,
    pub wrap: bool,
    pub justify: Option<Align>,
    pub items: Option<Align>,
    pub align_self: Option<Align>,
    pub grow: f32,
    pub shrink: f32,
    pub basis: Dim,
    pub size: [Dim; 2],
    pub min: [Dim; 2],
    pub max: [Dim; 2],
    pub margin: [Dim; 4],
    pub padding: [Dim; 4],
    pub inset: [Dim; 4],
    pub gap: [f32; 2],
    pub absolute: bool,
    pub columns: Option<Tracks>,
    pub rows: Option<Tracks>,
    pub span: u16,
}

const NONE: Color = Color([0; 4]);

impl Default for Computed {
    fn default() -> Self {
        Self {
            color: Color([230, 230, 230, 255]),
            font_size: 14.0,
            weight: 400.0,
            italic: false,
            mono: false,
            line_height: 1.4,
            letter_spacing: 0.0,
            text_align: Align::Start,
            nowrap: false,
            ellipsis: false,
            cursor: Cursor::Default,
            pointer_events: true,
            background: Paint::None,
            border: [0.0; 4],
            border_color: [NONE; 4],
            radius: [0.0; 4],
            shadow: None,
            opacity: 1.0,
            transform: Transform::default(),
            transitions: vec![],
            overflow: Overflow::Visible,
            z: 0,
            display: Display::Block,
            column: false,
            wrap: false,
            justify: None,
            items: None,
            align_self: None,
            grow: 0.0,
            shrink: 1.0,
            basis: Dim::Auto,
            size: [Dim::Auto; 2],
            min: [Dim::Auto; 2],
            max: [Dim::Auto; 2],
            margin: [Dim::Px(0.0); 4],
            padding: [Dim::Px(0.0); 4],
            inset: [Dim::Auto; 4],
            gap: [0.0; 2],
            absolute: false,
            columns: None,
            rows: None,
            span: 1,
        }
    }
}

impl Computed {
    pub fn inherit(parent: &Computed) -> Self {
        Self {
            color: parent.color,
            font_size: parent.font_size,
            weight: parent.weight,
            italic: parent.italic,
            mono: parent.mono,
            line_height: parent.line_height,
            letter_spacing: parent.letter_spacing,
            text_align: parent.text_align,
            nowrap: parent.nowrap,
            ellipsis: parent.ellipsis,
            cursor: parent.cursor,
            pointer_events: parent.pointer_events,
            ..Default::default()
        }
    }

    pub fn apply(&mut self, d: &Decl) {
        fn edges<T: Copy>(to: &mut [T; 4], bits: u8, v: T) {
            for (i, x) in to.iter_mut().enumerate() {
                if bits >> i & 1 == 1 {
                    *x = v;
                }
            }
        }
        match d.clone() {
            Decl::Display(v) => self.display = v,
            Decl::Column(v) => self.column = v,
            Decl::Wrap(v) => self.wrap = v,
            Decl::Justify(v) => self.justify = Some(v),
            Decl::AlignItems(v) => self.items = Some(v),
            Decl::AlignSelf(v) => self.align_self = Some(v),
            Decl::Grow(v) => self.grow = v,
            Decl::Shrink(v) => self.shrink = v,
            Decl::Basis(v) => self.basis = v,
            Decl::Width(v) => self.size[0] = v,
            Decl::Height(v) => self.size[1] = v,
            Decl::MinWidth(v) => self.min[0] = v,
            Decl::MinHeight(v) => self.min[1] = v,
            Decl::MaxWidth(v) => self.max[0] = v,
            Decl::MaxHeight(v) => self.max[1] = v,
            Decl::Margin(e, v) => edges(&mut self.margin, e, v),
            Decl::Padding(e, v) => edges(&mut self.padding, e, v),
            Decl::Inset(e, v) => edges(&mut self.inset, e, v),
            Decl::RowGap(v) => self.gap[1] = v,
            Decl::ColumnGap(v) => self.gap[0] = v,
            Decl::Absolute(v) => self.absolute = v,
            Decl::Columns(v) => self.columns = Some(v),
            Decl::Rows(v) => self.rows = Some(v),
            Decl::ColumnSpan(v) => self.span = v,
            Decl::Overflow(v) => self.overflow = v,
            Decl::Color(v) => self.color = v,
            Decl::Background(v) => self.background = v,
            Decl::BorderWidth(e, v) => edges(&mut self.border, e, v),
            Decl::BorderColor(e, v) => edges(&mut self.border_color, e, v),
            Decl::Radius(v) => self.radius = v,
            Decl::Shadow(v) => self.shadow = v,
            Decl::FontSize(v) => self.font_size = v.clamp(1.0, 400.0),
            Decl::FontWeight(v) => self.weight = v,
            Decl::Mono(v) => self.mono = v,
            Decl::Italic(v) => self.italic = v,
            Decl::LineHeight(v) => self.line_height = v,
            Decl::LetterSpacing(v) => self.letter_spacing = v,
            Decl::TextAlign(v) => self.text_align = v,
            Decl::NoWrap(v) => self.nowrap = v,
            Decl::Ellipsis(v) => self.ellipsis = v,
            Decl::Opacity(v) => self.opacity = v,
            Decl::Transform(v) => self.transform = v,
            Decl::Transition(v) => self.transitions = v,
            Decl::Cursor(v) => self.cursor = v,
            Decl::PointerEvents(v) => self.pointer_events = v,
            Decl::ZIndex(v) => self.z = v,
        }
    }

    pub fn transition(&self, what: Animated) -> Option<Transition> {
        self.transitions.iter().rev().find(|t| t.what == what || t.what == Animated::All).filter(|t| t.ms > 0.0).copied()
    }

    /// Whether opacity and position can change without drawing again, because the compositor owns them.
    pub fn composited(&self) -> bool {
        self.opacity < 1.0 || self.transform != Transform::default() || self.transition(Animated::Opacity).is_some() || self.transition(Animated::Transform).is_some()
    }

    pub fn text_differs(&self, o: &Computed) -> bool {
        (self.font_size, self.weight, self.italic, self.mono, self.line_height, self.letter_spacing, self.nowrap, self.ellipsis)
            != (o.font_size, o.weight, o.italic, o.mono, o.line_height, o.letter_spacing, o.nowrap, o.ellipsis)
    }

    pub fn taffy(&self) -> taffy::Style {
        let lpa = |d: Dim| match d {
            Dim::Px(v) => LengthPercentageAuto::length(v),
            Dim::Pct(v) => LengthPercentageAuto::percent(v),
            Dim::Auto => LengthPercentageAuto::auto(),
        };
        let dim = |d: Dim| match d {
            Dim::Px(v) => Dimension::length(v),
            Dim::Pct(v) => Dimension::percent(v),
            Dim::Auto => Dimension::auto(),
        };
        let lp = |d: Dim| match d {
            Dim::Px(v) => LengthPercentage::length(v),
            Dim::Pct(v) => LengthPercentage::percent(v),
            Dim::Auto => LengthPercentage::length(0.0),
        };
        let items = |a: Align| match a {
            Align::Start => AlignItems::START,
            Align::Center => AlignItems::CENTER,
            Align::End => AlignItems::END,
            _ => AlignItems::STRETCH,
        };
        let content = |a: Align| match a {
            Align::Start => AlignContent::START,
            Align::Center => AlignContent::CENTER,
            Align::End => AlignContent::END,
            Align::Stretch => AlignContent::STRETCH,
            Align::Between => AlignContent::SPACE_BETWEEN,
            Align::Around => AlignContent::SPACE_AROUND,
            Align::Evenly => AlignContent::SPACE_EVENLY,
        };
        let track = |t: Track| -> TrackSizingFunction {
            match t {
                Track::Px(v) => length(v),
                Track::Pct(v) => percent(v),
                Track::Fr(v) => minmax(MinTrackSizingFunction::length(0.0), MaxTrackSizingFunction::fr(v)),
                Track::Auto => auto(),
                Track::MinFr(a, b) => minmax(MinTrackSizingFunction::length(a), MaxTrackSizingFunction::fr(b)),
            }
        };
        let tracks = |t: &Option<Tracks>| match t {
            None => vec![],
            Some(Tracks::List(l)) => l.iter().map(|t| GridTemplateComponent::Single(track(*t))).collect(),
            Some(Tracks::Fill(t)) => vec![repeat("auto-fill", vec![track(*t)])],
        };
        let scrolls = self.overflow != Overflow::Visible;
        let overflow = if scrolls { taffy::Overflow::Hidden } else { taffy::Overflow::Visible };
        taffy::Style {
            display: match self.display {
                Display::Block => taffy::Display::Block,
                Display::Flex => taffy::Display::Flex,
                Display::Grid => taffy::Display::Grid,
                Display::None => taffy::Display::None,
            },
            box_sizing: taffy::BoxSizing::BorderBox,
            overflow: taffy::Point { x: overflow, y: overflow },
            position: if self.absolute { taffy::Position::Absolute } else { taffy::Position::Relative },
            inset: rect(self.inset.map(lpa)),
            size: Size { width: dim(self.size[0]), height: dim(self.size[1]) },
            min_size: Size { width: lpa(self.min[0]), height: lpa(self.min[1]) },
            max_size: Size { width: lpa(self.max[0]), height: lpa(self.max[1]) },
            margin: rect(self.margin.map(lpa)),
            padding: rect(self.padding.map(lp)),
            border: rect(self.border.map(|w| LengthPercentage::length(w))),
            align_items: self.items.map(items).unwrap_or_default(),
            align_self: self.align_self.map(items),
            justify_content: self.justify.map(content).unwrap_or_default(),
            gap: Size { width: LengthPercentage::length(self.gap[0]), height: LengthPercentage::length(self.gap[1]) },
            flex_direction: if self.column { FlexDirection::Column } else { FlexDirection::Row },
            flex_wrap: if self.wrap { FlexWrap::Wrap } else { FlexWrap::NoWrap },
            flex_basis: dim(self.basis),
            flex_grow: self.grow,
            flex_shrink: self.shrink,
            grid_template_columns: tracks(&self.columns),
            grid_template_rows: tracks(&self.rows),
            grid_column: if self.span > 1 { Line { start: span(self.span), end: auto() } } else { Line::default() },
            ..Default::default()
        }
    }
}

/// From top, right, bottom, left.
fn rect<T: Copy>(v: [T; 4]) -> Rect<T> {
    Rect { top: v[0], right: v[1], bottom: v[2], left: v[3] }
}

/// What a selector looks at.
pub struct Subject<'a> {
    pub tag: &'a str,
    pub classes: &'a [String],
    pub states: u8,
}

fn fits(c: &Compound, s: &Subject, states: bool) -> bool {
    c.tag.as_deref().is_none_or(|t| t == s.tag) && (!states || c.states & !s.states == 0) && c.classes.iter().all(|c| s.classes.contains(c))
}

/// Whether a rule applies to the first of `chain`, which goes on with its ancestors.
pub fn matches(rule: &Rule, chain: &[Subject]) -> bool {
    fn from(sel: &[Compound], chain: &[Subject]) -> bool {
        let (Some((c, outer)), Some((s, up))) = (sel.split_last(), chain.split_first()) else { return sel.is_empty() };
        if !fits(c, s, true) {
            return false;
        }
        match outer.is_empty() {
            true => true,
            false if c.child => from(outer, up),
            false => (0..up.len()).any(|i| from(outer, &up[i..])),
        }
    }
    from(&rule.selector, chain)
}

/// Whether a change of `state` on this node can matter to any rule.
pub fn sensitive(rules: &[Rule], s: &Subject, state: u8) -> bool {
    rules.iter().flat_map(|r| &r.selector).any(|c| c.states & state != 0 && fits(c, s, false))
}
