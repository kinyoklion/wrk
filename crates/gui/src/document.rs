//! Document tabs: markdown typeset natively. The TUI lays markdown out in
//! cells; a window can do better, so this parses the tab's source with the
//! same CommonMark/GFM parser (pulldown-cmark) and draws real headings,
//! proportional prose, syntax-highlighted code (wrk-markdown's syntect setup,
//! with a light theme for the light appearance), tables, task lists, images,
//! and Mermaid diagrams through carcimaid, rasterized by wrk-markdown's resvg
//! pipeline with its bundled font.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AnyElement, Bounds, ClickEvent, Context, Font, FontFeatures, FontStyle, FontWeight, Hsla,
    InteractiveText, MouseButton, ObjectFit, Pixels, RenderImage, ScrollHandle, SharedString,
    StrikethroughStyle, StyledText, TextRun, UnderlineStyle, Window, div, img, point, prelude::*,
    px, relative,
};
use pulldown_cmark::{Alignment, CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};
use wrk::Tab;
use wrk_markdown::image_crate::{RgbaImage, imageops};
use wrk_markdown::{DiagramBackend, DiagramCtx, DiagramOutput, ImageSource, MdTheme};

use crate::theme::{MONO_FONT, Panel, Theme, UI_FONT, rgb_hsla};
use crate::workspace::Workspace;

/// Raster size of SVGs and diagrams relative to their intrinsic size, so they
/// stay sharp on high-density displays.
const SVG_SCALE: f32 = 2.0;
const MAX_WIDTH: f32 = 860.0;

#[derive(Clone, Debug, Default, PartialEq)]
struct Span {
    text: String,
    bold: bool,
    italic: bool,
    code: bool,
    strike: bool,
    link: Option<String>,
}

#[derive(Clone)]
pub struct Picture {
    /// Full resolution, for the zoom viewer.
    pub image: Arc<RenderImage>,
    /// Natural logical size.
    pub width: f32,
    pub height: f32,
    source: Arc<PictureSource>,
    /// The last copy made for a smaller on-screen width.
    fitted: Rc<RefCell<Option<Fitted>>>,
}

/// A picture remade for a smaller width: (pixel width, image).
type Fitted = (u32, Arc<RenderImage>);

enum PictureSource {
    Svg(ImageSource),
    /// Decoded pixels, already in GPUI's BGRA order.
    Raster(RgbaImage),
}

impl Picture {
    /// Diagrams and other vector pictures shrink to fit the column only this
    /// far: below it their hairlines fade out and their labels get too small
    /// to read, so a wider one scrolls sideways instead.
    const MIN_VECTOR_SCALE: f32 = 0.8;

    /// How wide to draw the picture in a column `column` wide.
    pub fn shown_width(&self, column: f32) -> f32 {
        let fit = self.width.min(column);
        match &*self.source {
            PictureSource::Svg(_) => fit.max(self.width * Self::MIN_VECTOR_SCALE),
            PictureSource::Raster(_) => fit,
        }
    }

    /// The image to draw `logical` pixels wide on a display of `scale`.
    ///
    /// The GPU shrinks a texture without mipmaps, so a large picture drawn
    /// small loses its thin lines (a diagram's edges vanish). Below its full
    /// size a picture is therefore made again at the size it is shown: an SVG
    /// is rasterized at that scale, a raster image is filtered down. Widths
    /// are rounded to 8 px steps so resizing the window doesn't redo it for
    /// every pixel.
    pub fn at(&self, logical: f32, scale: f32) -> Arc<RenderImage> {
        let full = self.image.size(0).width.0.max(1) as u32;
        let want = ((logical * scale).round().max(1.0)) as u32;
        if want as f32 >= full as f32 * 0.92 {
            return self.image.clone();
        }
        let bucket = want.div_ceil(8) * 8;
        if let Some((w, image)) = &*self.fitted.borrow()
            && *w == bucket
        {
            return image.clone();
        }
        let made = match &*self.source {
            PictureSource::Svg(src) => wrk_markdown::load_image(src, bucket as f32 / self.width)
                .ok()
                .map(|i| render_image(bgra(i.to_rgba8()))),
            PictureSource::Raster(pixels) => {
                let h = (pixels.height() as u64 * bucket as u64 / pixels.width().max(1) as u64)
                    .max(1) as u32;
                Some(render_image(imageops::resize(
                    pixels,
                    bucket,
                    h,
                    imageops::FilterType::Triangle,
                )))
            }
        };
        match made {
            Some(image) => {
                let image = Arc::new(image);
                *self.fitted.borrow_mut() = Some((bucket, image.clone()));
                image
            }
            None => self.image.clone(),
        }
    }
}

#[derive(Clone)]
enum Block {
    Heading(u8, Vec<Span>),
    Paragraph(Vec<Span>),
    Code {
        lang: String,
        lines: Vec<Vec<(String, Option<Hsla>)>>,
    },
    Quote(Vec<Block>),
    List {
        start: Option<u64>,
        items: Vec<(Option<bool>, Vec<Block>)>,
    },
    Table {
        aligns: Vec<Alignment>,
        head: Vec<Vec<Span>>,
        rows: Vec<Vec<Vec<Span>>>,
        /// Each column's measured widths, made at the first render.
        measured: Rc<RefCell<Option<Vec<ColumnWidth>>>>,
    },
    Rule,
    Image {
        alt: String,
        picture: Result<Picture, String>,
    },
}

/// One document's parsed blocks and scroll position.
pub struct DocEntry {
    key: u64,
    blocks: Rc<Vec<Block>>,
    pub scroll: ScrollHandle,
}

#[derive(Default)]
pub struct DocCache {
    entries: HashMap<PathBuf, DocEntry>,
    /// Where the text column was last laid out: pictures are made for its
    /// width.
    column: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// The column width pictures were last made for.
    column_used: Cell<f32>,
    /// The link under the pointer: its document, paragraph and link index.
    /// Only that link is underlined.
    hovered_link: Option<(PathBuf, LinkId)>,
}

/// A link in a typeset document: its paragraph's number in render order and
/// its index among that paragraph's links.
type LinkId = (usize, usize);

impl DocCache {
    /// Forget every parse (the appearance changed: diagrams and code are
    /// themed by it). Scroll positions survive.
    pub fn clear(&mut self) {
        for e in self.entries.values_mut() {
            e.key = 0;
        }
    }

