//! Native PDF reader and text selection for PDF notes.

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::{BTreeMap, VecDeque};
use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use adw::prelude::*;
use gtk::{cairo, gdk, glib};
use poppler::{Document, Page, SelectionStyle};
use zib_core::Id;
use zib_core::pdf::{Highlight, MEDIA_TYPE, ReadingPosition, Rect, Selection};
use zib_core::schema;
use zib_core::space::FileHash;

use crate::app::core;
use crate::state::State;

use super::Window;

mod rendering;
mod selection;

const PAGE_MARGIN: i32 = 16;
const CACHE_BYTES: usize = 64 * 1024 * 1024;

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) struct Source {
    pub space: Id,
    pub note: Id,
    pub hash: FileHash,
}

impl Source {
    pub async fn for_note(
        state: &State,
        space: Id,
        note: &zib_core::space::Note,
    ) -> Option<(Self, bool)> {
        if !matches!(note.type_name.as_str(), schema::FILE | schema::PDF) {
            return None;
        }
        let (hash, media) = state.note_file(space, note.id, "file").await.ok()??;
        if media != MEDIA_TYPE {
            return None;
        }
        let notes_visible = state.pdf_notes_visible(space, note.id).await.unwrap_or_default();
        Some((Self { space, note: note.id, hash }, notes_visible))
    }
}

impl Window {
    pub(crate) fn finish_pdf_rendering() {
        rendering::finish();
    }

    pub(super) fn jump_to_pdf_highlight(&self, highlight: Id) {
        let inner = self.inner();
        if inner.pdf_source.get().is_none() {
            return;
        }
        if let Some(reader) = inner.pdf.borrow().as_ref() {
            reader.focus();
            reader.jump_to_highlight(highlight);
        } else {
            inner.pdf_highlight.set(Some(highlight));
        }
    }

    pub(super) fn toggle_pdf_notes(&self) {
        let inner = self.inner();
        let Some(Source { space, note, .. }) = inner.pdf_source.get() else { return };
        let Ok(writing) = inner.pdf_notes_write.clone().try_lock_owned() else { return };
        let visible = !inner.project_pane.widget.is_visible();
        if visible {
            self.show_pdf_notes(true);
            inner.widget.grab_focus();
        } else {
            self.remember_pdf_notes_width();
            self.show_pdf_notes(false);
            if let Some(reader) = inner.pdf.borrow().as_ref() {
                reader.focus();
            }
        }
        inner.pdf_toggle.set_sensitive(false);
        let state = inner.state.clone();
        let saved = core(async move { state.set_pdf_notes_visible(space, note, visible).await });
        let window = self.clone();
        glib::spawn_future_local(async move {
            let result = saved.await;
            drop(writing);
            window.inner().pdf_toggle.set_sensitive(true);
            if let Err(error) = result {
                window.toast(&format!("Couldn't remember whether to show PDF notes: {error}"));
            }
        });
    }

    fn remember_pdf_notes_width(&self) {
        let inner = self.inner();
        let width = inner.pdf_split.width();
        if inner.project_pane.widget.is_visible() && width > inner.pdf_split.position() {
            inner.pdf_notes_width.set(Some(width - inner.pdf_split.position()));
        }
    }

    fn show_pdf_notes(&self, visible: bool) {
        let inner = self.inner();
        inner.project_pane.widget.set_visible(visible);
        inner.pdf_toggle.set_label(if visible { "Hide notes" } else { "Show notes" });
        if !visible {
            return;
        }
        let window = Rc::downgrade(&self.0);
        inner.pdf_split.add_tick_callback(move |pane, _| {
            let Some(inner) = window.upgrade() else { return glib::ControlFlow::Break };
            if inner.pdf_source.get().is_none() || !inner.project_pane.widget.is_visible() {
                return glib::ControlFlow::Break;
            }
            let width = pane.width();
            if width == 0 {
                return glib::ControlFlow::Continue;
            }
            let preferred = inner.pdf_notes_width.get().unwrap_or((width / 3).clamp(280, 440));
            pane.set_position(width - preferred.max(200).min(width / 2));
            glib::ControlFlow::Break
        });
    }

    pub(super) fn set_pdf_source(&self, view: Option<(Source, bool)>) {
        let inner = self.inner();
        let source = view.map(|(source, _)| source);
        let previous = inner.pdf_source.replace(source);
        if previous == source {
            return;
        }
        if previous.is_some() && source.is_none() {
            self.remember_pdf_notes_width();
        }
        if let Some(reader) = inner.pdf.take() {
            self.save_pdf_reading_position(&reader);
            inner.pdf_pane.remove(&reader.widget);
        }
        inner.pdf_toggle.set_visible(source.is_some());
        inner.pdf_pane.set_visible(source.is_some());
        inner.open_file.set_tooltip_text(Some(if source.is_some() {
            "Open externally"
        } else {
            "Open the file"
        }));
        if let Some((source, notes_visible)) = view {
            if previous.is_none() {
                self.show_pdf_notes(notes_visible);
            }
            self.load_pdf(source);
        } else {
            inner.project_pane.widget.set_visible(true);
            self.show_mode();
        }
    }

    fn save_pdf_reading_position(&self, reader: &Reader) {
        let Some(position) = reader.reading_position() else { return };
        let Source { space, note, hash } = reader.source;
        let (done, saved) = async_channel::bounded(1);
        let previous = self.inner().pdf_position_saved.replace(Some(saved));
        let state = self.inner().state.clone();
        let saved = core(async move {
            // Save in navigation order, including when the same PDF reopens immediately.
            if let Some(previous) = previous {
                let _ = previous.recv().await;
            }
            let result = state.set_pdf_reading_position(space, note, hash, position).await;
            done.close();
            result
        });
        let window = self.clone();
        glib::spawn_future_local(async move {
            if let Err(error) = saved.await {
                window.toast(&format!("Couldn't save the PDF reading position: {error}"));
            }
        });
    }

    pub(crate) async fn finish_pdf_reading_position(&self) {
        if let Some(reader) = self.inner().pdf.borrow().as_ref() {
            self.save_pdf_reading_position(reader);
        }
        let saved = self.inner().pdf_position_saved.borrow().clone();
        if let Some(saved) = saved {
            let _ = saved.recv().await;
        }
    }

    fn load_pdf(&self, source: Source) {
        let inner = self.inner();
        inner.pdf_status.set_title("Opening PDF");
        inner.pdf_status.set_description(None);
        inner.pdf_status.set_child(None::<&gtk::Widget>);
        inner.pdf_pane.set_visible_child_name("status");
        let state = inner.state.clone();
        let saved = inner.pdf_position_saved.borrow().clone();
        let session = inner.widget.session();
        let window = Rc::downgrade(&self.0);
        glib::spawn_future_local(async move {
            let loading = state.clone();
            let opened = match core(async move {
                if let Some(saved) = saved {
                    let _ = saved.recv().await;
                }
                let position =
                    loading.pdf_reading_position(source.space, source.note, source.hash).await;
                let thumbnail =
                    loading.file_thumbnail(source.space, source.note, source.hash).await;
                loading
                    .blob_path(source.space, source.hash)
                    .await
                    .map(|path| (path, thumbnail, position))
            })
            .await
            {
                Ok((path, thumbnail, position)) => {
                    let start =
                        position.and_then(|position| usize::try_from(position.page() - 1).ok());
                    rendering::open(path, thumbnail, start).await.map(|opened| (opened, position))
                }
                Err(error) => Err(error.to_string()),
            };
            let Some(inner) = window.upgrade().filter(|inner| {
                inner.pdf_source.get() == Some(source)
                    && inner.widget.session() == session
                    && inner.pdf.borrow().is_none()
            }) else {
                return;
            };
            let window = Window(inner);
            let inner = window.inner();
            match opened {
                Ok((opened, position)) => {
                    let highlight = inner.pdf_highlight.take();
                    let reader = Reader::new(
                        state,
                        source,
                        opened,
                        highlight,
                        position,
                        inner.toasts.clone(),
                    );
                    inner.pdf_pane.add_named(&reader.widget, Some("reader"));
                    inner.pdf_pane.set_visible_child_name("reader");
                    if highlight.is_some() || !inner.project_pane.widget.is_visible() {
                        reader.focus();
                    }
                    inner.pdf.replace(Some(reader));
                }
                Err(error) => {
                    inner.pdf_status.set_title("Couldn't open the PDF");
                    inner.pdf_status.set_description(Some(&error));
                    let retry = gtk::Button::with_label("Retry");
                    retry.set_halign(gtk::Align::Center);
                    let window = Rc::downgrade(&window.0);
                    retry.connect_clicked(move |_| {
                        if let Some(inner) = window.upgrade() {
                            Window(inner).load_pdf(source);
                        }
                    });
                    inner.pdf_status.set_child(Some(&retry));
                }
            }
        });
    }
}

