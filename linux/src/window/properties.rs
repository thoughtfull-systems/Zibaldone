//! Selectable note properties in a desktop dialog.

use adw::prelude::*;
use zib_core::schema::Value;

use super::{Editor, Window, escape, field_text};

impl Window {
    pub(super) fn open_note_properties(&self) {
        let inner = self.inner();
        inner.workspace.note_menu.popdown();
        if let Some(dialog) = inner.note_properties.borrow().as_ref() {
            dialog.present(Some(&inner.window));
            return;
        }
        let editor = inner.editor.borrow();
        let Some(editor) = editor.as_ref() else { return };
        let dialog = adw::Dialog::builder()
            .title("Note properties")
            .content_width(540)
            .follows_content_size(true)
            .build();
        let page = adw::ToolbarView::new();
        page.add_top_bar(&adw::HeaderBar::new());
        page.set_content(Some(&properties(editor)));
        dialog.set_child(Some(&page));
        let window = self.clone();
        dialog.connect_closed(move |_| {
            window.inner().note_properties.take();
        });
        inner.note_properties.replace(Some(dialog.clone()));
        dialog.present(Some(&inner.window));
    }

    pub(super) fn update_note_properties(&self, fields: Vec<(String, Value)>) {
        let inner = self.inner();
        let mut editor = inner.editor.borrow_mut();
        let Some(editor) = editor.as_mut() else { return };
        if editor.fields == fields {
            return;
        }
        editor.fields = fields;
        if let Some(page) = inner
            .note_properties
            .borrow()
            .as_ref()
            .and_then(AdwDialogExt::child)
            .and_downcast::<adw::ToolbarView>()
        {
            page.set_content(Some(&properties(editor)));
        }
    }
}

fn properties(editor: &Editor) -> gtk::ScrolledWindow {
    let fields = &editor.fields;
    let work = matches!(editor.type_name.as_str(), "project" | "task");
    let note_id = Value::Text(editor.note.to_string());
    let mut entries: Vec<_> = fields
        .iter()
        .filter(|(name, value)| {
            !(matches!(name.as_str(), "file" | "text" | "thumbnail")
                || (work
                    && name == "status"
                    && matches!(value, Value::Choice(status) if status == "none")))
        })
        .map(|(name, value)| (name.as_str(), value))
        .collect();
    entries.push(("id", &note_id));
    entries.sort_unstable_by_key(|(name, _)| *name);
    let rows = gtk::Grid::builder()
        .column_spacing(16)
        .row_spacing(8)
        .margin_start(12)
        .margin_end(12)
        .margin_top(12)
        .margin_bottom(12)
        .build();
    let mut labels = Vec::with_capacity(entries.len());
    for (row, (name, value)) in (0..).zip(entries) {
        let key = gtk::Label::builder()
            .label(name)
            .max_width_chars(24)
            .valign(gtk::Align::Start)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .xalign(0.0)
            .build();
        key.add_css_class("heading");
        rows.attach(&key, 0, row, 1, 1);
        let label = gtk::Label::builder()
            .hexpand(true)
            .label(field_text(value))
            .max_width_chars(64)
            .selectable(true)
            .valign(gtk::Align::Start)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .xalign(0.0)
            .build();
        if let Value::Text(url) = value
            && zib_core::web_clip::source_url(url).is_some()
        {
            let url = escape(url);
            label.set_markup(&format!("<a href=\"{url}\">{url}</a>"));
        }
        rows.attach(&label, 1, row, 1, 1);
        labels.push(label);
    }
    let scroll = gtk::ScrolledWindow::builder()
        .child(&rows)
        .focusable(true)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .min_content_width(435)
        .max_content_height(360)
        .propagate_natural_height(true)
        .propagate_natural_width(true)
        .vexpand(true)
        .build();
    scroll.connect_map(move |scroll| {
        // Keep initial focus off the selectable text.
        scroll.grab_focus();
        for label in &labels {
            label.select_region(0, 0);
        }
    });
    scroll
}