    fn get(&mut self, path: &Path, source: &str, dark: bool, opaque: bool) -> &DocEntry {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        source.hash(&mut h);
        dark.hash(&mut h);
        opaque.hash(&mut h);
        let key = h.finish() | 1;
        let entry = self
            .entries
            .entry(path.to_path_buf())
            .or_insert_with(|| DocEntry {
                key: 0,
                blocks: Rc::new(Vec::new()),
                scroll: ScrollHandle::new(),
            });
        if entry.key != key {
            let base = path.parent().map(Path::to_path_buf);
            entry.blocks = Rc::new(parse(source, base.as_deref(), dark, opaque));
            entry.key = key;
        }
        entry
    }

    /// The hovered link in this document, if any.
    fn hovered_link(&self, path: &Path) -> Option<LinkId> {
        self.hovered_link
            .as_ref()
            .filter(|(p, _)| p == path)
            .map(|(_, id)| *id)
    }

    /// Record which link of this document's paragraph `paragraph` is under
    /// the pointer (`None`: none of them). Returns whether that changed.
    fn hover_link(&mut self, path: &Path, paragraph: usize, link: Option<usize>) -> bool {
        let before = self.hovered_link.clone();
        match link {
            Some(l) => self.hovered_link = Some((path.to_path_buf(), (paragraph, l))),
            None => {
                if self.hovered_link(path).is_some_and(|(p, _)| p == paragraph) {
                    self.hovered_link = None;
                }
            }
        }
        before != self.hovered_link
    }

    pub fn scroll(&self, path: &Path) -> Option<&ScrollHandle> {
        self.entries.get(path).map(|e| &e.scroll)
    }

    /// The text column changed width since pictures were last sized for it.
    pub fn column_changed(&self) -> bool {
        self.column
            .get()
            .is_some_and(|b| (f32::from(b.size.width) - self.column_used.get()).abs() >= 1.0)
    }

    /// The width to fit pictures to this frame (the column's last laid-out
    /// width; the widest it can be before the first layout).
    fn column_width(&self) -> f32 {
        let width = self
            .column
            .get()
            .map_or(MAX_WIDTH, |b| f32::from(b.size.width));
        self.column_used.set(width);
        width
    }
}

// ------------------------------------------------------------------- parse

struct Builder<'a> {
    base: Option<&'a Path>,
    dark: bool,
    opaque: bool,
    /// Open containers: each collects the blocks inside it.
    stack: Vec<Container>,
    spans: Vec<Span>,
    style: Span,
    link: Vec<String>,
    code: Option<(String, String)>,
    image: Option<(String, String)>,
    table: Option<TableBuild>,
    heading: Option<u8>,
}

enum Container {
    Root(Vec<Block>),
    Quote(Vec<Block>),
    List(Option<u64>, Vec<(Option<bool>, Vec<Block>)>),
    Item(Option<bool>, Vec<Block>),
}

impl Container {
    fn blocks(&mut self) -> &mut Vec<Block> {
        match self {
            Container::Root(b) | Container::Quote(b) | Container::Item(_, b) => b,
            Container::List(..) => unreachable!("blocks go into list items"),
        }
    }
}

#[derive(Default)]
struct TableBuild {
    aligns: Vec<Alignment>,
    head: Vec<Vec<Span>>,
    rows: Vec<Vec<Vec<Span>>>,
    in_head: bool,
}

fn parse(source: &str, base: Option<&Path>, dark: bool, opaque: bool) -> Vec<Block> {
    let mut b = Builder {
        base,
        dark,
        opaque,
        stack: vec![Container::Root(Vec::new())],
        spans: Vec::new(),
        style: Span::default(),
        link: Vec::new(),
        code: None,
        image: None,
        table: None,
        heading: None,
    };
    let options = Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_FOOTNOTES;
    for event in Parser::new_ext(source, options) {
        b.event(event);
    }
    b.flush_paragraph();
    match b.stack.into_iter().next() {
        Some(Container::Root(blocks)) => blocks,
        _ => Vec::new(),
    }
}