pub(super) struct Reader {
    pub widget: adw::ToolbarView,
    pub source: Source,
    state: Arc<State>,
    path: PathBuf,
    selection_document: OnceCell<Option<Document>>,
    selection_page: RefCell<Option<Page>>,
    selection_drag: Cell<Option<SelectionDrag>>,
    paragraphs: RefCell<Option<(usize, ParagraphLayout)>>,
    pages: RefCell<Vec<ReaderPage>>,
    largest_page: Cell<rendering::PageSize>,
    sizes_ready: Cell<bool>,
    page_list: gtk::Fixed,
    views: RefCell<BTreeMap<usize, PageView>>,
    cache: RefCell<VecDeque<(usize, PageImage)>>,
    provisional_jump: Cell<Option<(ScrollTarget, f64)>>,
    requests: async_channel::Sender<rendering::Request>,
    rendering: Cell<Option<rendering::Request>>,
    render_target: Cell<Option<usize>>,
    viewport_queued: Cell<bool>,
    last_scroll: Cell<f64>,
    scrolling_down: Cell<bool>,
    document_width: Cell<f64>,
    document_height: Cell<f64>,
    current_page: Cell<i32>,
    pending_scroll: Cell<Option<ScrollTarget>>,
    pending_highlight: Cell<Option<Id>>,
    selection: RefCell<Option<Selection>>,
    highlights: RefCell<Vec<Highlight>>,
    refreshing: Cell<u64>,
    saving: Cell<bool>,
    manual_zoom: Cell<Option<f64>>,
    scale: Cell<f64>,
    scroll: gtk::ScrolledWindow,
    page_number: gtk::Entry,
    highlight: gtk::Button,
    toasts: adw::ToastOverlay,
}

#[derive(Clone, Copy)]
struct ReaderPage {
    size: rendering::PageSize,
    top: f64,
    width: i32,
    height: i32,
    failed: Option<(i32, i32)>,
}

struct PageView {
    canvas: gtk::DrawingArea,
    image: Option<PageImage>,
}

#[derive(Clone)]
struct PageImage {
    pixels: Option<(i32, i32)>,
    surface: cairo::ImageSurface,
    bytes: usize,
}

#[derive(Clone, Copy)]
enum SelectionUnit {
    Glyph,
    Paragraph,
    Word,
}

#[derive(Clone, Copy)]
struct SelectionDrag {
    index: usize,
    unit: SelectionUnit,
    from: (f64, f64),
    to: (f64, f64),
}

enum ParagraphLayout {
    Loading,
    Ready(Option<selection::Paragraphs>),
}

#[derive(Clone, Copy)]
struct ScrollTarget {
    page: usize,
    top: f64,
    kind: ScrollKind,
}

#[derive(Clone, Copy)]
enum ScrollKind {
    Highlight { left: f64 },
    Restore,
    Viewport,
}

impl Reader {
    fn new(
        state: Arc<State>,
        source: Source,
        opened: rendering::Opened,
        highlight_target: Option<Id>,
        position: Option<ReadingPosition>,
        toasts: adw::ToastOverlay,
    ) -> Rc<Self> {
        let rendering::Opened { count, first, events, path, requests, start } = opened;
        let restore = position.and_then(|position| {
            let page = usize::try_from(position.page() - 1).ok()?;
            (page < count).then_some(ScrollTarget {
                page,
                top: position.top(),
                kind: ScrollKind::Restore,
            })
        });

        let digits = count.to_string().len().try_into().unwrap_or(4);
        let page_number = gtk::Entry::builder()
            .input_purpose(gtk::InputPurpose::Digits)
            .tooltip_text("Page number")
            .width_chars(digits)
            .max_width_chars(digits + 1)
            .xalign(1.0)
            .build();
        let navigation = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        navigation.append(&page_number);
        navigation.append(&gtk::Label::new(Some(&format!("of {count}"))));
        let fit = icon("zoom-fit-best-symbolic", "Fit page width");
        let zoom_in = icon("zoom-in-symbolic", "Zoom in");
        let zoom_out = icon("zoom-out-symbolic", "Zoom out");
        let highlight = gtk::Button::with_label("Highlight");
        highlight.set_tooltip_text(Some("Highlight selected text (Ctrl+H)"));
        highlight.set_sensitive(false);

        let zoom = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        zoom.append(&zoom_out);
        zoom.append(&fit);
        zoom.append(&zoom_in);
        let toolbar = gtk::CenterBox::builder()
            .start_widget(&navigation)
            .center_widget(&zoom)
            .end_widget(&highlight)
            .css_classes(["toolbar"])
            .build();

        let page_list = gtk::Fixed::builder().focusable(true).build();
        let mut pages =
            vec![ReaderPage { size: first, top: 0.0, width: 1, height: 1, failed: None }; count];
        if let Some((index, size)) = start {
            pages[index].size = size;
        }
        let scroll = gtk::ScrolledWindow::builder().child(&page_list).vexpand(true).build();
        if let Some(viewport) = scroll.child().and_downcast::<gtk::Viewport>() {
            viewport.set_scroll_to_focus(false);
        }
        let widget = adw::ToolbarView::new();
        widget.add_top_bar(&toolbar);
        widget.set_content(Some(&scroll));

        let reader = Rc::new(Self {
            widget,
            source,
            state,
            path,
            selection_document: OnceCell::new(),
            selection_page: RefCell::new(None),
            selection_drag: Cell::new(None),
            paragraphs: RefCell::new(None),
            pages: RefCell::new(pages),
            largest_page: Cell::new(start.map_or(first, |(_, size)| first.covering(size))),
            sizes_ready: Cell::new(false),
            page_list,
            views: RefCell::default(),
            cache: RefCell::default(),
            provisional_jump: Cell::new(None),
            requests,
            rendering: Cell::new(None),
            render_target: Cell::new(None),
            viewport_queued: Cell::new(false),
            last_scroll: Cell::new(0.0),
            scrolling_down: Cell::new(true),
            document_width: Cell::new(0.0),
            document_height: Cell::new(0.0),
            current_page: Cell::new(0),
            pending_scroll: Cell::new(restore),
            pending_highlight: Cell::new(highlight_target),
            selection: RefCell::new(None),
            highlights: RefCell::new(Vec::new()),
            refreshing: Cell::new(0),
            saving: Cell::new(false),
            manual_zoom: Cell::new(None),
            scale: Cell::new(0.0),
            scroll,
            page_number,
            highlight,
            toasts,
        });
        reader.resize_pages();
        reader.connect_controls(&fit, &zoom_in, &zoom_out);
        reader.connect_viewport();
        reader.connect_renderer(events);
        reader.refresh_highlights();
        reader
    }

    pub fn focus(&self) {
        self.page_list.grab_focus();
    }

