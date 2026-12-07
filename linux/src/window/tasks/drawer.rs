//! The task editor that opens below a row in the hierarchy or task overview.

use std::cell::{Cell, RefCell};
use std::time::Duration;

use adw::prelude::*;
use gtk::{gdk, glib};
use zib_core::Id;
use zib_core::editor::Editor;
use zib_core::work::{Item, Tree};

use crate::app::core;
use crate::editor_widget::EditorWidget;

use super::Window;

const SAVE_PAUSE: Duration = Duration::from_millis(250);

#[derive(Clone, Copy, Eq, PartialEq)]
pub(in crate::window) enum DrawerOrigin {
    Hierarchy,
    Overview,
}

#[derive(Clone, Copy, Eq, PartialEq)]
struct Target {
    note: Id,
    origin: DrawerOrigin,
    space: Id,
}

pub(in crate::window) struct TaskDrawer {
    close: gtk::Button,
    context: gtk::Label,
    pub editor: EditorWidget,
    fields: gtk::Box,
    focus: Cell<bool>,
    leading: gtk::Box,
    open: gtk::Button,
    pub revealer: gtk::Revealer,
    saving: Cell<usize>,
    scroll_open: Cell<bool>,
    start_body: gtk::Button,
    target: Cell<Option<Target>>,
    timer: RefCell<Option<glib::SourceId>>,
}

impl TaskDrawer {
    pub(super) fn new() -> Self {
        let editor = EditorWidget::default();
        editor.add_css_class("zib-note-editor");
        editor.add_css_class("zib-task-drawer-editor");
        let fields = gtk::Box::new(gtk::Orientation::Vertical, 0);
        fields.add_css_class("zib-work-header");
        let leading = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        let context = gtk::Label::builder()
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["zib-breadcrumb"])
            .build();
        let open = drawer_button("document-open-symbolic", "Open task note");
        let close = drawer_button("window-close-symbolic", "Close task editor");
        context.add_css_class("zib-drawer-context");
        let actions = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        actions.add_css_class("zib-drawer-actions");
        actions.append(&open);
        actions.append(&close);
        editor.set_work_controls(&fields, Some(&leading), Some(&actions));
        let start_body = super::notes_button("Add task notes…");
        let card = gtk::Box::new(gtk::Orientation::Vertical, 0);
        card.add_css_class("zib-task-drawer");
        card.append(&context);
        card.append(&editor);
        let revealer = gtk::Revealer::builder()
            .transition_type(gtk::RevealerTransitionType::SlideDown)
            .transition_duration(180)
            .child(&card)
            .build();
        Self {
            close,
            context,
            editor,
            fields,
            focus: Cell::default(),
            leading,
            open,
            revealer,
            saving: Cell::default(),
            scroll_open: Cell::default(),
            start_body,
            target: Cell::default(),
            timer: RefCell::default(),
        }
    }

    fn detach(&self) {
        if let Some(parent) = self.revealer.parent().and_downcast::<gtk::Box>() {
            parent.remove(&self.revealer);
        }
    }
}

fn drawer_button(icon: &str, label: &str) -> gtk::Button {
    let button =
        gtk::Button::builder().icon_name(icon).tooltip_text(label).css_classes(["flat"]).build();
    button.update_property(&[gtk::accessible::Property::Label(label)]);
    button
}