impl Builder<'_> {
    fn push_block(&mut self, block: Block) {
        if let Some(top) = self.stack.last_mut() {
            if let Container::List(_, items) = top {
                // Loose text directly in a list: give it an item.
                items.push((None, vec![block]));
            } else {
                top.blocks().push(block);
            }
        }
    }

    fn text(&mut self, text: &str) {
        if let Some((_, alt)) = self.image.as_mut() {
            alt.push_str(text);
            return;
        }
        if let Some((_, code)) = self.code.as_mut() {
            code.push_str(text);
            return;
        }
        let mut span = self.style.clone();
        span.text = text.to_string();
        span.link = self.link.last().cloned();
        match self.spans.last_mut() {
            Some(last)
                if Span {
                    text: String::new(),
                    ..last.clone()
                } == Span {
                    text: String::new(),
                    ..span.clone()
                } =>
            {
                last.text.push_str(text)
            }
            _ => self.spans.push(span),
        }
    }

    fn flush_paragraph(&mut self) {
        if self.spans.iter().all(|s| s.text.trim().is_empty()) {
            self.spans.clear();
            return;
        }
        let spans = std::mem::take(&mut self.spans);
        self.push_block(Block::Paragraph(spans));
    }

    fn event(&mut self, event: Event) {
        match event {
            Event::Start(tag) => self.start(tag),
            Event::End(tag) => self.end(tag),
            Event::Text(t) => self.text(&t),
            Event::Code(t) => {
                let saved = self.style.code;
                self.style.code = true;
                self.text(&t);
                self.style.code = saved;
            }
            Event::SoftBreak => self.text(" "),
            Event::HardBreak => self.text("\n"),
            Event::Rule => {
                self.flush_paragraph();
                self.push_block(Block::Rule);
            }
            Event::TaskListMarker(done) => {
                if let Some(Container::Item(check, _)) = self.stack.last_mut() {
                    *check = Some(done);
                }
            }
            Event::Html(html) | Event::InlineHtml(html) => {
                // Shown as written, quietly.
                let saved = self.style.code;
                self.style.code = true;
                self.text(html.trim_end());
                self.style.code = saved;
            }
            Event::FootnoteReference(name) => self.text(&format!("[{name}]")),
            _ => {}
        }
    }

    fn start(&mut self, tag: Tag) {
        match tag {
            Tag::Paragraph => self.flush_paragraph(),
            Tag::Heading { level, .. } => {
                self.flush_paragraph();
                self.heading = Some(match level {
                    HeadingLevel::H1 => 1,
                    HeadingLevel::H2 => 2,
                    HeadingLevel::H3 => 3,
                    HeadingLevel::H4 => 4,
                    HeadingLevel::H5 => 5,
                    HeadingLevel::H6 => 6,
                });
            }
            Tag::BlockQuote(_) => {
                self.flush_paragraph();
                self.stack.push(Container::Quote(Vec::new()));
            }
            Tag::CodeBlock(kind) => {
                self.flush_paragraph();
                let lang = match kind {
                    CodeBlockKind::Fenced(info) => info
                        .split_whitespace()
                        .next()
                        .unwrap_or_default()
                        .to_string(),
                    CodeBlockKind::Indented => String::new(),
                };
                self.code = Some((lang, String::new()));
            }
            Tag::List(start) => {
                self.flush_paragraph();
                self.stack.push(Container::List(start, Vec::new()));
            }
            Tag::Item => {
                self.flush_paragraph();
                self.stack.push(Container::Item(None, Vec::new()));
            }
            Tag::Emphasis => self.style.italic = true,
            Tag::Strong => self.style.bold = true,
            Tag::Strikethrough => self.style.strike = true,
            Tag::Link { dest_url, .. } => self.link.push(dest_url.to_string()),
            Tag::Image { dest_url, .. } => {
                self.image = Some((dest_url.to_string(), String::new()));
            }
            Tag::Table(aligns) => {
                self.flush_paragraph();
                self.table = Some(TableBuild {
                    aligns,
                    ..Default::default()
                });
            }
            Tag::TableHead => {
                if let Some(t) = self.table.as_mut() {
                    t.in_head = true;
                }
            }
            Tag::TableRow => {
                if let Some(t) = self.table.as_mut() {
                    t.rows.push(Vec::new());
                }
            }
            Tag::TableCell => self.spans.clear(),
            _ => {}
        }
    }

    fn end(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Paragraph => self.flush_paragraph(),
            TagEnd::Heading(_) => {
                let spans = std::mem::take(&mut self.spans);
                let level = self.heading.take().unwrap_or(1);
                self.push_block(Block::Heading(level, spans));
            }
            TagEnd::BlockQuote(_) => {
                self.flush_paragraph();
                if let Some(Container::Quote(blocks)) = self.stack.pop() {
                    self.push_block(Block::Quote(blocks));
                }
            }
            TagEnd::CodeBlock => {
                if let Some((lang, source)) = self.code.take() {
                    let block = self.code_block(lang, source);
                    self.push_block(block);
                }
            }
            TagEnd::List(_) => {
                self.flush_paragraph();
                if let Some(Container::List(start, items)) = self.stack.pop() {
                    self.push_block(Block::List { start, items });
                }
            }
            TagEnd::Item => {
                self.flush_paragraph();
                if let Some(Container::Item(check, blocks)) = self.stack.pop()
                    && let Some(Container::List(_, items)) = self.stack.last_mut()
                {
                    items.push((check, blocks));
                }
            }
            TagEnd::Emphasis => self.style.italic = false,
            TagEnd::Strong => self.style.bold = false,
            TagEnd::Strikethrough => self.style.strike = false,
            TagEnd::Link => {
                self.link.pop();
            }
            TagEnd::Image => {
                if let Some((url, alt)) = self.image.take() {
                    // Images get a block of their own, splitting the paragraph.
                    self.flush_paragraph();
                    let picture = self.load_picture(&url);
                    self.push_block(Block::Image { alt, picture });
                }
            }
            TagEnd::TableCell => {
                let cell = std::mem::take(&mut self.spans);
                if let Some(t) = self.table.as_mut() {
                    if t.in_head {
                        t.head.push(cell);
                    } else if let Some(row) = t.rows.last_mut() {
                        row.push(cell);
                    }
                }
            }
            TagEnd::TableHead => {
                if let Some(t) = self.table.as_mut() {
                    t.in_head = false;
                }
            }
            TagEnd::Table => {
                if let Some(t) = self.table.take() {
                    self.push_block(Block::Table {
                        aligns: t.aligns,
                        head: t.head,
                        rows: t.rows,
                        measured: Rc::default(),
                    });
                }
            }
            _ => {}
        }
    }

    fn code_block(&self, lang: String, source: String) -> Block {
        if wrk_markdown::is_diagram_lang(&lang) {
            let ctx = DiagramCtx {
                prefers_dark: self.dark,
                opaque_background: self.opaque,
            };
            match wrk_markdown::CarcimaidBackend.render(&lang, &source, &MdTheme::default(), ctx) {
                DiagramOutput::Image(src) => {
                    return Block::Image {
                        alt: "diagram".into(),
                        picture: picture(&src, SVG_SCALE),
                    };
                }
                DiagramOutput::Lines(lines) => {
                    // A diagram that didn't parse: its source, with why.
                    let text: Vec<String> = lines
                        .iter()
                        .map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect())
                        .collect();
                    return plain_code(lang, &text.join("\n"));
                }
            }
        }
        match wrk_markdown::highlight_colored(&source, &lang, self.dark) {
            Some(lines) => Block::Code {
                lang,
                lines: lines
                    .into_iter()
                    .map(|l| {
                        l.into_iter()
                            .map(|(t, (r, g, b))| (t, Some(rgb_hsla(r, g, b))))
                            .collect()
                    })
                    .collect(),
            },
            None => plain_code(lang, &source),
        }
    }

    fn load_picture(&self, url: &str) -> Result<Picture, String> {
        if url.starts_with("http://") || url.starts_with("https://") {
            return Err(format!("not fetched: {url}"));
        }
        let path = PathBuf::from(url.strip_prefix("file://").unwrap_or(url));
        let path = match (path.is_relative(), self.base) {
            (true, Some(base)) => base.join(path),
            _ => path,
        };
        let scale = if is_svg(&path) { SVG_SCALE } else { 1.0 };
        picture(&ImageSource::Path(path), scale)
    }
}

fn plain_code(lang: String, source: &str) -> Block {
    Block::Code {
        lang,
        lines: source
            .trim_end_matches('\n')
            .lines()
            .map(|l| vec![(l.to_string(), None)])
            .collect(),
    }
}