    fn connect_controls(
        self: &Rc<Self>,
        fit: &gtk::Button,
        zoom_in: &gtk::Button,
        zoom_out: &gtk::Button,
    ) {
        let reader = self;
        self.page_number.connect_activate(glib::clone!(
            #[weak]
            reader,
            move |entry| {
                if let Ok(number) = entry.text().trim().parse::<i32>() {
                    reader.go_to_page(number);
                }
                entry.set_text(&reader.page_number().to_string());
            }
        ));
        fit.connect_clicked(glib::clone!(
            #[weak]
            reader,
            move |_| {
                reader.manual_zoom.set(None);
                reader.resize_pages();
            }
        ));
        for (button, factor) in [(zoom_in, 1.25), (zoom_out, 0.8)] {
            button.connect_clicked(glib::clone!(
                #[weak]
                reader,
                move |_| {
                    reader.manual_zoom.set(Some((reader.scale.get() * factor).clamp(0.2, 4.0)));
                    reader.resize_pages();
                }
            ));
        }
        self.highlight.connect_clicked(glib::clone!(
            #[weak]
            reader,
            move |_| {
                reader.save_highlight();
            }
        ));

        let keys = gtk::EventControllerKey::new();
        keys.connect_key_pressed(glib::clone!(
            #[weak]
            reader,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |_, key, _, modifiers| {
                if !modifiers.contains(gdk::ModifierType::CONTROL_MASK) {
                    return glib::Propagation::Proceed;
                }
                match key {
                    gdk::Key::c => {
                        if let Some(selection) = reader.selection.borrow().as_ref() {
                            reader.widget.clipboard().set_text(&selection.quote);
                        }
                    }
                    gdk::Key::h => reader.save_highlight(),
                    _ => return glib::Propagation::Proceed,
                }
                glib::Propagation::Stop
            }
        ));
        self.page_list.add_controller(keys);
    }

    fn connect_viewport(self: &Rc<Self>) {
        let reader = self;
        self.scroll.hadjustment().connect_changed(glib::clone!(
            #[weak]
            reader,
            move |_| reader.queue_viewport()
        ));
        let vertical = self.scroll.vadjustment();
        vertical.connect_value_changed(glib::clone!(
            #[weak]
            reader,
            move |_| reader.viewport_changed()
        ));
        vertical.connect_changed(glib::clone!(
            #[weak]
            reader,
            move |_| reader.viewport_changed()
        ));
        self.page_list.connect_map(glib::clone!(
            #[weak]
            reader,
            move |_| reader.viewport_changed()
        ));
        self.page_list.connect_scale_factor_notify(glib::clone!(
            #[weak]
            reader,
            move |_| reader.queue_viewport()
        ));
    }

    fn create_view(self: &Rc<Self>, index: usize, image: Option<PageImage>) -> PageView {
        let canvas = gtk::DrawingArea::new();
        canvas.set_cursor_from_name(Some("text"));
        let reader = self;
        canvas.set_draw_func(glib::clone!(
            #[weak]
            reader,
            move |_, cr, width, height| {
                reader.draw_page(index, cr, f64::from(width), f64::from(height));
            }
        ));
        let click = gtk::GestureClick::builder().button(gdk::BUTTON_PRIMARY).build();
        click.connect_pressed(glib::clone!(
            #[weak]
            reader,
            move |_, count, x, y| reader.begin_selection(index, count, x, y)
        ));
        canvas.add_controller(click);
        let drag = gtk::GestureDrag::builder().button(gdk::BUTTON_PRIMARY).build();
        drag.connect_drag_update(glib::clone!(
            #[weak]
            reader,
            move |drag, dx, dy| {
                reader.select_drag(index, drag, dx, dy);
            }
        ));
        drag.connect_drag_end(glib::clone!(
            #[weak]
            reader,
            move |drag, dx, dy| {
                reader.select_drag(index, drag, dx, dy);
            }
        ));
        canvas.add_controller(drag);
        PageView { canvas, image }
    }

    fn page_index(&self) -> usize {
        let adjustment = self.scroll.vadjustment();
        let bottom = adjustment.upper() - adjustment.page_size();
        let pages = self.pages.borrow();
        if bottom > 0.5 && adjustment.value() >= bottom - 0.5 {
            return pages.len() - 1;
        }
        let top = adjustment.value() + f64::from(PAGE_MARGIN) + 0.5;
        pages.partition_point(|page| page.top <= top).saturating_sub(1)
    }

    fn page_count(&self) -> i32 {
        i32::try_from(self.pages.borrow().len()).unwrap_or(i32::MAX)
    }

    fn page_number(&self) -> i32 {
        i32::try_from(self.page_index() + 1).unwrap_or(self.page_count())
    }

    fn viewport_position(&self) -> ScrollTarget {
        let top = self.scroll.vadjustment().value() + f64::from(PAGE_MARGIN);
        let pages = self.pages.borrow();
        let index = pages.partition_point(|page| page.top <= top + 0.5).saturating_sub(1);
        let page = pages[index];
        let offset = (top - page.top).max(0.0) / f64::from(page.height);
        ScrollTarget { page: index, top: offset, kind: ScrollKind::Viewport }
    }

    fn provisional_jump(&self) -> Option<ScrollTarget> {
        let (target, offset) = self.provisional_jump.get()?;
        ((self.scroll.vadjustment().value() - offset).abs() < 0.5).then_some(target)
    }

    fn reading_position(&self) -> Option<ReadingPosition> {
        if !self.page_list.is_mapped()
            || self.pending_highlight.get().is_some()
            || self.provisional_jump().is_some()
        {
            return None;
        }
        let target = self.pending_scroll.get().unwrap_or_else(|| self.viewport_position());
        if !matches!(target.kind, ScrollKind::Viewport) {
            return None;
        }
        ReadingPosition::new(u32::try_from(target.page + 1).ok()?, target.top)
    }

    fn go_to_page(self: &Rc<Self>, number: i32) {
        let page = usize::try_from(number.clamp(1, self.page_count()) - 1).unwrap_or(0);
        self.scroll_to(ScrollTarget { page, top: 0.0, kind: ScrollKind::Viewport });
    }

    fn scroll_to(self: &Rc<Self>, target: ScrollTarget) {
        self.provisional_jump.set(None);
        self.render_target.set(None);
        self.pending_scroll.set(Some(target));
        self.viewport_changed();
    }

    fn fit_scale(&self) -> f64 {
        let rendering::PageSize { width, height } = self.largest_page.get();
        let available = self.scroll.hadjustment().page_size() - f64::from(2 * PAGE_MARGIN);
        let fit = if available > 0.0 { (available / width).min(4.0) } else { 1.0 };
        self.manual_zoom.get().unwrap_or(fit).min(16_384.0 / width.max(height))
    }

    fn resize_pages(self: &Rc<Self>) {
        let scale = self.fit_scale();
        if (self.scale.get() - scale).abs() > f64::EPSILON {
            self.layout_pages(scale);
        }
    }

    #[allow(clippy::cast_possible_truncation)] // Page edges are bounded before layout.
    fn layout_pages(self: &Rc<Self>, scale: f64) {
        let margin = f64::from(PAGE_MARGIN);
        if self.scale.replace(scale) > 0.0 && self.pending_scroll.get().is_none() {
            let target = self.provisional_jump().unwrap_or_else(|| self.viewport_position());
            self.pending_scroll.set(Some(target));
        }

        let mut top = margin;
        let mut width = 0;
        for page in self.pages.borrow_mut().iter_mut() {
            page.top = top;
            page.width = (page.size.width * scale).ceil() as i32;
            page.height = (page.size.height * scale).ceil() as i32;
            width = width.max(page.width);
            top += f64::from(page.height) + margin;
        }
        let width = width + 2 * PAGE_MARGIN;
        self.document_width.set(f64::from(width));
        self.document_height.set(top);
        self.page_list.set_size_request(width, top as i32);
        self.position_views();
        self.viewport_changed();
    }

    fn page_left(&self, page: ReaderPage) -> f64 {
        let inner_width = self.document_width.get().max(self.scroll.hadjustment().page_size());
        ((inner_width - f64::from(page.width)) / 2.0).floor()
    }

    fn apply_pending_scroll(&self) {
        let Some(target) = self.pending_scroll.get() else { return };
        let vertical = self.scroll.vadjustment();
        let horizontal = self.scroll.hadjustment();
        let height = vertical.page_size();
        let width = horizontal.page_size();
        if width <= 0.0
            || (vertical.upper() - self.document_height.get().max(height)).abs() > 1.0
            || (horizontal.upper() - self.document_width.get().max(width)).abs() > 1.0
            || (matches!(target.kind, ScrollKind::Restore)
                && self.pending_highlight.get().is_some())
        {
            return;
        }
        self.pending_scroll.set(None);
        let page = self.pages.borrow()[target.page];
        let top = page.top + target.top * f64::from(page.height);
        let margin = f64::from(PAGE_MARGIN);
        let mut y = top - margin;
        if let ScrollKind::Highlight { left } = target.kind {
            y = (top - height / 4.0).max(page.top - margin);
            let x = self.page_left(page) + f64::from(page.width) * left;
            if x < horizontal.value() || x >= horizontal.value() + width {
                horizontal.set_value(x - width / 4.0);
            }
        }
        vertical.set_value(y);
        if !matches!(target.kind, ScrollKind::Viewport) {
            self.render_target.set(Some(target.page));
            // Keep the intended point when dimensions or the bottom scroll limit are estimates.
            let value = vertical.value();
            let provisional = !self.sizes_ready.get()
                && (matches!(target.kind, ScrollKind::Highlight { .. }) || value + 0.5 < y);
            self.provisional_jump.set(provisional.then_some((target, value)));
        }
    }

