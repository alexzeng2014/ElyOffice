//! A read-only PDF view: pages, selection, copy.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    io,
    ops::Range,
    path::Path,
    sync::{Arc, Mutex},
};

use ely_gpui_component::theme::ActiveTheme as _;
use ely_pdf_engine::{Char, Doc, Worker};
use ely_platform::clipboard::{self, Clip};
use gpui::{
    App, AppContext as _, Bounds, Context, Entity, FocusHandle, InteractiveElement as _,
    IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    ParentElement as _, Pixels, Point, Render, RenderImage, ScrollEvent,
    StatefulInteractiveElement as _, Styled as _, Window, canvas, div, px,
};

/// Points to pixels at actual size.
const ACTUAL: f32 = 96.0 / 72.0;
/// Room between pages.
const GAP: f32 = 12.0;

/// Drag start and end, as (page, point in points).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Selection {
    anchor: (usize, (f32, f32)),
    head: (usize, (f32, f32)),
}

/// Picked characters from one (page, index) to another.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Span {
    from: (usize, usize),
    to: (usize, usize),
}

impl Selection {
    fn span<'a>(&self, text: impl Fn(usize) -> Option<&'a [Char]>) -> Option<Span> {
        if self.anchor == self.head {
            return None;
        }
        let end = |(page, at): (usize, (f32, f32))| Some((page, nearest(text(page)?, at)?));
        let (a, b) = (end(self.anchor)?, end(self.head)?);
        Some(Span {
            from: a.min(b),
            to: a.max(b),
        })
    }
}

impl Span {
    fn on(&self, page: usize, count: usize) -> Option<std::ops::Range<usize>> {
        let ((p0, i0), (p1, i1)) = (self.from, self.to);
        if page < p0 || page > p1 || count == 0 {
            return None;
        }
        let from = if page == p0 { i0 } else { 0 };
        let to = if page == p1 { i1 + 1 } else { count };
        Some(from.min(count)..to.min(count))
    }
}

/// The character nearest `at`, in page points.
fn nearest(chars: &[Char], (x, y): (f32, f32)) -> Option<usize> {
    let gap = |c: &Char| {
        let dx = (c.rect[0] - x).max(0.0).max(x - c.rect[2]);
        let dy = (c.rect[1] - y).max(0.0).max(y - c.rect[3]);
        dx + dy * 4.0
    };
    (0..chars.len()).min_by(|a, b| gap(&chars[*a]).total_cmp(&gap(&chars[*b])))
}

/// Characters as text: a line change is a new line.
fn as_text(chars: &[Char]) -> String {
    let mut text = String::new();
    for (at, c) in chars.iter().enumerate() {
        if at > 0 && chars[at - 1].line != c.line {
            text.push('\n');
        }
        text.push(c.c);
    }
    text
}