/// Decode (or rasterize) an image into what GPUI draws: BGRA frames.
pub fn picture(source: &ImageSource, scale: f32) -> Result<Picture, String> {
    let pixels = bgra(wrk_markdown::load_image(source, scale)?.to_rgba8());
    let (w, h) = pixels.dimensions();
    let source = match source {
        ImageSource::Svg(_) => PictureSource::Svg(source.clone()),
        ImageSource::Path(p) if is_svg(p) => PictureSource::Svg(source.clone()),
        _ => PictureSource::Raster(pixels.clone()),
    };
    Ok(Picture {
        image: Arc::new(render_image(pixels)),
        width: w as f32 / scale,
        height: h as f32 / scale,
        source: Arc::new(source),
        fitted: Rc::default(),
    })
}

fn is_svg(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("svg"))
}

/// RGBA → the BGRA GPUI's image textures take.
fn bgra(mut pixels: RgbaImage) -> RgbaImage {
    for p in pixels.pixels_mut() {
        p.0.swap(0, 2);
    }
    pixels
}

fn render_image(pixels: RgbaImage) -> RenderImage {
    RenderImage::new(vec![wrk_markdown::image_crate::Frame::new(pixels)])
}

/// Make `d` scroll sideways only. gpui otherwise turns a vertical wheel over
/// it into sideways scrolling (while the page scrolls too); this way the
/// wheel scrolls the page, and a trackpad's sideways swipe or Shift+wheel
/// scrolls `d`.
fn scroll_sideways(mut d: gpui::Stateful<gpui::Div>) -> gpui::Stateful<gpui::Div> {
    d.style().restrict_scroll_to_axis = Some(true);
    d.overflow_x_scroll()
}

// ------------------------------------------------------------------ tables

/// Table text size, and each cell's horizontal padding (either side).
const TABLE_TEXT: f32 = 14.5;
const CELL_PAD: f32 = 10.0;
/// A column never needs to be wider than this to fit its longest word: a
/// longer one (a URL, a hash) breaks instead.
const MAX_WORD: f32 = 320.0;
/// A wrapping column's width when the table is too wide for its room.
const COMFORT: f32 = 240.0;

/// A table column's widths, padding included: `natural` fits its longest
/// cell on one line, `min` its longest word.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct ColumnWidth {
    natural: f32,
    min: f32,
}

fn table_columns(head: &[Vec<Span>], rows: &[Vec<Vec<Span>>]) -> usize {
    head.len().max(rows.iter().map(Vec::len).max().unwrap_or(0))
}

/// Lay a table's columns out in `available` pixels. Each column has three
/// widths: its natural one (longest cell on one line), a comfortable one (no
/// wider than natural, no narrower than its longest word, else about
/// [`COMFORT`]), and its minimum (its longest word). The table takes the
/// widest that fits, sharing out the room between two of them in proportion
/// to what each column wants; when even the minimums don't fit, it is laid
/// out at the comfortable widths and scrolls sideways, rather than wrapping
/// prose a word to a line.
fn column_widths(measured: &[ColumnWidth], cols: usize, available: f32) -> Vec<f32> {
    let get = |c: usize| {
        let m = measured.get(c).copied().unwrap_or_default();
        let min = m.min.max(CELL_PAD * 2.0 + 8.0);
        let natural = m.natural.max(min);
        (natural, natural.min(COMFORT.max(min)), min)
    };
    let natural: Vec<f32> = (0..cols).map(|c| get(c).0).collect();
    let comfort: Vec<f32> = (0..cols).map(|c| get(c).1).collect();
    let min: Vec<f32> = (0..cols).map(|c| get(c).2).collect();
    let sum = |w: &[f32]| w.iter().sum::<f32>();
    // Between `lo` and `hi`, filling `available` exactly.
    let share = |lo: &[f32], hi: &[f32]| -> Vec<f32> {
        let (l, h) = (sum(lo), sum(hi));
        let t = if h > l {
            (available - l) / (h - l)
        } else {
            0.0
        };
        lo.iter().zip(hi).map(|(a, b)| a + (b - a) * t).collect()
    };
    if sum(&natural) <= available {
        natural
    } else if sum(&comfort) <= available {
        share(&comfort, &natural)
    } else if sum(&min) <= available {
        share(&min, &comfort)
    } else {
        comfort
    }
}

/// Measure every table in `blocks` that hasn't been, with the window's text
/// system: each cell's text on one line, and its longest word.
fn measure_tables(blocks: &[Block], ink: &Ink, text: &gpui::WindowTextSystem) {
    for block in blocks {
        match block {
            Block::Quote(inner) => measure_tables(inner, ink, text),
            Block::List { items, .. } => {
                for (_, inner) in items {
                    measure_tables(inner, ink, text);
                }
            }
            Block::Table {
                head,
                rows,
                measured,
                ..
            } => {
                if measured.borrow().is_some() {
                    continue;
                }
                let mut widths = vec![ColumnWidth::default(); table_columns(head, rows)];
                let cells = head.iter().enumerate().map(|(c, s)| (c, s, true)).chain(
                    rows.iter()
                        .flat_map(|row| row.iter().enumerate().map(|(c, s)| (c, s, false))),
                );
                for (c, spans, header) in cells {
                    let (natural, word) = measure_cell(spans, ink, header, text);
                    let w = &mut widths[c];
                    // Rounded up, plus a pixel, so text measured to fit on a
                    // line isn't wrapped by a rounding difference.
                    w.natural = w.natural.max(natural.ceil() + 1.0 + CELL_PAD * 2.0);
                    w.min = w.min.max(word.min(MAX_WORD).ceil() + 1.0 + CELL_PAD * 2.0);
                }
                *measured.borrow_mut() = Some(widths);
            }
            _ => {}
        }
    }
}