    fn viewport_changed(self: &Rc<Self>) {
        let vertical = self.scroll.vadjustment();
        let number = self.page_number();
        if self.current_page.replace(number) != number {
            self.page_number.set_text(&number.to_string());
        }
        let value = vertical.value();
        let previous = self.last_scroll.replace(value);
        if (value - previous).abs() > 0.5 {
            self.scrolling_down.set(value > previous);
        }
        self.queue_viewport();
    }

    fn queue_viewport(self: &Rc<Self>) {
        if self.viewport_queued.replace(true) {
            return;
        }
        // Adjustment signals can run during GTK allocation. Scroll and update widgets afterward.
        let reader = Rc::downgrade(self);
        glib::idle_add_local_once(move || {
            if let Some(reader) = reader.upgrade() {
                reader.viewport_queued.set(false);
                reader.update_views();
            }
        });
    }

    fn visible_pages(&self) -> Range<usize> {
        let vertical = self.scroll.vadjustment();
        let top = vertical.value();
        let bottom = top + vertical.page_size();
        let pages = self.pages.borrow();
        let first = pages.partition_point(|page| page.top + f64::from(page.height) <= top);
        let last = pages.partition_point(|page| page.top < bottom);
        first..last
    }

    fn update_views(self: &Rc<Self>) {
        if !self.page_list.is_mapped() || self.scroll.vadjustment().page_size() <= 0.0 {
            return;
        }
        self.resize_pages();
        self.apply_pending_scroll();
        if self.pending_highlight.get().is_some()
            || self.pending_scroll.get().is_some_and(|t| !matches!(t.kind, ScrollKind::Viewport))
        {
            return;
        }
        let visible = self.visible_pages();
        let nearby =
            visible.start.saturating_sub(1)..(visible.end + 1).min(self.pages.borrow().len());
        {
            let mut views = self.views.borrow_mut();
            views.retain(|index, view| {
                let keep = nearby.contains(index);
                if !keep {
                    self.page_list.remove(&view.canvas);
                }
                keep
            });
            let pages = self.pages.borrow();
            for index in nearby {
                views.entry(index).or_insert_with(|| {
                    let image = self.cached_page(index);
                    let view = self.create_view(index, image);
                    let page = pages[index];
                    view.canvas.set_size_request(page.width, page.height);
                    self.page_list.put(&view.canvas, self.page_left(page), page.top);
                    view
                });
            }
        }
        self.position_views();
        self.request_render(visible);
    }

    fn position_views(&self) {
        let pages = self.pages.borrow();
        for (&index, view) in self.views.borrow().iter() {
            let page = pages[index];
            if view.canvas.width_request() != page.width
                || view.canvas.height_request() != page.height
            {
                view.canvas.set_size_request(page.width, page.height);
            }
            let position = (self.page_left(page), page.top);
            if self.page_list.child_position(&view.canvas) != position {
                self.page_list.move_(&view.canvas, position.0, position.1);
            }
        }
    }

    fn cached_page(&self, index: usize) -> Option<PageImage> {
        let mut cache = self.cache.borrow_mut();
        let position = cache.iter().position(|(page, _)| *page == index)?;
        let item = cache.remove(position)?;
        let image = item.1.clone();
        cache.push_back(item);
        Some(image)
    }

    fn request_render(&self, visible: Range<usize>) {
        if self.rendering.get().is_some() {
            return;
        }
        let factor = self.page_list.scale_factor();
        let pages = self.pages.borrow();
        let views = self.views.borrow();
        let before = visible.start.checked_sub(1);
        let after = (visible.end < pages.len()).then_some(visible.end);
        let ahead = if self.scrolling_down.get() { [after, before] } else { [before, after] };
        let start = self.render_target.take().filter(|index| visible.contains(index));
        let request =
            start.into_iter().chain(visible).chain(ahead.into_iter().flatten()).find_map(|index| {
                let page = pages[index];
                let drawn = views.get(&index).and_then(|view| view.image.as_ref());
                let request =
                    rendering::Request::for_canvas(index, page.width, page.height, factor);
                let pixels = Some(request.pixels);
                (page.failed != pixels && drawn.is_none_or(|image| image.pixels != pixels))
                    .then_some(request)
            });
        if let Some(request) = request
            && self.requests.try_send(request).is_ok()
        {
            self.rendering.set(Some(request));
        }
    }