/// A page's place in the column.
#[derive(Clone, Copy, Debug)]
struct Placed {
    page: usize,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

/// A read-only PDF view with text selection.
pub struct PdfView {
    worker: Arc<Mutex<Worker>>,
    doc: Doc,
    sizes: Vec<(f32, f32)>,
    scale: f32,
    text: HashMap<usize, Arc<Vec<Char>>>,
    asking: HashSet<usize>,
    images: HashMap<usize, Arc<RenderImage>>,
    painting: HashSet<usize>,
    selection: Option<Selection>,
    room: Bounds<Pixels>,
    scroll: gpui::ScrollHandle,
    focus: FocusHandle,
    current: usize,
    window: Option<Range<usize>>,
}

impl PdfView {
    /// Opens `path` read-only.
    pub fn open(path: &Path, cx: &mut App) -> io::Result<Entity<Self>> {
        let mut worker = Worker::spawn()?;
        let opened = worker.open(path)?;
        if opened.locked {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "an encrypted pdf asks for its password",
            ));
        }
        let pages = worker.pages(opened.doc)?;
        if pages == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "the pdf has no pages",
            ));
        }
        let sizes = worker
            .bounds(opened.doc, 0, pages)?
            .into_iter()
            .map(|b| (b[2] - b[0], b[3] - b[1]))
            .collect();
        let worker = Arc::new(Mutex::new(worker));
        Ok(cx.new(|cx| Self {
            worker,
            doc: opened.doc,
            sizes,
            scale: ACTUAL,
            text: HashMap::new(),
            asking: HashSet::new(),
            images: HashMap::new(),
            painting: HashSet::new(),
            selection: None,
            room: Bounds::default(),
            scroll: gpui::ScrollHandle::new(),
            focus: cx.focus_handle(),
            current: 0,
            window: None,
        }))
    }

    /// Limits the pages shown; None is all.
    pub fn set_page_window(&mut self, window: Option<Range<usize>>) {
        self.window = window.filter(|window| window.start < window.end);
    }

    /// Every page's place, and the column's size.
    fn placed(&self) -> (Vec<Placed>, (f32, f32)) {
        let room = f32::from(self.room.size.width);
        let mut y = 0.0;
        let mut width = 0.0_f32;
        let pages: Vec<Placed> = self
            .sizes
            .iter()
            .enumerate()
            .filter(|(page, _)| {
                self.window
                    .as_ref()
                    .is_none_or(|window| window.contains(page))
            })
            .map(|(page, (w, h))| {
                let (w, h) = (w * self.scale, h * self.scale);
                let place = Placed {
                    page,
                    x: 0.0,
                    y,
                    w,
                    h,
                };
                y += h + GAP;
                width = width.max(w);
                place
            })
            .map(|mut place| {
                place.x = (room - place.w).max(0.0) / 2.0;
                place
            })
            .collect();
        (pages, (width.max(room), y))
    }

    /// The page and point under a window position.
    fn page_at(&self, at: Point<Pixels>) -> Option<(usize, (f32, f32))> {
        let (placed, _) = self.placed();
        let offset = self.scroll.offset();
        let x = f32::from(at.x - self.room.origin.x - offset.x);
        let y = f32::from(at.y - self.room.origin.y - offset.y);
        let place = placed
            .iter()
            .find(|p| x >= p.x && x < p.x + p.w && y >= p.y && y < p.y + p.h)?;
        Some((
            place.page,
            ((x - place.x) / self.scale, (y - place.y) / self.scale),
        ))
    }

    fn press(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let Some((page, point)) = self.page_at(at) else {
            self.selection = None;
            return cx.notify();
        };
        self.ask_text(page, cx);
        self.selection = Some(Selection {
            anchor: (page, point),
            head: (page, point),
        });
        cx.notify();
    }

    fn drag(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let Some((page, point)) = self.page_at(at) else {
            return;
        };
        self.ask_text(page, cx);
        if let Some(selection) = self.selection.as_mut()
            && selection.head != (page, point)
        {
            selection.head = (page, point);
            cx.notify();
        }
    }

    /// A box for each picked line of `page`.
    fn picked(&self, page: usize) -> Vec<[f32; 4]> {
        let span = self.selection.and_then(|selection| {
            selection.span(|page| self.text.get(&page).map(|c| c.as_slice()))
        });
        let (Some(span), Some(chars)) = (span, self.text.get(&page)) else {
            return Vec::new();
        };
        let Some(range) = span.on(page, chars.len()) else {
            return Vec::new();
        };
        let mut lines: BTreeMap<i32, [f32; 4]> = BTreeMap::new();
        for c in &chars[range] {
            lines
                .entry(c.line)
                .and_modify(|r| {
                    r[0] = r[0].min(c.rect[0]);
                    r[1] = r[1].min(c.rect[1]);
                    r[2] = r[2].max(c.rect[2]);
                    r[3] = r[3].max(c.rect[3]);
                })
                .or_insert(c.rect);
        }
        lines.into_values().collect()
    }

    /// Copies the picked text to the system clipboard.
    pub fn copy(&mut self) {
        let span = self.selection.and_then(|selection| {
            selection.span(|page| self.text.get(&page).map(|c| c.as_slice()))
        });
        let Some(span) = span else {
            return;
        };
        let mut out = String::new();
        for page in span.from.0..=span.to.0 {
            let Some(chars) = self.text.get(&page) else {
                continue;
            };
            let Some(range) = span.on(page, chars.len()) else {
                continue;
            };
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(&as_text(&chars[range]));
        }
        if out.is_empty() {
            return;
        }
        match clipboard::write(&Clip::Text(out)) {
            Ok(()) => log::info!("bank: copied pdf text"),
            Err(error) => log::error!("bank: the clipboard did not take the text: {error:#}"),
        }
    }

    /// Asks for a page's characters once.
    fn ask_text(&mut self, page: usize, cx: &mut Context<Self>) {
        if self.text.contains_key(&page) || !self.asking.insert(page) {
            return;
        }
        let worker = Arc::clone(&self.worker);
        let doc = self.doc;
        cx.spawn(async move |this, cx| {
            let read = cx
                .background_executor()
                .spawn(async move {
                    worker
                        .lock()
                        .map_err(|_| io::Error::other("the pdf worker lock"))?
                        .text(doc, page)
                })
                .await;
            this.update(cx, |view, cx| {
                view.asking.remove(&page);
                match read {
                    Ok(chars) => {
                        view.text.insert(page, Arc::new(chars));
                    }
                    Err(error) => log::error!("bank: page {page} text: {error}"),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Asks for a page's picture once.
    fn ask_image(&mut self, page: usize, cx: &mut Context<Self>) {
        if self.images.contains_key(&page) || !self.painting.insert(page) {
            return;
        }
        let Some((w, h)) = self.sizes.get(page).copied() else {
            return;
        };
        let scale = self.scale;
        let (pw, ph) = ((w * scale).ceil() as i32, (h * scale).ceil() as i32);
        let worker = Arc::clone(&self.worker);
        let doc = self.doc;
        cx.spawn(async move |this, cx| {
            let painted = cx
                .background_executor()
                .spawn(async move {
                    worker
                        .lock()
                        .map_err(|_| io::Error::other("the pdf worker lock"))?
                        .render(doc, page, (scale, 0), [0, 0, pw, ph])
                })
                .await;
            this.update(cx, |view, cx| {
                view.painting.remove(&page);
                match painted {
                    Ok(tile) => match picture((pw as u32, ph as u32), tile.bgra) {
                        Some(image) => {
                            log::debug!("bank: page {page} painted");
                            view.images.insert(page, image);
                        }
                        None => log::error!("bank: page {page} painted the wrong size"),
                    },
                    Err(error) => log::error!("bank: page {page} picture: {error}"),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Asks for the pages near the one showing.
    fn ask_near(&mut self, cx: &mut Context<Self>) {
        let (placed, _) = self.placed();
        let y = f32::from(self.scroll.offset().y);
        let current = placed
            .iter()
            .position(|p| y < p.y + p.h)
            .unwrap_or_else(|| placed.len().saturating_sub(1));
        self.current = current;
        let first = current.saturating_sub(1);
        let last = (current + 2).min(placed.len().saturating_sub(1));
        for page in first..=last {
            self.ask_image(page, cx);
        }
    }
}

impl Render for PdfView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.ask_near(cx);
        let (placed, (width, height)) = self.placed();
        let selection = cx.theme().colors.selection;
        let paper = gpui::white();
        let this = cx.entity();
        let pages: Vec<gpui::AnyElement> = placed
            .iter()
            .map(|place| {
                let marks: Vec<gpui::AnyElement> = self
                    .picked(place.page)
                    .into_iter()
                    .map(|rect| {
                        div()
                            .absolute()
                            .left(px(rect[0] * self.scale))
                            .top(px(rect[1] * self.scale))
                            .w(px((rect[2] - rect[0]) * self.scale))
                            .h(px((rect[3] - rect[1]) * self.scale))
                            .bg(selection)
                            .into_any_element()
                    })
                    .collect();
                let image = self.images.get(&place.page).map(|image| {
                    gpui::img(image.clone())
                        .absolute()
                        .top_0()
                        .left_0()
                        .w(px(place.w))
                        .h(px(place.h))
                        .into_any_element()
                });
                div()
                    .absolute()
                    .left(px(place.x))
                    .top(px(place.y))
                    .w(px(place.w))
                    .h(px(place.h))
                    .bg(paper)
                    .children(image)
                    .children(marks)
                    .into_any_element()
            })
            .collect();
        let down = this.clone();
        let moved = this.clone();
        let up = this.clone();
        let scrolled = this.clone();
        let measure = {
            let this = cx.entity();
            canvas(
                move |bounds, _, cx| {
                    this.update(cx, |view, cx| {
                        if view.room != bounds {
                            view.room = bounds;
                            cx.notify();
                        }
                    })
                },
                |_, _, _, _| {},
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full()
        };
        div()
            .id("bank-pdf")
            .relative()
            .size_full()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|view, event: &KeyDownEvent, _, cx| {
                let keys = &event.keystroke.modifiers;
                let secondary = if cfg!(target_os = "macos") {
                    keys.platform
                } else {
                    keys.control
                };
                if secondary && event.keystroke.key.eq_ignore_ascii_case("c") {
                    view.copy();
                    cx.stop_propagation();
                }
            }))
            .child(
                div()
                    .id("bank-pdf-pages")
                    .size_full()
                    .overflow_scroll()
                    .track_scroll(&self.scroll)
                    .on_scroll(move |_: &ScrollEvent, _, cx| {
                        scrolled.update(cx, |view, cx| {
                            view.ask_near(cx);
                            cx.notify();
                        });
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        move |event: &MouseDownEvent, window, cx| {
                            down.update(cx, |view, cx| {
                                window.focus(&view.focus, cx);
                                view.press(event.position, cx);
                            });
                        },
                    )
                    .on_mouse_move(move |event: &MouseMoveEvent, _, cx| {
                        if event.dragging() {
                            moved.update(cx, |view, cx| view.drag(event.position, cx));
                        }
                    })
                    .on_mouse_up(MouseButton::Left, move |event: &MouseUpEvent, _, cx| {
                        up.update(cx, |view, cx| view.drag(event.position, cx));
                    })
                    .child(div().relative().w(px(width)).h(px(height)).children(pages)),
            )
            .child(measure)
    }
}

/// A page's BGRA pixels as a picture.
fn picture((w, h): (u32, u32), bgra: Vec<u8>) -> Option<Arc<RenderImage>> {
    let image = image::ImageBuffer::<image::Rgba<u8>, _>::from_raw(w, h, bgra)?;
    Some(Arc::new(RenderImage::new([image::Frame::new(image)])))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chars() -> Vec<Char> {
        vec![
            Char {
                line: 0,
                c: 'a',
                rect: [0.0, 0.0, 10.0, 10.0],
            },
            Char {
                line: 0,
                c: 'b',
                rect: [10.0, 0.0, 20.0, 10.0],
            },
            Char {
                line: 1,
                c: 'c',
                rect: [0.0, 12.0, 10.0, 22.0],
            },
        ]
    }

    #[test]
    fn a_span_reads_its_lines_with_a_new_line_between() {
        let span = Span {
            from: (0, 0),
            to: (0, 2),
        };
        let chars = chars();
        let range = span.on(0, chars.len()).expect("a range");
        assert_eq!(as_text(&chars[range]), "ab\nc");
    }

    #[test]
    fn the_nearest_character_is_the_one_under_the_point() {
        let chars = chars();
        assert_eq!(nearest(&chars, (14.0, 5.0)), Some(1));
        assert_eq!(nearest(&chars, (2.0, 18.0)), Some(2));
    }
}