/// A cell's width on one line, and its widest word.
fn measure_cell(
    spans: &[Span],
    ink: &Ink,
    header: bool,
    text: &gpui::WindowTextSystem,
) -> (f32, f32) {
    let (line, runs, _) = runs(spans, ink, header, None);
    if line.is_empty() {
        return (0.0, 0.0);
    }
    // One line: a hard break measures as a space (the same length).
    let line: SharedString = line.replace('\n', " ").into();
    let shaped = text.shape_line(line.clone(), px(TABLE_TEXT), &runs, None);
    let x = |i: usize| f32::from(shaped.x_for_index(i));
    let mut widest = 0.0f32;
    let mut start = None;
    for (i, ch) in line.char_indices().chain([(line.len(), ' ')]) {
        match (ch.is_whitespace(), start) {
            (true, Some(s)) => {
                widest = widest.max(x(i) - x(s));
                start = None;
            }
            (false, None) => start = Some(i),
            _ => {}
        }
    }
    (f32::from(shaped.width), widest)
}

// ------------------------------------------------------------------ render

struct Ink {
    text: Hsla,
    muted: Hsla,
    faint: Hsla,
    link: Hsla,
    code_bg: Hsla,
    edge: Hsla,
    /// The text column's width, and the display's scale: pictures are made
    /// for these.
    column: f32,
    scale: f32,
    /// The document, and its link under the pointer (underlined).
    doc: Rc<Path>,
    hovered_link: Option<LinkId>,
}

/// A paragraph's text, its styled runs, and its links (byte range → url).
type Runs = (SharedString, Vec<TextRun>, Vec<(Range<usize>, String)>);

/// Typeset a paragraph's spans. Links are drawn in the link color, and the
/// one at index `hovered` (if any) is underlined, so the pointer shows what a
/// click would follow. Neighboring spans of one link (`[a **b**](x)`) make
/// one link, underlined whole.
fn runs(spans: &[Span], ink: &Ink, base_bold: bool, hovered: Option<usize>) -> Runs {
    let mut text = String::new();
    let mut runs = Vec::new();
    let mut links: Vec<(Range<usize>, String)> = Vec::new();
    // Each run's link index, to underline the hovered one's runs.
    let mut run_links: Vec<Option<usize>> = Vec::new();
    for s in spans {
        if s.text.is_empty() {
            continue;
        }
        let start = text.len();
        text.push_str(&s.text);
        let color = if s.link.is_some() { ink.link } else { ink.text };
        runs.push(TextRun {
            len: s.text.len(),
            font: Font {
                family: if s.code {
                    MONO_FONT.into()
                } else {
                    UI_FONT.into()
                },
                features: FontFeatures::default(),
                fallbacks: None,
                weight: if s.bold || base_bold {
                    FontWeight::BOLD
                } else {
                    FontWeight::NORMAL
                },
                style: if s.italic {
                    FontStyle::Italic
                } else {
                    FontStyle::Normal
                },
            },
            color,
            background_color: s.code.then_some(ink.code_bg),
            underline: None,
            strikethrough: s.strike.then_some(StrikethroughStyle {
                thickness: px(1.0),
                color: Some(ink.muted),
            }),
        });
        run_links.push(s.link.as_ref().map(|link| {
            match links.last_mut() {
                Some((range, last)) if range.end == start && last == link => {
                    range.end = text.len();
                }
                _ => links.push((start..text.len(), link.clone())),
            }
            links.len() - 1
        }));
    }
    if let Some(h) = hovered {
        for (run, link) in runs.iter_mut().zip(run_links) {
            if link == Some(h) {
                run.underline = Some(UnderlineStyle {
                    thickness: px(1.0),
                    color: Some(ink.link),
                    wavy: false,
                });
            }
        }
    }
    (text.into(), runs, links)
}

impl Workspace {
    /// The shown document tab, typeset.
    pub fn render_document_pane(
        &mut self,
        theme: &Theme,
        focused: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(Tab::Markdown(md)) = self.app.active_session().and_then(|s| s.current()) else {
            return div().into_any_element();
        };
        let path = md.path.clone();
        let source = md.source.clone();
        let opaque = md.diagram_ctx.opaque_background;
        let entry = self.docs.get(&path, &source, theme.dark, opaque);
        let blocks = entry.blocks.clone();
        let scroll = entry.scroll.clone();
        let ink = Ink {
            text: theme.text,
            muted: theme.text_muted,
            faint: theme.text_faint,
            link: theme
                .terminal
                .indexed(if theme.dark { 12 } else { 4 }, &[None; 16]),
            code_bg: theme.code_bg,
            edge: theme.edge,
            column: self.docs.column_width(),
            scale: window.scale_factor(),
            hovered_link: self.docs.hovered_link(&path),
            doc: Rc::from(path.as_path()),
        };
        measure_tables(&blocks, &ink, window.text_system());
        let full_width = self.config.document_full_width;
        let column_probe = self.docs.column.clone();
        let base = path.parent().map(Path::to_path_buf);
        let mut counter = 0usize;
        let body: Vec<AnyElement> = blocks
            .iter()
            .map(|b| render_block(b, &ink, theme, base.as_deref(), &mut counter, cx))
            .collect();

        div()
            .id("document")
            .flex_1()
            .h_full()
            .min_w_0()
            .bg(theme.panel(Panel::Documents))
            .border_t_2()
            .border_color(if focused {
                theme.edge_focus
            } else {
                gpui::transparent_black()
            })
            .overflow_y_scroll()
            .track_scroll(&scroll)
            .map(|d| crate::scroll::even_out(d, scroll.clone()))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, e: &gpui::MouseDownEvent, _, cx| {
                    this.app.focus = wrk::pane::Focus::Claude;
                    if crate::platform::is_context_click(e) {
                        this.open_document_menu(e.position, cx);
                    }
                    cx.notify();
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, e: &gpui::MouseDownEvent, _, cx| {
                    this.open_document_menu(e.position, cx);
                }),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .px(px(32.0))
                    .py(px(28.0))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(14.0))
                            .w_full()
                            .when(!full_width, |d| d.max_w(px(MAX_WIDTH)))
                            .relative()
                            .child(crate::chrome::bounds_probe(column_probe))
                            .text_size(px(16.0))
                            .line_height(relative(1.55))
                            .children(body)
                            .child(
                                div()
                                    .pt(px(24.0))
                                    .text_size(px(12.0))
                                    .text_color(theme.text_faint)
                                    .child(format!(
                                        "{} · r reloads · b toggles diagram backgrounds · w {}",
                                        path.display(),
                                        if full_width {
                                            "page width"
                                        } else {
                                            "full width"
                                        }
                                    )),
                            ),
                    ),
            )
            .into_any_element()
    }

    /// Switch documents between filling their pane and a page-like column.
    pub fn toggle_document_width(&mut self, cx: &mut Context<Self>) {
        self.config.document_full_width = !self.config.document_full_width;
        self.save_config();
        cx.notify();
    }

    /// Scrolling and reload keys for the shown document. True when handled.
    pub fn document_key(&mut self, key: &str, typed: Option<&str>, cx: &mut Context<Self>) -> bool {
        let Some(Tab::Markdown(md)) = self.app.active_session_mut().and_then(|s| s.current_mut())
        else {
            return false;
        };
        let typed = typed.unwrap_or(key);
        let path = md.path.clone();
        match typed {
            "r" => {
                md.reload();
                cx.notify();
                return true;
            }
            "b" => {
                md.toggle_diagram_background();
                cx.notify();
                return true;
            }
            "w" => {
                self.toggle_document_width(cx);
                return true;
            }
            _ => {}
        }
        let Some(scroll) = self.docs.scroll(&path) else {
            return false;
        };
        let page = f32::from(scroll.bounds().size.height) * 0.9;
        let max = f32::from(scroll.max_offset().height);
        let y = -f32::from(scroll.offset().y);
        let to = match (key, typed) {
            ("down", _) | (_, "j") => y + 48.0,
            ("up", _) | (_, "k") => y - 48.0,
            ("pagedown", _) | ("space", _) | (_, "d") => y + page,
            ("pageup", _) | (_, "u") => y - page,
            ("home", _) | (_, "g") => 0.0,
            ("end", _) | (_, "G") => max,
            _ => return false,
        };
        scroll.set_offset(point(px(0.0), px(-to.clamp(0.0, max))));
        cx.notify();
        true
    }
}