    fn connect_renderer(self: &Rc<Self>, events: async_channel::Receiver<rendering::Event>) {
        let reader = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            while let Ok(event) = events.recv().await {
                let Some(reader) = reader.upgrade() else { break };
                match event {
                    rendering::Event::Sizes(sizes) => reader.update_sizes(sizes),
                    rendering::Event::SizesReady => {
                        reader.sizes_ready.set(true);
                        reader.provisional_jump.set(None);
                        reader.queue_viewport();
                    }
                    rendering::Event::Preview(raster) => reader.store_raster(0, None, raster),
                    rendering::Event::Rendered(request, result) => {
                        reader.rendering.set(None);
                        match result {
                            Ok(raster) => {
                                reader.store_raster(request.index, Some(request.pixels), raster);
                            }
                            Err(error) => {
                                reader.pages.borrow_mut()[request.index].failed =
                                    Some(request.pixels);
                                if reader.visible_pages().contains(&request.index) {
                                    reader.toast(&format!("Couldn't render page: {error}"));
                                }
                            }
                        }
                        reader.queue_viewport();
                    }
                }
            }
        });
    }

    fn update_sizes(
        self: &Rc<Self>,
        sizes: impl IntoIterator<Item = (usize, rendering::PageSize)>,
    ) {
        let mut changed = false;
        let mut largest = self.largest_page.get();
        {
            let mut pages = self.pages.borrow_mut();
            for (index, size) in sizes {
                if pages[index].size != size {
                    pages[index].size = size;
                    largest = largest.covering(size);
                    changed = true;
                }
            }
        }
        if changed {
            self.largest_page.set(largest);
            self.layout_pages(self.fit_scale());
        }
    }

    fn store_raster(
        self: &Rc<Self>,
        index: usize,
        pixels: Option<(i32, i32)>,
        raster: rendering::Raster,
    ) {
        self.update_sizes([(index, raster.size)]);
        let bytes = raster.pixels.as_ref().len();
        let image = PageImage { pixels, bytes, surface: raster.pixels.into_inner() };
        if let Some(view) = self.views.borrow_mut().get_mut(&index) {
            view.image = Some(image.clone());
            view.canvas.queue_draw();
        }
        let mut cache = self.cache.borrow_mut();
        cache.retain(|(page, _)| *page != index);
        let mut used: usize = cache.iter().map(|(_, image)| image.bytes).sum();
        while used + bytes > CACHE_BYTES {
            let Some((_, evicted)) = cache.pop_front() else { break };
            used -= evicted.bytes;
        }
        cache.push_back((index, image));
    }

    fn redraw_pages(&self) {
        for view in self.views.borrow().values() {
            view.canvas.queue_draw();
        }
    }

    fn draw_page(&self, index: usize, cr: &cairo::Context, width: f64, height: f64) {
        let views = self.views.borrow();
        let Some(image) = views.get(&index).and_then(|view| view.image.as_ref()) else {
            cr.set_source_rgb(1.0, 1.0, 1.0);
            let _ = cr.paint();
            return;
        };
        let _ = cr.save();
        cr.scale(
            width / f64::from(image.surface.width()),
            height / f64::from(image.surface.height()),
        );
        if cr.set_source_surface(&image.surface, 0.0, 0.0).is_ok() {
            let _ = cr.paint();
        }
        let _ = cr.restore();

        cr.set_source_rgba(1.0, 0.80, 0.12, 0.36);
        let number = u32::try_from(index + 1).unwrap_or_default();
        for highlight in self.highlights.borrow().iter() {
            if highlight.selection.page == number {
                paint_rectangles(cr, &highlight.selection.rectangles, width, height);
            }
        }
        if let Some(selection) = self.selection.borrow().as_ref().filter(|s| s.page == number) {
            cr.set_source_rgba(0.22, 0.49, 0.89, 0.30);
            paint_rectangles(cr, &selection.rectangles, width, height);
        }
    }

    fn begin_selection(self: &Rc<Self>, index: usize, count: i32, x: f64, y: f64) {
        self.focus();
        let unit = match count {
            2 => SelectionUnit::Word,
            3 => SelectionUnit::Paragraph,
            _ => SelectionUnit::Glyph,
        };
        let scale = self.scale.get();
        let from = (x / scale, y / scale);
        self.selection_drag.set(Some(SelectionDrag { index, unit, from, to: from }));
        if matches!(unit, SelectionUnit::Glyph) {
            self.set_selection(None);
        } else {
            self.update_selection();
        }
    }

    fn select_drag(self: &Rc<Self>, index: usize, drag: &gtk::GestureDrag, dx: f64, dy: f64) {
        let Some(mut selection) =
            self.selection_drag.get().filter(|selection| selection.index == index)
        else {
            return;
        };
        let Some((x, y)) = drag.start_point() else { return };
        let scale = self.scale.get();
        selection.to = ((x + dx) / scale, (y + dy) / scale);
        self.selection_drag.set(Some(selection));
        if matches!(selection.unit, SelectionUnit::Glyph) && dx.hypot(dy) < 3.0 {
            self.set_selection(None);
        } else {
            self.update_selection();
        }
    }

    fn update_selection(self: &Rc<Self>) {
        let Some(SelectionDrag { index, unit, from, to }) = self.selection_drag.get() else {
            return;
        };
        let style = match unit {
            SelectionUnit::Glyph => SelectionStyle::Glyph,
            SelectionUnit::Word => SelectionStyle::Word,
            SelectionUnit::Paragraph => {
                let Some(page) = u32::try_from(index + 1).ok() else { return };
                let layouts = self.paragraphs.borrow();
                match layouts.as_ref().filter(|(current, _)| *current == index) {
                    Some((_, ParagraphLayout::Loading)) => return,
                    Some((_, ParagraphLayout::Ready(Some(paragraphs)))) => {
                        let size = self.pages.borrow()[index].size;
                        let normalized = |(x, y)| (x / size.width, y / size.height);
                        self.set_selection(paragraphs.select(
                            page,
                            normalized(from),
                            normalized(to),
                        ));
                        return;
                    }
                    Some((_, ParagraphLayout::Ready(None))) => SelectionStyle::Line,
                    None => {
                        drop(layouts);
                        self.set_selection(None);
                        self.load_paragraphs(index, page);
                        return;
                    }
                }
            }
        };
        self.set_selection(self.select(index, from, to, style));
    }

    fn load_paragraphs(self: &Rc<Self>, index: usize, page: u32) {
        self.paragraphs.replace(Some((index, ParagraphLayout::Loading)));
        let path = self.path.clone();
        let reader = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let layout = core(async move {
                tokio::task::spawn_blocking(move || selection::Paragraphs::read(&path, page))
                    .await
                    .ok()
                    .flatten()
            })
            .await;
            let Some(reader) = reader.upgrade() else { return };
            if reader.paragraphs.borrow().as_ref().is_some_and(|(current, _)| *current == index) {
                reader.paragraphs.replace(Some((index, ParagraphLayout::Ready(layout))));
                if reader.selection_drag.get().is_some_and(|selection| {
                    selection.index == index && matches!(selection.unit, SelectionUnit::Paragraph)
                }) {
                    reader.update_selection();
                }
            }
        });
    }

    fn select(
        &self,
        index: usize,
        from: (f64, f64),
        to: (f64, f64),
        style: SelectionStyle,
    ) -> Option<Selection> {
        let view = *self.pages.borrow().get(index)?;
        let index = i32::try_from(index).ok()?;
        let mut page = self.selection_page.borrow_mut();
        if page.as_ref().is_none_or(|page| page.index() != index) {
            let document =
                self.selection_document.get_or_init(|| rendering::open_document(&self.path).ok());
            *page = document.as_ref()?.page(index);
        }
        view.select(page.as_ref()?, from, to, style)
    }

    fn set_selection(&self, selection: Option<Selection>) {
        self.highlight.set_sensitive(selection.is_some() && !self.saving.get());
        self.selection.replace(selection);
        self.redraw_pages();
    }

    fn jump_to_highlight(self: &Rc<Self>, highlight: Id) {
        self.pending_highlight.set(Some(highlight));
        self.refresh_highlights();
    }

    fn reveal_highlight(self: &Rc<Self>, id: Id) {
        let highlights = self.highlights.borrow();
        let highlight = highlights.iter().find(|highlight| highlight.note == id);
        let target = highlight.and_then(|highlight| {
            let selection = &highlight.selection;
            let page = usize::try_from(selection.page.checked_sub(1)?).ok()?;
            let edges = selection
                .rectangles
                .iter()
                .map(|rect| rect.fractions())
                .min_by(|a, b| a[1].total_cmp(&b[1]))?;
            (page < self.pages.borrow().len()).then_some(ScrollTarget {
                page,
                top: edges[1],
                kind: ScrollKind::Highlight { left: edges[0] },
            })
        });
        if let Some(target) = target {
            self.scroll_to(target);
        } else {
            self.toast("This highlight isn't available for this PDF");
            self.queue_viewport();
        }
    }

    pub fn refresh_highlights(self: &Rc<Self>) {
        let request = self.refreshing.get().wrapping_add(1);
        self.refreshing.set(request);
        let Source { space, note, hash } = self.source;
        let state = self.state.clone();
        let reader = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let result = core(async move { state.pdf_highlights(space, note, hash).await }).await;
            let Some(reader) = reader.upgrade().filter(|view| view.refreshing.get() == request)
            else {
                return;
            };
            match result {
                Ok(highlights) => {
                    reader.highlights.replace(highlights);
                    reader.redraw_pages();
                    if let Some(highlight) = reader.pending_highlight.take() {
                        reader.reveal_highlight(highlight);
                    }
                }
                Err(error) => {
                    reader.pending_highlight.set(None);
                    reader.queue_viewport();
                    reader.toast(&format!("Couldn't load highlights: {error}"));
                }
            }
        });
    }

    fn save_highlight(self: &Rc<Self>) {
        let Some(selection) = self.selection.borrow().clone() else {
            return;
        };
        if self.saving.replace(true) {
            return;
        }
        self.highlight.set_sensitive(false);
        let Source { space, note, hash } = self.source;
        let state = self.state.clone();
        let reader = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let saving = selection.clone();
            let result =
                core(async move { state.add_pdf_highlight(space, note, hash, saving).await }).await;
            let Some(reader) = reader.upgrade() else {
                return;
            };
            reader.saving.set(false);
            match result {
                Ok(highlight) => {
                    if reader.selection.borrow().as_ref() == Some(&selection) {
                        reader.set_selection(None);
                    }
                    reader.refresh_highlights();
                    let toast = adw::Toast::new("Highlight saved");
                    toast.set_button_label(Some("Copy link"));
                    let link = zib_core::pdf::highlight_link(note, highlight, &selection.quote);
                    let clipboard = reader.widget.clipboard();
                    toast.connect_button_clicked(move |_| clipboard.set_text(&link));
                    reader.toasts.add_toast(toast);
                }
                Err(error) => reader.toast(&format!("Couldn't save the highlight: {error}")),
            }
            reader.highlight.set_sensitive(reader.selection.borrow().is_some());
        });
    }

    fn toast(&self, text: &str) {
        self.toasts.add_toast(adw::Toast::new(text));
    }
}

