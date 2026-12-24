//! Minimal vector text rendering.
//!
//! Glyph outlines from an embedded font are converted to `tiny-skia` paths and
//! filled directly, so text is crisp at any size and needs no system fonts.
//! There is no shaping or kerning: this is meant for short, widely-tracked labels
//! such as the date line, not for paragraphs.

use tiny_skia::{FillRule, Paint, PathBuilder, Pixmap, Transform};
use ttf_parser::{Face, OutlineBuilder};

static FONT_BYTES: &[u8] = include_bytes!("../assets/fonts/JetBrainsMonoNL-Light.ttf");

/// Horizontal anchor for [`draw`].
#[derive(Clone, Copy)]
pub enum Anchor {
    Center,
    Right,
}

/// Visual options for [`draw`].
pub struct TextStyle<'a> {
    pub size: f32,
    pub tracking: f32,
    pub anchor: Anchor,
    pub paint: &'a Paint<'a>,
}

/// The embedded font. Parsing is cheap (tables are read lazily).
pub fn font() -> Face<'static> {
    Face::parse(FONT_BYTES, 0).expect("embedded font is valid")
}

/// Cap height as a fraction of the font size.
pub fn cap_ratio(face: &Face) -> f32 {
    face.capital_height().map_or(0.7, |c| c as f32 / face.units_per_em() as f32)
}

fn advance(face: &Face, ch: char, scale: f32) -> f32 {
    match face.glyph_index(ch).and_then(|g| face.glyph_hor_advance(g)) {
        Some(a) => a as f32 * scale,
        None => 0.5 * face.units_per_em() as f32 * scale,
    }
}

/// Width of `text` in pixels at `size` px with `tracking` (extra spacing in em).
pub fn measure(face: &Face, text: &str, size: f32, tracking: f32) -> f32 {
    let scale = size / face.units_per_em() as f32;
    let n = text.chars().count();
    let mut width: f32 = text.chars().map(|c| advance(face, c, scale)).sum();
    if n > 1 {
        width += tracking * size * (n - 1) as f32;
    }
    width
}

struct Outline<'a> {
    pb: &'a mut PathBuilder,
    ox: f32,
    oy: f32,
    scale: f32,
}

impl Outline<'_> {
    fn p(&self, x: f32, y: f32) -> (f32, f32) {
        (self.ox + x * self.scale, self.oy - y * self.scale) // font y axis points up
    }
}

impl OutlineBuilder for Outline<'_> {
    fn move_to(&mut self, x: f32, y: f32) {
        let (x, y) = self.p(x, y);
        self.pb.move_to(x, y);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        let (x, y) = self.p(x, y);
        self.pb.line_to(x, y);
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        let (x1, y1) = self.p(x1, y1);
        let (x, y) = self.p(x, y);
        self.pb.quad_to(x1, y1, x, y);
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        let (x1, y1) = self.p(x1, y1);
        let (x2, y2) = self.p(x2, y2);
        let (x, y) = self.p(x, y);
        self.pb.cubic_to(x1, y1, x2, y2, x, y);
    }
    fn close(&mut self) {
        self.pb.close();
    }
}

/// Draw `text` with its baseline at `pos.1` and horizontal position `pos.0`.
pub fn draw(pm: &mut Pixmap, face: &Face, text: &str, pos: (f32, f32), style: &TextStyle<'_>) {
    if text.is_empty() {
        return;
    }
    let scale = style.size / face.units_per_em() as f32;
    let width = measure(face, text, style.size, style.tracking);
    let mut pen = match style.anchor {
        Anchor::Center => pos.0 - width / 2.0,
        Anchor::Right => pos.0 - width,
    };

    let mut pb = PathBuilder::new();
    for ch in text.chars() {
        if let Some(gid) = face.glyph_index(ch) {
            let mut outline = Outline { pb: &mut pb, ox: pen, oy: pos.1, scale };
            face.outline_glyph(gid, &mut outline);
        }
        pen += advance(face, ch, scale) + style.tracking * style.size;
    }
    if let Some(path) = pb.finish() {
        pm.fill_path(&path, style.paint, FillRule::Winding, Transform::identity(), None);
    }
}