fn paragraph(
    spans: &[Span],
    ink: &Ink,
    bold: bool,
    base: Option<&Path>,
    counter: &mut usize,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    *counter += 1;
    let id = *counter;
    let hovered = ink.hovered_link.filter(|(p, _)| *p == id).map(|(_, l)| l);
    let (text, runs, links) = runs(spans, ink, bold, hovered);
    let styled = StyledText::new(text).with_runs(runs);
    if links.is_empty() {
        return div().child(styled).into_any_element();
    }
    let ranges: Vec<Range<usize>> = links.iter().map(|(r, _)| r.clone()).collect();
    let targets: Vec<String> = links.into_iter().map(|(_, l)| l).collect();
    let base = base.map(Path::to_path_buf);
    let weak = cx.entity().downgrade();
    // Hovering: underline the link under the pointer. The text reports the
    // character under it while the pointer is over the text; the wrapper
    // reports leaving, which the text doesn't.
    let hover = {
        let weak = weak.clone();
        let doc = ink.doc.clone();
        move |link: Option<usize>, cx: &mut gpui::App| {
            let _ = weak.update(cx, |this, cx| {
                if this.docs.hover_link(&doc, id, link) {
                    cx.notify();
                }
            });
        }
    };
    let leave = hover.clone();
    let text_ranges = ranges.clone();
    let text = InteractiveText::new(("doc-text", id), styled)
        .on_hover(move |ix, _, _, cx| {
            let link = ix.and_then(|ix| text_ranges.iter().position(|r| r.contains(&ix)));
            hover(link, cx);
        })
        .on_click(ranges, move |i, _, cx| {
            let Some(target) = targets.get(i).cloned() else {
                return;
            };
            if target.contains("://") || target.starts_with("mailto:") {
                wrk::frontend::open_url(&target);
                return;
            }
            // A link to another file: open it as a document beside this one.
            let path = target.split('#').next().unwrap_or_default();
            if path.is_empty() {
                return;
            }
            let full = match &base {
                Some(b) => b.join(path),
                None => PathBuf::from(path),
            };
            let _ = weak.update(cx, |this, cx| {
                if let Some(project) = this.app.active_project_name.clone()
                    && let Err(e) = wrk::frontend::open_document(&mut this.app, &project, full)
                {
                    this.app.error = Some(e.to_string());
                }
                cx.notify();
            });
        });
    div()
        .id(("doc-links", id))
        .on_hover(move |inside, _, cx| {
            if !*inside {
                leave(None, cx);
            }
        })
        .child(text)
        .into_any_element()
}