impl ReaderPage {
    fn select(
        &self,
        page: &Page,
        from: (f64, f64),
        to: (f64, f64),
        style: SelectionStyle,
    ) -> Option<Selection> {
        let mut area = poppler::Rectangle::new();
        area.set_x1(from.0.clamp(0.0, self.size.width));
        area.set_y1(from.1.clamp(0.0, self.size.height));
        area.set_x2(to.0.clamp(0.0, self.size.width));
        area.set_y2(to.1.clamp(0.0, self.size.height));

        let quote = page.selected_text(style, &mut area)?.trim().to_owned();
        if quote.is_empty() {
            return None;
        }
        // The region stores integer coordinates. A larger scale preserves sub-point precision.
        let precision = 16.0;
        let region = page.selected_region(precision, style, &mut area)?;
        let rectangles: Vec<_> = (0..region.num_rectangles())
            .filter_map(|index| {
                let rect = region.rectangle(index);
                let left = f64::from(rect.x());
                let top = f64::from(rect.y());
                Rect::from_fractions([
                    left / (self.size.width * precision),
                    top / (self.size.height * precision),
                    (left + f64::from(rect.width())) / (self.size.width * precision),
                    (top + f64::from(rect.height())) / (self.size.height * precision),
                ])
            })
            .collect();
        let page = u32::try_from(page.index() + 1).ok()?;
        (!rectangles.is_empty()).then_some(Selection { page, quote, rectangles })
    }
}

fn paint_rectangles(cr: &cairo::Context, rectangles: &[Rect], width: f64, height: f64) {
    for rect in rectangles {
        let [left, top, right, bottom] = rect.fractions();
        cr.rectangle(left * width, top * height, (right - left) * width, (bottom - top) * height);
    }
    let _ = cr.fill();
}

fn icon(name: &str, tooltip: &str) -> gtk::Button {
    let button = gtk::Button::from_icon_name(name);
    button.set_tooltip_text(Some(tooltip));
    button
}

#[cfg(test)]
mod tests {
    use gtk::gio;
    use zib_core::channel::Dirs;

    use super::*;
    use crate::test_support::{init_gtk, present, until};

    #[test]
    fn multiple_clicks_and_drags_select_whole_words_and_paragraphs() {
        init_gtk();
        let runtime = crate::app::test_runtime();
        let root = tempfile::tempdir().unwrap();
        let state = runtime.block_on(State::for_test(Dirs::under(root.path()))).unwrap();
        let (space, note) = runtime.block_on(async {
            let space = state.spaces().await[0].0;
            let wrap = "These words make the paragraph wrap onto another line. ".repeat(4);
            let body = format!(
                "Alpha bravo charlie. {wrap}\n\nDelta echo foxtrot. {wrap}\n\nGolf hotel india."
            );
            let note = state.create_note(space, &body).await.unwrap();
            let bytes = state.print(&[note], false).await.unwrap();
            let note = state
                .add_bytes(space, bytes, "Selection.pdf".into(), MEDIA_TYPE.into())
                .await
                .unwrap();
            (space, note)
        });
        let app = adw::Application::builder()
            .application_id("systems.thoughtfull.Zibaldone.PdfSelectionTest")
            .flags(gio::ApplicationFlags::NON_UNIQUE)
            .build();
        app.register(None::<&gio::Cancellable>).unwrap();
        let window = Window::new(&app, state);
        present(&window.gtk_window());
        window.open_note(space, note);
        until(|| {
            window
                .inner()
                .pdf
                .borrow()
                .as_ref()
                .is_some_and(|r| r.views.borrow().get(&0).is_some_and(|view| view.image.is_some()))
        });
        let reader = window.inner().pdf.borrow().clone().unwrap();
        let document = rendering::open_document(&reader.path).unwrap();
        let page = document.page(0).unwrap();
        let point = |text| {
            let matches = page.find_text(text);
            let area = &matches[0];
            ((area.x1() + area.x2()) / 2.0, page.size().1 - (area.y1() + area.y2()) / 2.0)
        };
        let press = |count, word| {
            let (x, y) = point(word);
            let scale = reader.scale.get();
            reader.begin_selection(0, count, x * scale, y * scale);
        };
        let drag = |word| {
            let mut selection = reader.selection_drag.get().unwrap();
            selection.to = point(word);
            reader.selection_drag.set(Some(selection));
            reader.update_selection();
        };
        let quote = || reader.selection.borrow().as_ref().unwrap().quote.clone();
        press(2, "bravo");
        assert_eq!(quote(), "bravo");
        drag("charlie");
        assert!(quote().starts_with("bravo charlie"));
        drag("Alpha");
        assert_eq!(quote(), "Alpha bravo");

        press(3, "echo");
        until(|| reader.selection.borrow().is_some());
        assert!(quote().starts_with("Delta echo foxtrot"));
        assert!(!quote().contains("Golf"));
        assert!(reader.selection.borrow().as_ref().unwrap().rectangles.len() > 1);
        drag("bravo");
        assert!(quote().starts_with("Alpha bravo charlie"));
        assert!(quote().contains("\n\nDelta echo foxtrot"));
        drag("hotel");
        assert!(quote().starts_with("Delta echo foxtrot"));
        assert!(quote().ends_with("Golf hotel india."));
        window.gtk_window().close();
        rendering::finish();
    }

    #[test]
    fn a_saved_page_renders_first_and_keeps_its_offset_when_sizes_arrive() {
        init_gtk();
        let runtime = crate::app::test_runtime();
        let root = tempfile::tempdir().unwrap();
        let state = runtime.block_on(State::for_test(Dirs::under(root.path()))).unwrap();
        let space = runtime.block_on(state.spaces())[0].0;
        let source = Source { space, note: Id::generate(), hash: FileHash::of(b"PDF") };
        let (updates, events) = async_channel::bounded(2);
        let (requests, work) = async_channel::bounded(1);
        let first = rendering::PageSize { width: 600.0, height: 260.0 };
        let saved_size = rendering::PageSize { width: 600.0, height: 450.0 };
        let opened = rendering::Opened {
            count: 4,
            first,
            events,
            path: PathBuf::new(),
            requests,
            start: Some((2, saved_size)),
        };
        let saved = ReadingPosition::new(3, 0.8).unwrap();
        let reader =
            Reader::new(state, source, opened, None, Some(saved), adw::ToastOverlay::new());
        let window = gtk::Window::builder()
            .default_width(700)
            .default_height(520)
            .child(&reader.widget)
            .build();
        present(&window);
        until(|| !work.is_empty());
        assert_eq!(work.try_recv().unwrap().index, 2);
        assert!(!reader.views.borrow().contains_key(&0));
        assert!(!reader.sizes_ready.get());
        assert!(reader.provisional_jump().is_some());

        let sizes = vec![
            (1, rendering::PageSize { width: 600.0, height: 700.0 }),
            (3, rendering::PageSize { width: 600.0, height: 800.0 }),
        ];
        updates.try_send(rendering::Event::Sizes(sizes)).unwrap();
        updates.try_send(rendering::Event::SizesReady).unwrap();
        until(|| reader.sizes_ready.get() && reader.pending_scroll.get().is_none());
        assert_eq!(reader.reading_position(), Some(saved));
        window.close();
    }

