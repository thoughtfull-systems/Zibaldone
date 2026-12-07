//! Positions task controls next to the first line and work fields between the title and body.

use std::cell::{Cell, OnceCell};

use adw::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{graphene, gsk};

use super::{EditorWidget, MARGIN_SIDES_PX};

const GAP: i32 = 8;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Size {
    fields: i32,
    leading: (i32, i32),
    trailing: (i32, i32),
}

struct Widgets {
    fields: gtk::Box,
    leading: Option<gtk::Box>,
    trailing: Option<gtk::Box>,
}

impl Widgets {
    fn children(&self) -> impl Iterator<Item = &gtk::Box> {
        std::iter::once(&self.fields).chain(self.leading.as_ref()).chain(self.trailing.as_ref())
    }
}

#[derive(Default)]
pub(super) struct Controls {
    fields_top: Cell<f64>,
    leading_top: Cell<f64>,
    size: Cell<Size>,
    trailing_top: Cell<f64>,
    widgets: OnceCell<Widgets>,
}

impl EditorWidget {
    pub(crate) fn set_note_kind(&self, kind: &str) {
        if zib_core::work::is_work(kind) {
            self.add_css_class("zib-work-editor");
        } else {
            self.remove_css_class("zib-work-editor");
        }
    }

    pub(crate) fn set_work_controls(
        &self,
        fields: &gtk::Box,
        leading: Option<&gtk::Box>,
        trailing: Option<&gtk::Box>,
    ) {
        let widgets = Widgets {
            fields: fields.clone(),
            leading: leading.cloned(),
            trailing: trailing.cloned(),
        };
        for child in widgets.children() {
            child.set_parent(self);
        }
        assert!(self.imp().work.widgets.set(widgets).is_ok());
        self.connect_has_focus_notify(EditorWidget::focus_appearance);
    }
}

impl Controls {
    pub(super) fn owns(&self, widget: &gtk::Widget) -> bool {
        self.widgets.get().is_some_and(|widgets| widgets.children().any(|child| child == widget))
    }

    pub(super) fn measure(&self, width: i32) -> bool {
        let Some(widgets) = self.widgets.get() else { return false };
        let next = Size {
            fields: height(&widgets.fields, Self::field_width(width)),
            leading: widgets.leading.as_ref().map_or((0, 0), size),
            trailing: widgets.trailing.as_ref().map_or((0, 0), size),
        };
        self.size.replace(next) != next
    }

    fn field_width(width: i32) -> i32 {
        (width - MARGIN_SIDES_PX * 2).max(1)
    }

    pub(super) fn align_title(&self, top: &mut f64, first_line: f64) -> f64 {
        let size = self.size.get();
        let leading = f64::from(size.leading.1);
        let trailing = f64::from(size.trailing.1);
        let row_height = first_line.max(leading).max(trailing);
        self.leading_top.set(*top + (row_height - leading) / 2.0);
        self.trailing_top.set(*top + (row_height - trailing) / 2.0);
        let pad = (row_height - first_line) / 2.0;
        *top += pad;
        pad
    }

    pub(super) fn after_title(&self, bottom: f64) -> f64 {
        self.fields_top.set(bottom + f64::from(GAP));
        if self.has_fields() { self.bottom() + f64::from(GAP) } else { bottom }
    }

    pub(super) fn has_fields(&self) -> bool {
        self.size.get().fields > 0
    }

    pub(super) fn bottom(&self) -> f64 {
        if self.has_fields() {
            self.fields_top.get() + f64::from(self.size.get().fields)
        } else {
            0.0
        }
    }

    pub(super) fn title_insets(&self) -> (f64, f64) {
        let size = self.size.get();
        let inset = |width| if width > 0 { f64::from(width + GAP) } else { 0.0 };
        (inset(size.leading.0), inset(size.trailing.0))
    }

    pub(super) fn allocate(&self, width: i32) {
        let Some(widgets) = self.widgets.get() else { return };
        let size = self.size.get();
        allocate(
            &widgets.fields,
            MARGIN_SIDES_PX,
            self.fields_top.get(),
            (Self::field_width(width), size.fields),
        );
        if let Some(leading) = &widgets.leading {
            allocate(leading, MARGIN_SIDES_PX, self.leading_top.get(), size.leading);
        }
        if let Some(trailing) = &widgets.trailing {
            allocate(
                trailing,
                width - MARGIN_SIDES_PX - size.trailing.0,
                self.trailing_top.get(),
                size.trailing,
            );
        }
    }

    pub(super) fn snapshot(&self, editor: &EditorWidget, snapshot: &gtk::Snapshot) {
        if let Some(widgets) = self.widgets.get() {
            for child in widgets.children().filter(|child| child.should_layout()) {
                editor.snapshot_child(child, snapshot);
            }
        }
    }

    pub(super) fn has_focus(&self) -> bool {
        self.widgets
            .get()
            .is_some_and(|widgets| widgets.children().any(|child| child.focus_child().is_some()))
    }

    pub(super) fn cursor_at(&self, editor: &EditorWidget, x: f64, y: f64) -> Option<&'static str> {
        if !self.contains_point(editor, x, y) {
            return None;
        }
        let picked = editor.pick(x, y, gtk::PickFlags::DEFAULT);
        for widget in
            std::iter::successors(picked, WidgetExt::parent).take_while(|widget| widget != editor)
        {
            if widget.is::<gtk::Editable>() {
                return Some("text");
            }
            if widget.is::<gtk::Button>()
                || widget.is::<gtk::CheckButton>()
                || widget.is::<gtk::MenuButton>()
            {
                return Some("pointer");
            }
        }
        Some("default")
    }

    #[allow(clippy::cast_possible_truncation)]
    pub(super) fn contains_point(&self, editor: &EditorWidget, x: f64, y: f64) -> bool {
        let point = graphene::Point::new(x as f32, y as f32);
        self.widgets.get().is_some_and(|widgets| {
            widgets.children().any(|child| {
                child.should_layout()
                    && child
                        .compute_bounds(editor)
                        .is_some_and(|bounds| bounds.contains_point(&point))
            })
        })
    }
}

fn height(widget: &gtk::Box, width: i32) -> i32 {
    if widget.should_layout() { widget.measure(gtk::Orientation::Vertical, width).1 } else { 0 }
}

fn size(widget: &gtk::Box) -> (i32, i32) {
    if !widget.should_layout() {
        return (0, 0);
    }
    let (_, width, _, _) = widget.measure(gtk::Orientation::Horizontal, -1);
    (width, height(widget, width))
}

#[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
fn allocate(widget: &gtk::Box, left: i32, top: f64, (width, height): (i32, i32)) {
    if widget.should_layout() {
        let point = graphene::Point::new(left as f32, top as f32);
        widget.allocate(width, height, -1, Some(gsk::Transform::new().translate(&point)));
    }
}