impl Window {
    pub(super) fn connect_task_drawer(&self) {
        let drawer = &self.inner().work.drawer;
        self.connect_aux_editor(&drawer.editor, true);
        let w = self.clone();
        drawer.editor.connect_edited(move || w.task_drawer_edited());
        let entry = drawer.editor.downgrade();
        drawer.start_body.connect_clicked(move |_| {
            if let Some(editor) = entry.upgrade() {
                editor.start_work_body();
            }
        });
        let hint = drawer.start_body.downgrade();
        let entry = drawer.editor.downgrade();
        drawer.editor.connect_selection_changed(move || {
            if let (Some(hint), Some(entry)) = (hint.upgrade(), entry.upgrade()) {
                hint.set_visible(entry.offers_work_body());
            }
        });
        let w = self.clone();
        drawer.close.connect_clicked(move |_| w.close_task_drawer());
        let w = self.clone();
        drawer.revealer.connect_child_revealed_notify(move |revealer| {
            let drawer = &w.inner().work.drawer;
            if revealer.reveals_child() {
                w.focus_task_drawer();
            } else if drawer.target.get().is_none() && !revealer.is_child_revealed() {
                drawer.detach();
                drawer.editor.set_editor(None);
            }
        });
        let w = self.clone();
        drawer.open.connect_clicked(move |_| {
            if let Some(target) = w.inner().work.drawer.target.get() {
                w.open_task(target.space, target.note);
            }
        });
        let keys = gtk::EventControllerKey::new();
        let w = self.clone();
        keys.connect_key_pressed(move |_, key, _, _| {
            if key == gdk::Key::Escape && w.inner().work.popovers.get() == 0 {
                w.close_task_drawer();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        drawer.revealer.add_controller(keys);
    }

    pub(in crate::window) fn toggle_task_drawer(&self, origin: DrawerOrigin, space: Id, note: Id) {
        let target = Target { note, origin, space };
        let drawer = &self.inner().work.drawer;
        let toggle_off = drawer.target.get() == Some(target);
        self.close_task_drawer();
        if toggle_off {
            return;
        }
        drawer.revealer.set_reveal_child(false);
        drawer.detach();
        drawer.target.set(Some(target));
        drawer.editor.set_editor(None);
        let session = drawer.editor.session();
        let (w, state) = (self.clone(), self.inner().state.clone());
        glib::spawn_future_local(async move {
            let body = core(async move { state.body_for_editing(space, note).await }).await;
            let drawer = &w.inner().work.drawer;
            if drawer.target.get() != Some(target) || drawer.editor.session() != session {
                return;
            }
            match body {
                Ok(body) => {
                    drawer.editor.set_editor(Some(Editor::new(body)));
                    w.refresh_aux_editor(&drawer.editor);
                    drawer.focus.set(true);
                    drawer.scroll_open.set(true);
                    match origin {
                        DrawerOrigin::Hierarchy => w.refresh_work(),
                        DrawerOrigin::Overview => w.refresh_task_overview(),
                    }
                }
                Err(error) => {
                    w.close_task_drawer();
                    w.toast(&format!("Couldn't edit task: {error}"));
                }
            }
        });
    }

    pub(in crate::window) fn task_drawer_matches(
        &self,
        origin: DrawerOrigin,
        space: Id,
        note: Id,
    ) -> bool {
        self.inner().work.drawer.target.get() == Some(Target { note, origin, space })
    }

    pub(in crate::window) fn detach_task_drawer(&self, origin: DrawerOrigin) {
        let drawer = &self.inner().work.drawer;
        if drawer.target.get().is_some_and(|target| target.origin == origin)
            && drawer.revealer.parent().is_some()
        {
            drawer.focus.set(drawer.editor.is_focus());
            drawer.detach();
        }
    }

    pub(in crate::window) fn attach_task_drawer(
        &self,
        origin: DrawerOrigin,
        list: &gtk::Box,
        space: Id,
        item: &Item,
        tree: &Tree,
    ) -> bool {
        let drawer = &self.inner().work.drawer;
        if !self.task_drawer_matches(origin, space, item.note.id) || drawer.editor.text().is_none()
        {
            return false;
        }
        let containing_project = self
            .inner()
            .editor
            .borrow()
            .as_ref()
            .filter(|editor| {
                origin == DrawerOrigin::Hierarchy
                    && editor.space == space
                    && editor.type_name == zib_core::schema::PROJECT
            })
            .map(|editor| editor.note);
        drawer.context.set_visible(containing_project.is_none());
        if containing_project.is_none() {
            let path = tree.path(item.note.id);
            drawer.context.set_label(if path.is_empty() { "Standalone task" } else { &path });
        }
        super::clear(&drawer.fields);
        drawer.fields.append(&self.work_controls(space, item, tree, containing_project, None));
        drawer.start_body.set_visible(drawer.editor.offers_work_body());
        drawer.fields.append(&drawer.start_body);
        super::clear(&drawer.leading);
        if !tree.series.contains(&item.note.id) && !item.note.is_task_occurrence() {
            drawer.leading.append(&self.completion(space, item));
        }
        drawer.revealer.set_sensitive(true);
        list.append(&drawer.revealer);
        drawer.revealer.set_reveal_child(true);
        true
    }

    pub(in crate::window) fn finish_task_drawer_layout(&self, origin: DrawerOrigin) {
        let drawer = &self.inner().work.drawer;
        if drawer.target.get().is_none_or(|target| target.origin != origin)
            || drawer.editor.text().is_none()
        {
            return;
        }
        if drawer.revealer.parent().is_none() {
            self.close_task_drawer();
        } else {
            self.focus_task_drawer();
        }
    }

    fn focus_task_drawer(&self) {
        let drawer = &self.inner().work.drawer;
        if !drawer.revealer.is_child_revealed() || !drawer.editor.is_mapped() {
            return;
        }
        if drawer.focus.replace(false) {
            drawer.editor.grab_focus();
        }
        if drawer.scroll_open.replace(false) {
            // Wait for the expanded allocation before revealing the full card in the list.
            let editor = drawer.editor.downgrade();
            let session = drawer.editor.session();
            drawer.revealer.add_tick_callback(move |revealer, _| {
                if let Some(editor) = editor.upgrade()
                    && editor.session() == session
                    && revealer.reveals_child()
                    && let Some((scroll, content)) = editor.scroll_parent()
                    && let Some(bounds) = revealer.compute_bounds(&content)
                {
                    let adjustment = scroll.vadjustment();
                    let top = f64::from(bounds.y());
                    let bottom = f64::from(bounds.bottom_left().y());
                    adjustment.clamp_page(top, bottom.min(top + adjustment.page_size()));
                }
                glib::ControlFlow::Break
            });
        }
    }

    pub(in crate::window) fn refresh_task_drawer_body(&self, space: Id) {
        let drawer = &self.inner().work.drawer;
        if drawer.target.get().is_some_and(|target| target.space == space) {
            drawer.editor.refresh();
            self.reload_aux_editor(&drawer.editor);
        }
    }

    pub(in crate::window) fn close_task_drawer(&self) {
        let drawer = &self.inner().work.drawer;
        self.flush_task_drawer();
        if drawer.target.take().is_none() {
            return;
        }
        let revealer = &drawer.revealer;
        revealer.set_sensitive(false);
        if let Some(row) =
            revealer.ancestor(gtk::ListBoxRow::static_type()).and_downcast::<gtk::ListBoxRow>()
        {
            row.set_activatable(true);
        }
        revealer.set_reveal_child(false);
        if !revealer.is_child_revealed() && !revealer.is_mapped() {
            drawer.detach();
            drawer.editor.set_editor(None);
        }
    }

    fn task_drawer_edited(&self) {
        let drawer = &self.inner().work.drawer;
        if drawer.target.get().is_none() {
            return;
        }
        self.refresh_aux_editor(&drawer.editor);
        if let Some(timer) = drawer.timer.take() {
            timer.remove();
        }
        let w = self.clone();
        let timer = glib::timeout_add_local_once(SAVE_PAUSE, move || {
            w.inner().work.drawer.timer.take();
            w.record_task_drawer_edit();
        });
        drawer.timer.replace(Some(timer));
    }

    fn flush_task_drawer(&self) {
        if let Some(timer) = self.inner().work.drawer.timer.take() {
            timer.remove();
            self.record_task_drawer_edit();
        }
    }

    fn record_task_drawer_edit(&self) {
        let drawer = &self.inner().work.drawer;
        let Some(Target { space, note, .. }) = drawer.target.get() else { return };
        drawer.saving.set(drawer.saving.get() + 1);
        let (w, state) = (self.clone(), self.inner().state.clone());
        glib::spawn_future_local(async move {
            let result = core(async move { state.body_edited(space, note).await }).await;
            let drawer = &w.inner().work.drawer;
            drawer.saving.set(drawer.saving.get() - 1);
            match result {
                Ok(()) => {
                    w.reload_notes();
                    w.refresh_work();
                }
                Err(error) => w.toast(&format!("Couldn't save task edits: {error}")),
            }
        });
    }

    pub(crate) async fn finish_task_drawer(&self) {
        self.flush_task_drawer();
        while self.inner().work.drawer.saving.get() > 0 {
            glib::timeout_future(Duration::from_millis(10)).await;
        }
    }
}