    #[test]
    fn highlight_jump_survives_the_first_layout_and_late_page_sizes() {
        init_gtk();
        let runtime = crate::app::test_runtime();
        let root = tempfile::tempdir().unwrap();
        let state = runtime.block_on(State::for_test(Dirs::under(root.path()))).unwrap();
        let space = runtime.block_on(state.spaces())[0].0;
        let source = Source { space, note: Id::generate(), hash: FileHash::of(b"PDF") };
        let (updates, events) = async_channel::bounded(2);
        let (requests, work) = async_channel::bounded(1);
        let first = rendering::PageSize { width: 600.0, height: 800.0 };
        let opened = rendering::Opened {
            count: 3,
            first,
            events,
            path: PathBuf::new(),
            requests,
            start: None,
        };
        let reader = Reader::new(state, source, opened, None, None, adw::ToastOverlay::new());
        reader.scroll_to(ScrollTarget {
            page: 2,
            top: 0.83,
            kind: ScrollKind::Highlight { left: 0.20 },
        });
        let window = gtk::Window::builder()
            .default_width(700)
            .default_height(500)
            .child(&reader.widget)
            .build();
        present(&window);
        until(|| !work.is_empty());
        let request = work.try_recv().unwrap();
        assert_eq!(request.index, 2);
        assert!(!reader.views.borrow().contains_key(&0));
        assert!(!reader.sizes_ready.get());

        reader.highlights.borrow_mut().push(Highlight {
            note: Id::generate(),
            selection: Selection {
                page: 3,
                quote: "The target".into(),
                rectangles: vec![Rect::from_fractions([0.20, 0.83, 0.36, 0.88]).unwrap()],
            },
        });
        let pixel = || {
            let mut surface = cairo::ImageSurface::create(cairo::Format::Rgb24, 100, 100).unwrap();
            {
                let cr = cairo::Context::new(&surface).unwrap();
                reader.draw_page(2, &cr, 100.0, 100.0);
            }
            let offset = 85 * usize::try_from(surface.stride()).unwrap() + 25 * 4;
            let pixel = surface.data().unwrap()[offset..offset + 4].try_into().unwrap();
            u32::from_ne_bytes(pixel) & 0x00ff_ffff
        };
        assert_eq!(pixel(), 0x00ff_ffff);
        let page = cairo::ImageSurface::create(cairo::Format::Rgb24, 100, 100).unwrap();
        {
            let cr = cairo::Context::new(&page).unwrap();
            cr.set_source_rgb(1.0, 1.0, 1.0);
            cr.paint().unwrap();
        }
        let raster = rendering::Raster { size: first, pixels: page.take_data().unwrap() };
        reader.store_raster(2, Some(request.pixels), raster);
        assert_ne!(pixel(), 0x00ff_ffff);

        let sizes = vec![
            (1, rendering::PageSize { width: 1200.0, height: 950.0 }),
            (2, rendering::PageSize { width: 400.0, height: 300.0 }),
        ];
        updates.try_send(rendering::Event::Sizes(sizes)).unwrap();
        updates.try_send(rendering::Event::SizesReady).unwrap();
        until(|| reader.sizes_ready.get() && reader.pending_scroll.get().is_none());
        present(&window);
        let page = reader.pages.borrow()[2];
        let vertical = reader.scroll.vadjustment();
        let top = page.top + f64::from(page.height) * 0.83;
        assert!(vertical.value() > 0.0);
        assert!((vertical.value()..vertical.value() + vertical.page_size()).contains(&top));
        window.close();
    }

    #[test]
    fn a_pdf_embed_shows_the_first_page_and_links_to_the_reader() {
        init_gtk();
        let runtime = crate::app::test_runtime();
        let root = tempfile::tempdir().unwrap();
        let state = runtime.block_on(State::for_test(Dirs::under(root.path()))).unwrap();
        let (space, document, host, body) = runtime.block_on(async {
            let space = state.spaces().await[0].0;
            let page = state.create_note(space, "Text on the first page.").await.unwrap();
            let pdf = state.print(&[page], false).await.unwrap();
            let path = root.path().join("Reference.pdf");
            std::fs::write(&path, pdf).unwrap();
            let document = state.add_file(space, path, MEDIA_TYPE.into()).await.unwrap();
            assert_eq!(state.note(space, document).await.unwrap().type_name, schema::PDF);
            let body = format!("Reference material\n\n![[{document}]]\n");
            let host = state.create_note(space, &body).await.unwrap();
            (space, document, host, body)
        });
        let app = adw::Application::builder()
            .application_id("systems.thoughtfull.Zibaldone.PdfEmbedTest")
            .flags(gio::ApplicationFlags::NON_UNIQUE)
            .build();
        app.register(None::<&gio::Cancellable>).unwrap();
        let window = Window::new(&app, state);
        present(&window.gtk_window());
        window.open_note(space, host);
        let widget = &window.inner().widget;
        until(|| widget.text().as_deref() == Some(body.as_str()));
        until(|| widget.measure(gtk::Orientation::Vertical, 600).1 >= 400);

        let offset = body.find("![[").unwrap();
        window.open_link(zib_core::editing::link_at(&body, offset).unwrap());
        until(|| {
            window
                .inner()
                .pdf
                .borrow()
                .as_ref()
                .is_some_and(|reader| reader.source.note == document && reader.widget.is_mapped())
        });
        window.gtk_window().close();
        rendering::finish();
    }

    #[test]
    fn notes_pane_is_restored_per_pdf_after_restart() {
        init_gtk();
        let runtime = crate::app::test_runtime();
        let root = tempfile::tempdir().unwrap();
        let dirs = Dirs::under(root.path());
        let state = runtime.block_on(State::for_test(dirs.clone())).unwrap();
        let (space, first, second) = runtime.block_on(async {
            let space = state.spaces().await[0].0;
            let page = state.create_note(space, "A single page.").await.unwrap();
            let bytes = state.print(&[page], false).await.unwrap();
            let first = state
                .add_bytes(space, bytes.clone(), "First.pdf".into(), MEDIA_TYPE.into())
                .await
                .unwrap();
            let second = state
                .add_bytes(space, bytes, "Second.pdf".into(), MEDIA_TYPE.into())
                .await
                .unwrap();
            (space, first, second)
        });
        let app = adw::Application::builder()
            .application_id("systems.thoughtfull.Zibaldone.PdfNotesPaneTest")
            .flags(gio::ApplicationFlags::NON_UNIQUE)
            .build();
        app.register(None::<&gio::Cancellable>).unwrap();
        let open =
            |window: &Window, note| {
                window.open_note(space, note);
                until(|| {
                    window.inner().pdf.borrow().as_ref().is_some_and(|reader| {
                        reader.source.note == note && reader.widget.is_mapped()
                    })
                });
            };
        let window = Window::new(&app, state.clone());
        present(&window.gtk_window());
        open(&window, first);
        assert!(!window.inner().widget.is_mapped());
        window.inner().pdf_toggle.emit_clicked();
        open(&window, second);
        assert!(!window.inner().widget.is_mapped());
        open(&window, first);
        assert!(window.inner().widget.is_mapped());
        window.gtk_window().close();
        runtime.block_on(state.finish());
        window.gtk_window().destroy();

        let state = runtime.block_on(State::for_test(dirs)).unwrap();
        let window = Window::new(&app, state);
        present(&window.gtk_window());
        open(&window, first);
        assert!(window.inner().widget.is_mapped());
        window.inner().pdf_toggle.emit_clicked();
        window.gtk_window().close();
        present(&window.gtk_window());
        open(&window, first);
        assert!(!window.inner().widget.is_mapped());
        window.gtk_window().close();
        rendering::finish();
    }