fn render_block(
    block: &Block,
    ink: &Ink,
    theme: &Theme,
    base: Option<&Path>,
    counter: &mut usize,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    match block {
        Block::Heading(level, spans) => {
            let (size, top) = match level {
                1 => (32.0, 10.0),
                2 => (25.0, 14.0),
                3 => (20.0, 10.0),
                4 => (17.0, 6.0),
                _ => (15.0, 4.0),
            };
            div()
                .pt(px(top))
                .text_size(px(size))
                .line_height(relative(1.15))
                .when(*level <= 2, |d| {
                    d.pb(px(6.0)).border_b_1().border_color(ink.edge)
                })
                .child(paragraph(spans, ink, true, base, counter, cx))
                .into_any_element()
        }
        Block::Paragraph(spans) => paragraph(spans, ink, false, base, counter, cx),
        Block::Code { lang, lines } => {
            let rows = lines.iter().map(|line| {
                let mut text = String::new();
                let mut runs = Vec::new();
                for (t, color) in line {
                    text.push_str(t);
                    runs.push(TextRun {
                        len: t.len(),
                        font: Font {
                            family: MONO_FONT.into(),
                            features: FontFeatures::disable_ligatures(),
                            fallbacks: None,
                            weight: FontWeight::NORMAL,
                            style: FontStyle::Normal,
                        },
                        color: color.unwrap_or(ink.text),
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    });
                }
                if text.is_empty() {
                    return div().h(px(20.0)).into_any_element();
                }
                div()
                    .whitespace_nowrap()
                    .child(StyledText::new(text).with_runs(runs))
                    .into_any_element()
            });
            *counter += 1;
            div()
                .relative()
                .rounded(px(10.0))
                .bg(ink.code_bg)
                .border_1()
                .border_color(ink.edge)
                .text_size(px(13.5))
                .line_height(px(20.0))
                .overflow_hidden()
                .child(
                    // Long lines scroll sideways rather than wrap or clip.
                    div()
                        .id(("doc-code", *counter))
                        .map(scroll_sideways)
                        .px(px(14.0))
                        .py(px(10.0))
                        .flex()
                        .flex_col()
                        .items_start()
                        .children(rows),
                )
                .when(!lang.is_empty(), |d| {
                    d.child(
                        div()
                            .absolute()
                            .top(px(6.0))
                            .right(px(10.0))
                            .text_size(px(11.0))
                            .text_color(ink.faint)
                            .child(lang.clone()),
                    )
                })
                .into_any_element()
        }
        Block::Quote(blocks) => div()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .pl(px(14.0))
            .border_l_2()
            .border_color(ink.faint)
            .text_color(ink.muted)
            .children(
                blocks
                    .iter()
                    .map(|b| render_block(b, ink, theme, base, counter, cx)),
            )
            .into_any_element(),
        Block::List { start, items } => div()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .children(items.iter().enumerate().map(|(i, (check, blocks))| {
                let marker = match (check, start) {
                    (Some(true), _) => "☑".to_string(),
                    (Some(false), _) => "☐".to_string(),
                    (None, Some(n)) => format!("{}.", n + i as u64),
                    (None, None) => "•".to_string(),
                };
                div()
                    .flex()
                    .flex_row()
                    .gap(px(8.0))
                    .child(
                        div()
                            .w(px(22.0))
                            .flex_shrink_0()
                            .flex()
                            .justify_end()
                            .text_color(if check == &Some(true) {
                                theme.ink.sage
                            } else {
                                ink.muted
                            })
                            .child(marker),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(6.0))
                            .flex_1()
                            .min_w_0()
                            .children(
                                blocks
                                    .iter()
                                    .map(|b| render_block(b, ink, theme, base, counter, cx)),
                            ),
                    )
            }))
            .into_any_element(),
        Block::Table {
            aligns,
            head,
            rows,
            measured,
        } => {
            let cols = table_columns(head, rows);
            let measured = measured.borrow().clone().unwrap_or_default();
            let widths = column_widths(&measured, cols, ink.column - 2.0);
            let total: f32 = widths.iter().sum();
            let cell = |spans: &Vec<Span>,
                        col: usize,
                        header: bool,
                        counter: &mut usize,
                        cx: &mut Context<Workspace>| {
                let align = aligns.get(col).copied().unwrap_or(Alignment::None);
                div()
                    .w(px(widths[col]))
                    .flex_shrink_0()
                    .px(px(CELL_PAD))
                    .py(px(6.0))
                    .when(col > 0, |d| d.border_l_1().border_color(ink.edge))
                    .map(|d| match align {
                        Alignment::Right => d.text_right(),
                        Alignment::Center => d.text_center(),
                        _ => d,
                    })
                    .child(paragraph(spans, ink, header, base, counter, cx))
            };
            let empty = Vec::new();
            let head_row = div()
                .flex()
                .flex_row()
                .border_b_1()
                .border_color(ink.edge)
                .children(
                    (0..cols).map(|c| cell(head.get(c).unwrap_or(&empty), c, true, counter, cx)),
                )
                .into_any_element();
            let mut body = vec![head_row];
            for (r, row) in rows.iter().enumerate() {
                body.push(
                    div()
                        .flex()
                        .flex_row()
                        .when(r % 2 == 1, |d| d.bg(ink.code_bg))
                        .when(r > 0, |d| d.border_t_1().border_color(ink.edge))
                        .children(
                            (0..cols)
                                .map(|c| cell(row.get(c).unwrap_or(&empty), c, false, counter, cx)),
                        )
                        .into_any_element(),
                );
            }
            *counter += 1;
            // The table is laid out as wide as its columns need; when that is
            // wider than the column it scrolls sideways as a whole.
            div()
                .id(("doc-table", *counter))
                .w_full()
                .flex()
                .map(scroll_sideways)
                .child(
                    div()
                        .flex_shrink_0()
                        .w(px(total + 2.0))
                        .flex()
                        .flex_col()
                        .rounded(px(8.0))
                        .border_1()
                        .border_color(ink.edge)
                        .overflow_hidden()
                        .text_size(px(TABLE_TEXT))
                        .children(body),
                )
                .into_any_element()
        }
        Block::Rule => div().h(px(1.0)).my(px(6.0)).bg(ink.edge).into_any_element(),
        Block::Image { alt, picture } => match picture {
            Ok(p) => {
                let p = p.clone();
                let width = p.shown_width(ink.column);
                let height = width * p.height / p.width.max(1.0);
                let shown = p.at(width, ink.scale);
                let overflows = width > ink.column + 0.5;
                *counter += 1;
                div()
                    .id(("doc-image", *counter))
                    .w_full()
                    .flex()
                    .when(!overflows, |d| d.justify_center())
                    .when(overflows, |d| d.map(scroll_sideways))
                    .cursor_pointer()
                    .child(
                        img(shown)
                            .flex_shrink_0()
                            .w(px(width))
                            .h(px(height))
                            .object_fit(ObjectFit::Contain),
                    )
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.image_view = Some(crate::overlay::ImageView::new(p.clone()));
                        cx.notify();
                    }))
                    .into_any_element()
            }
            Err(e) => div()
                .px(px(12.0))
                .py(px(8.0))
                .rounded(px(8.0))
                .border_1()
                .border_color(ink.edge)
                .text_size(px(13.0))
                .text_color(ink.muted)
                .child(format!("🖼 {alt} ({e})"))
                .into_any_element(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(blocks: &[Block]) -> Vec<&'static str> {
        blocks
            .iter()
            .map(|b| match b {
                Block::Heading(..) => "h",
                Block::Paragraph(_) => "p",
                Block::Code { .. } => "code",
                Block::Quote(_) => "quote",
                Block::List { .. } => "list",
                Block::Table { .. } => "table",
                Block::Rule => "rule",
                Block::Image { .. } => "image",
            })
            .collect()
    }

    #[test]
    fn parses_the_common_blocks() {
        let src = "# Title\n\nSome *em* and **strong** and `code`.\n\n> quoted\n\n- [x] done\n- [ ] todo\n\n1. one\n2. two\n\n| a | b |\n|---|--:|\n| 1 | 2 |\n\n---\n\n```rust\nfn x() {}\n```\n";
        let blocks = parse(src, None, true, false);
        assert_eq!(
            kinds(&blocks),
            ["h", "p", "quote", "list", "list", "table", "rule", "code"]
        );
        let Block::Paragraph(spans) = &blocks[1] else {
            panic!()
        };
        assert!(spans.iter().any(|s| s.italic && s.text == "em"));
        assert!(spans.iter().any(|s| s.bold && s.text == "strong"));
        assert!(spans.iter().any(|s| s.code && s.text == "code"));
        let Block::List { items, start } = &blocks[3] else {
            panic!()
        };
        assert_eq!(start, &None);
        assert_eq!(items[0].0, Some(true));
        assert_eq!(items[1].0, Some(false));
        let Block::List { start, .. } = &blocks[4] else {
            panic!()
        };
        assert_eq!(start, &Some(1));
        let Block::Table {
            aligns, head, rows, ..
        } = &blocks[5]
        else {
            panic!()
        };
        assert_eq!(aligns[1], Alignment::Right);
        assert_eq!(head.len(), 2);
        assert_eq!(rows.len(), 1);
        let Block::Code { lang, lines } = &blocks[7] else {
            panic!()
        };
        assert_eq!(lang, "rust");
        assert!(lines[0].len() > 1, "highlighted into several runs");
    }

    #[test]
    fn links_are_kept_on_their_spans() {
        let blocks = parse(
            "see [the docs](https://example.com) now",
            None,
            false,
            false,
        );
        let Block::Paragraph(spans) = &blocks[0] else {
            panic!()
        };
        let link = spans.iter().find(|s| s.link.is_some()).unwrap();
        assert_eq!(link.text, "the docs");
        assert_eq!(link.link.as_deref(), Some("https://example.com"));
    }

    /// Only the hovered link is underlined, all of it, and a link split
    /// over styles (`[a **b**](x)`) is one link.
    #[test]
    fn only_the_hovered_link_is_underlined() {
        let blocks = parse(
            "[one **bold**](https://a.example) and [two](https://b.example)",
            None,
            false,
            false,
        );
        let Block::Paragraph(spans) = &blocks[0] else {
            panic!()
        };
        let c = gpui::black();
        let ink = Ink {
            text: c,
            muted: c,
            faint: c,
            link: c,
            code_bg: c,
            edge: c,
            column: 600.0,
            scale: 1.0,
            doc: Rc::from(Path::new("doc.md")),
            hovered_link: None,
        };
        let underlined = |hovered| {
            let (text, runs, links) = runs(spans, &ink, false, hovered);
            let mut at = 0;
            let mut out = String::new();
            for r in &runs {
                if r.underline.is_some() {
                    out.push_str(&text[at..at + r.len]);
                }
                at += r.len;
            }
            (out, links.len())
        };
        assert_eq!(underlined(None), (String::new(), 2));
        assert_eq!(underlined(Some(0)), ("one bold".to_string(), 2));
        assert_eq!(underlined(Some(1)), ("two".to_string(), 2));
    }

    #[test]
    fn mermaid_becomes_a_picture_and_a_missing_image_says_why() {
        let blocks = parse(
            "```mermaid\nflowchart LR\n  A-->B\n```\n\n![gone](nope.png)\n",
            None,
            true,
            false,
        );
        assert_eq!(kinds(&blocks), ["image", "image"]);
        let Block::Image { picture, .. } = &blocks[0] else {
            panic!()
        };
        let p = picture.as_ref().expect("diagram rasterized");
        assert!(p.width > 10.0 && p.height > 10.0);
        let Block::Image { picture, .. } = &blocks[1] else {
            panic!()
        };
        assert!(picture.is_err());
    }

    fn col(natural: f32, min: f32) -> ColumnWidth {
        ColumnWidth { natural, min }
    }

    /// Columns are as wide as their content when the table fits, not shared
    /// out evenly.
    #[test]
    fn a_table_that_fits_keeps_its_natural_widths() {
        let w = column_widths(&[col(60.0, 40.0), col(300.0, 80.0)], 2, 800.0);
        assert_eq!(w, [60.0, 300.0]);
    }

    /// Too wide: every column keeps its longest word, and the wrapping
    /// columns share the rest, so the table fills the room exactly.
    #[test]
    fn a_wide_table_wraps_its_long_columns() {
        let w = column_widths(&[col(60.0, 60.0), col(1000.0, 100.0)], 2, 500.0);
        assert_eq!(w[0], 60.0, "a short column isn't squeezed");
        assert!((w.iter().sum::<f32>() - 500.0).abs() < 0.01);
        assert!(w[1] >= 100.0);
    }

    /// When even the words don't fit, the table is wider than the room (it
    /// scrolls) rather than overlapping its columns.
    /// An overflowing table scrolls with its prose columns at a readable
    /// width, not wrapped a word to a line.
    #[test]
    fn an_overflowing_table_keeps_prose_readable() {
        let w = column_widths(
            &[col(340.0, 340.0), col(340.0, 340.0), col(900.0, 70.0)],
            3,
            600.0,
        );
        assert_eq!(w, [340.0, 340.0, COMFORT]);
    }

    /// A table a little too wide squeezes its prose columns below
    /// comfortable before it scrolls.
    #[test]
    fn a_crowded_table_squeezes_before_it_scrolls() {
        let w = column_widths(&[col(600.0, 80.0), col(600.0, 80.0)], 2, 400.0);
        assert!((w.iter().sum::<f32>() - 400.0).abs() < 0.01);
        assert!(w.iter().all(|w| (80.0..COMFORT).contains(w)));
    }

    #[test]
    fn a_table_of_long_words_overflows() {
        let w = column_widths(&[col(300.0, 300.0), col(400.0, 300.0)], 2, 400.0);
        assert_eq!(w, [300.0, 300.0]);
    }

    /// Rows shorter than the header, and a table with no measurements yet,
    /// still get a width for every column.
    #[test]
    fn every_column_gets_a_width() {
        let blocks = parse("| a | b | c |\n|---|---|---|\n| 1 |\n", None, false, false);
        let Block::Table { head, rows, .. } = &blocks[0] else {
            panic!()
        };
        let cols = table_columns(head, rows);
        assert_eq!(cols, 3);
        let w = column_widths(&[], cols, 600.0);
        assert_eq!(w.len(), 3);
        assert!(w.iter().all(|&w| w > 0.0));
    }

    #[test]
    fn a_bad_diagram_shows_its_source() {
        let blocks = parse("```mermaid\nthis is not mermaid\n```\n", None, true, false);
        assert_eq!(kinds(&blocks), ["code"]);
    }
}