    #[test]
    fn each_pdf_restores_its_reading_position_and_highlight_links_take_precedence() {
        init_gtk();
        let runtime = crate::app::test_runtime();
        let root = tempfile::tempdir().unwrap();
        let dirs = Dirs::under(root.path());
        let state = runtime.block_on(State::for_test(dirs.clone())).unwrap();
        let (space, file, other) = runtime.block_on(async {
            let space = state.spaces().await[0].0;
            let first = state.create_note(space, "Some text to read.").await.unwrap();
            let second = state.create_note(space, "More text.").await.unwrap();
            let third = state.create_note(space, "The last page.").await.unwrap();
            let bytes = state.print(&[first, second, third], false).await.unwrap();
            let file = state
                .add_bytes(space, bytes.clone(), "Reading.pdf".into(), MEDIA_TYPE.into())
                .await
                .unwrap();
            let other =
                state.add_bytes(space, bytes, "Other.pdf".into(), MEDIA_TYPE.into()).await.unwrap();
            (space, file, other)
        });
        let app = adw::Application::builder()
            .application_id("systems.thoughtfull.Zibaldone.PdfReadingPositionTest")
            .flags(gio::ApplicationFlags::NON_UNIQUE)
            .build();
        app.register(None::<&gio::Cancellable>).unwrap();
        let open = |window: &Window, note| {
            window.open_note(space, note);
            until(|| {
                window.inner().pdf.borrow().as_ref().is_some_and(|reader| {
                    reader.source.note == note
                        && reader.sizes_ready.get()
                        && reader.pending_scroll.get().is_none()
                        && !reader.views.borrow().is_empty()
                })
            });
            window.inner().pdf.borrow().clone().unwrap()
        };
        let window = Window::new(&app, state.clone());
        present(&window.gtk_window());
        let reader = open(&window, file);
        let page = reader.pages.borrow()[1];
        let vertical = reader.scroll.vadjustment();
        assert_eq!(reader.page_count(), 3);
        vertical.set_value(page.top + f64::from(page.height) * 0.43 - f64::from(PAGE_MARGIN));
        let expected = reader.reading_position().unwrap();
        assert_eq!(expected, ReadingPosition::new(2, 0.43).unwrap());
        let other_reader = open(&window, other);
        assert!(other_reader.scroll.vadjustment().value().abs() < 0.1);
        let reader = open(&window, file);
        assert_eq!(reader.reading_position(), Some(expected));
        let page = reader.pages.borrow()[1];
        reader
            .scroll
            .vadjustment()
            .set_value(page.top + f64::from(page.height) * 0.65 - f64::from(PAGE_MARGIN));
        let expected = reader.reading_position().unwrap();
        let finished = Rc::new(Cell::new(false));
        glib::spawn_future_local({
            let finished = finished.clone();
            let window = window.clone();
            async move {
                window.finish_pdf_reading_position().await;
                finished.set(true);
            }
        });
        until(|| finished.get());
        runtime.block_on(state.finish());
        window.gtk_window().destroy();

        let state = runtime.block_on(State::for_test(dirs)).unwrap();
        let window = Window::new(&app, state.clone());
        window.gtk_window().set_default_size(920, 650);
        present(&window.gtk_window());
        let reader = open(&window, file);
        let restored = reader.reading_position().unwrap();
        assert_eq!(restored.page(), expected.page());
        assert!((restored.top() - expected.top()).abs() < 0.002);

        let selection = Selection {
            page: 1,
            quote: "Some text to read.".into(),
            rectangles: vec![Rect::from_fractions([0.1, 0.2, 0.3, 0.22]).unwrap()],
        };
        let highlight = runtime
            .block_on(state.add_pdf_highlight(space, file, reader.source.hash, selection))
            .unwrap();
        open(&window, other);
        window.open_uri(&zib_core::pdf::highlight_uri(file, highlight));
        until(|| {
            window.inner().pdf.borrow().as_ref().is_some_and(|reader| {
                reader.source.note == file
                    && reader.pending_highlight.get().is_none()
                    && reader.pending_scroll.get().is_none()
                    && reader.highlights.borrow().iter().any(|item| item.note == highlight)
            })
        });
        assert_eq!(window.inner().pdf.borrow().as_ref().unwrap().page_number(), 1);
        window.gtk_window().close();
        rendering::finish();
    }

    #[test]
    fn scrolling_a_pdf_and_following_a_link_to_a_saved_highlight() {
        init_gtk();
        let runtime = crate::app::test_runtime();
        let root = tempfile::tempdir().unwrap();
        let state = runtime.block_on(State::for_test(Dirs::under(root.path()))).unwrap();
        let (space, file) = runtime.block_on(async {
            let space = state.spaces().await[0].0;
            let first = state.create_note(space, "The first page.").await.unwrap();
            let second = state.create_note(space, "A passage to highlight.").await.unwrap();
            let third = state.create_note(space, "The third page.").await.unwrap();
            let bytes = state.print(&[first, second, third], false).await.unwrap();
            let path = root.path().join("Reading.pdf");
            std::fs::write(&path, bytes).unwrap();
            let file = state.add_file(space, path, "application/pdf".into()).await.unwrap();
            (space, file)
        });
        let app = adw::Application::builder()
            .application_id("systems.thoughtfull.Zibaldone.PdfReaderTest")
            .flags(gio::ApplicationFlags::NON_UNIQUE)
            .build();
        app.register(None::<&gio::Cancellable>).unwrap();
        let window = Window::new(&app, state.clone());
        present(&window.gtk_window());
        window.open_note(space, file);
        until(|| window.inner().pdf.borrow().as_ref().is_some_and(|r| r.widget.is_mapped()));
        let reader = window.inner().pdf.borrow().clone().unwrap();
        assert_eq!(reader.widget.root(), Some(window.gtk_window().upcast()));
        assert!(!window.inner().widget.is_mapped());
        until(|| {
            let views = reader.views.borrow();
            (0..2).all(|index| views.get(&index).is_some_and(|page| page.image.is_some()))
        });
        let vertical = reader.scroll.vadjustment();
        until(|| {
            vertical.upper() > 2.0 * vertical.page_size()
                && reader.sizes_ready.get()
                && reader.pending_scroll.get().is_none()
        });
        let second_page = reader.pages.borrow()[1];
        vertical.set_value(second_page.top - f64::from(PAGE_MARGIN) + 8.0);
        assert_eq!(reader.page_number(), 2);
        let selection = reader
            .select(
                1,
                (0.0, 0.0),
                (second_page.size.width, second_page.size.height * 0.3),
                SelectionStyle::Glyph,
            )
            .unwrap();
        assert_eq!(selection.quote, "A passage to highlight.");
        assert!(selection.rectangles.iter().all(|rect| rect.fractions()[1] < 0.35));
        reader.set_selection(Some(selection.clone()));
        reader.highlight.emit_clicked();
        until(|| reader.highlights.borrow().len() == 1);
        assert!(!reader.highlight.is_sensitive());
        let saved = reader.highlights.borrow()[0].clone();
        assert_eq!(saved.selection, selection);
        assert_eq!(state.backlinks(file), vec![(space, saved.note)]);
        assert_eq!(reader.page_number(), 2);
        let reader_width = reader.widget.width();
        window.inner().pdf_toggle.emit_clicked();
        until(|| {
            window.inner().widget.is_mapped()
                && reader.widget.width() < reader_width
                && reader.pending_scroll.get().is_none()
                && reader.page_number() == 2
        });
        assert!(Rc::ptr_eq(window.inner().pdf.borrow().as_ref().unwrap(), &reader));
        until(|| window.inner().pdf_toggle.is_sensitive());
        window.inner().pdf_toggle.emit_clicked();
        until(|| {
            !window.inner().widget.is_mapped()
                && reader.widget.width() == reader_width
                && reader.page_number() == 2
        });
        until(|| window.inner().pdf_toggle.is_sensitive());
        window.inner().pdf_toggle.emit_clicked();
        window.open_note(space, saved.note);
        until(|| window.inner().widget.text().is_some_and(|text| text.contains("#highlight-")));
        assert!(!reader.widget.is_mapped());
        let text = window.inner().widget.text().unwrap();
        let link = zib_core::body::wikilinks(&text).remove(0);
        window.open_link(zib_core::editing::link_at(&text, link.range.start).unwrap());
        until(|| {
            window
                .inner()
                .pdf
                .borrow()
                .as_ref()
                .is_some_and(|reader| reader.widget.is_mapped() && reader.page_number() == 2)
        });
        let reopened = window.inner().pdf.borrow().clone().unwrap();
        assert_eq!(reopened.highlights.borrow().as_slice(), std::slice::from_ref(&saved));
        assert!(window.inner().widget.is_mapped());

        let deep = Selection {
            page: 2,
            quote: "A mark farther down the page".into(),
            rectangles: vec![Rect::from_fractions([0.12, 0.82, 0.35, 0.84]).unwrap()],
        };
        let deep = runtime
            .block_on(state.add_pdf_highlight(space, file, reopened.source.hash, deep))
            .unwrap();
        window.open_uri(&zib_core::pdf::highlight_uri(file, deep));
        until(|| {
            let page = reopened.pages.borrow()[1];
            let vertical = reopened.scroll.vadjustment();
            let mark = page.top + 0.82 * f64::from(page.height);
            vertical.value() > page.top + 100.0
                && (vertical.value()..vertical.value() + vertical.page_size()).contains(&mark)
        });
        assert!(Rc::ptr_eq(window.inner().pdf.borrow().as_ref().unwrap(), &reopened));

        runtime.block_on(state.delete_note(space, saved.note)).unwrap();
        window.space_changed(space);
        until(|| reopened.highlights.borrow().iter().all(|item| item.note != saved.note));
        window.gtk_window().close();
        rendering::finish();
    }
}
