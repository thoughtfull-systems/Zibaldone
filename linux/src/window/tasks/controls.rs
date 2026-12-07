//! Shared calendar popovers and searchable project-parent pickers for projects and task rows.

use std::cell::Cell;
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gdk, gio, glib};
use zib_core::Id;
use zib_core::schema::{self, Value};
use zib_core::work::{Item, Tree};

use super::{Window, display_title, panel};

struct DatePicker {
    explicit: bool,
    field: &'static str,
    note: Id,
    source: Option<String>,
    value: Option<String>,
}

impl Window {
    pub(super) fn work_controls(
        &self,
        space: Id,
        item: &Item,
        tree: &Tree,
        containing_project: Option<Id>,
        completion: Option<&gtk::CheckButton>,
    ) -> gtk::Box {
        style();
        let fields = gtk::Box::new(gtk::Orientation::Vertical, 5);
        let ribbon = gtk::Box::new(gtk::Orientation::Horizontal, 5);
        ribbon.add_css_class("zib-work-fields");
        fields.append(
            &gtk::ScrolledWindow::builder()
                .hscrollbar_policy(gtk::PolicyType::Automatic)
                .vscrollbar_policy(gtk::PolicyType::Never)
                .propagate_natural_height(true)
                .child(&ribbon)
                .build(),
        );
        let id = item.note.id;
        let project = item.note.type_name == schema::PROJECT;
        if let Some(completion) = completion {
            ribbon.append(completion);
        }
        if !item.archived {
            for field in ["scheduled-on", "due-on"] {
                ribbon.append(&self.date_control(space, item, tree, field, false));
            }
        }
        let status: gtk::Widget = if project {
            self.project_status_control(space, id, tree).upcast()
        } else {
            let control = self.work_status_button(space, id, tree, false);
            control.add_css_class("zib-work-field-control");
            control.set_always_show_arrow(true);
            control.upcast()
        };
        ribbon.append(&status);
        if containing_project.is_some_and(|project| item.parent == Some(project)) {
            if !item.note.is_task_occurrence() {
                ribbon.append(&self.parent_picker(space, item));
            }
        } else {
            ribbon.append(&self.parent_control(space, item, tree));
        }
        if item.note.type_name == schema::TASK && !item.note.is_task_occurrence() {
            let recurrence = self.recurrence_control(space, id, tree);
            recurrence.add_css_class("zib-work-field-control");
            if tree.series.contains(&id) {
                recurrence.set_halign(gtk::Align::Start);
                fields.append(&recurrence);
            } else {
                ribbon.append(&recurrence);
            }
        }
        if let Some(occurrence) = tree.occurrences.get(&id)
            && occurrence.superseded_on.is_none()
        {
            fields.append(&self.occurrence_completion(space, item, occurrence));
        }
        fields
    }

    pub(in crate::window) fn work_details(&self, space: Id, item: &Item, tree: &Tree) -> gtk::Box {
        style();
        let controls = super::flow::container();
        controls.add_css_class("zib-task-controls");
        controls.add_css_class("zib-work-details");
        let mut visible = false;
        if let Some(occurrence) = tree.occurrences.get(&item.note.id) {
            let label = gtk::Label::new(Some(&format!("Repeats · {}", occurrence.day)));
            label.add_css_class("caption");
            controls.append(&label);
            visible = true;
        }
        if tree.status(item.note.id).is_some() {
            controls.append(&self.work_status_button(space, item.note.id, tree, true));
            visible = true;
        }
        // Status precedes availability and deadline in every details row.
        for field in ["scheduled-on", "due-on"] {
            if tree.date(item.note.id, field).is_some() {
                controls.append(&self.date_control(space, item, tree, field, true));
                visible = true;
            }
        }
        controls.set_visible(visible);
        controls
    }

    fn date_control(
        &self,
        space: Id,
        item: &Item,
        tree: &Tree,
        field: &'static str,
        include_name: bool,
    ) -> gtk::MenuButton {
        let date = tree.date(item.note.id, field);
        let name = if field == "due-on" { "Due" } else { "Scheduled" };
        let value = match &date {
            Some(date) if date.source != item.note.id => format!("({})", date.value),
            Some(date) => date.value.clone(),
            None => "—".to_owned(),
        };
        let text = if include_name { format!("{name} {value}") } else { value.clone() };
        let label = gtk::Label::builder()
            .label(text)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .max_width_chars(24)
            .build();
        if include_name {
            label.add_css_class("caption");
        }
        let content = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        if !include_name {
            content.append(&date_icon(field == "due-on"));
        }
        content.append(&label);
        let button = gtk::MenuButton::builder().child(&content).valign(gtk::Align::Center).build();
        if include_name {
            button.add_css_class("flat");
            button.add_css_class("zib-work-quiet");
        } else {
            button.add_css_class("zib-work-date");
        }
        let source = date
            .as_ref()
            .filter(|d| d.source != item.note.id)
            .and_then(|d| tree.items.get(&d.source))
            .map(|item| format!(" · Inherited from {}", display_title(&item.title)))
            .unwrap_or_default();
        button.set_tooltip_text(Some(&format!("{name} date · {value}{source}")));
        button.update_property(&[gtk::accessible::Property::Label(&format!(
            "{name} date · {value}{source}"
        ))]);
        let picker = date_picker(item, tree, field);
        let w = self.clone();
        button.set_create_popup_func(move |button| {
            if button.popover().is_none() {
                button.set_popover(Some(&w.date_popover(space, &picker)));
            }
        });
        button
    }

    fn date_popover(&self, space: Id, picker: &DatePicker) -> gtk::Popover {
        let popup = gtk::Popover::new();
        self.track_work_popover(&popup);
        popup.set_child(Some(&self.date_content(space, picker, &popup)));
        popup
    }

    fn date_content(&self, space: Id, picker: &DatePicker, popup: &gtk::Popover) -> gtk::Box {
        let (field, note) = (picker.field, picker.note);
        let content = panel();
        let entry = gtk::Entry::builder().placeholder_text("YYYY-MM-DD").width_chars(12).build();
        entry.update_property(&[gtk::accessible::Property::Label("Date")]);
        entry.set_tooltip_text(Some("Enter a date and press Enter to save"));
        if let Some(date) = &picker.value {
            entry.set_text(date);
        }
        entry.set_hexpand(true);
        let inherited = gtk::Button::with_label("Inherited");
        inherited.set_sensitive(picker.explicit);
        let input_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        input_row.append(&entry);
        input_row.append(&inherited);
        content.append(&input_row);
        let calendar = gtk::Calendar::new();
        select_date(&calendar, entry.text().as_str());
        content.append(&calendar);
        if let Some(source) = &picker.source {
            let hint = gtk::Label::builder()
                .label(format!("Inherited from {source}"))
                .wrap(true)
                .max_width_chars(32)
                .xalign(0.0)
                .build();
            hint.add_css_class("caption");
            hint.add_css_class("dim-label");
            content.append(&hint);
        }
        let error = gtk::Label::builder()
            .label("Use a valid date in YYYY-MM-DD format.")
            .wrap(true)
            .visible(false)
            .xalign(0.0)
            .build();
        error.add_css_class("error");
        content.append(&error);
        let changing = Rc::new(Cell::new(false));
        let (calendar_ref, error_ref) = (calendar.downgrade(), error.downgrade());
        let syncing = changing.clone();
        entry.connect_changed(move |entry| {
            let valid = schema::is_date(entry.text().trim());
            if valid {
                entry.remove_css_class("error");
            }
            if let Some(error) = error_ref.upgrade() {
                error.set_visible(!valid && !entry.text().is_empty());
            }
            if valid && !syncing.replace(true) {
                if let Some(calendar) = calendar_ref.upgrade() {
                    select_date(&calendar, entry.text().trim());
                }
                syncing.set(false);
            }
        });
        let input = entry.downgrade();
        calendar.connect_day_selected(move |calendar| {
            if changing.get() {
                return;
            }
            if let Some(entry) = input.upgrade() {
                changing.set(true);
                entry.set_text(&calendar.date().format("%Y-%m-%d").unwrap());
                changing.set(false);
            }
        });
        self.connect_date_save(popup, &entry, space, note, field);
        let input = entry.downgrade();
        connect_calendar_pick(&calendar, move |date| {
            if let Some(entry) = input.upgrade() {
                entry.set_text(date);
                entry.emit_activate();
            }
        });
        let (w, popover, id) = (self.clone(), popup.downgrade(), note);
        inherited.connect_clicked(move |_| {
            if let Some(popup) = popover.upgrade() {
                popup.popdown();
            }
            w.save_work_field(space, id, field, None);
        });
        content
    }

    fn connect_date_save(
        &self,
        popup: &gtk::Popover,
        entry: &gtk::Entry,
        space: Id,
        note: Id,
        field: &'static str,
    ) {
        let (w, popup) = (self.clone(), popup.downgrade());
        entry.connect_activate(move |entry| {
            let date = entry.text().trim().to_owned();
            if !schema::is_date(&date) {
                entry.add_css_class("error");
                return;
            }
            if let Some(popup) = popup.upgrade() {
                popup.popdown();
            }
            w.save_work_field(space, note, field, Some(Value::Date(date)));
        });
    }

    fn parent_control(&self, space: Id, item: &Item, tree: &Tree) -> gtk::Box {
        let cell = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        let occurrence = item.note.is_task_occurrence();
        let button = if let Some(parent) = item.parent {
            let title = display_title(&tree.items[&parent].title);
            let label = gtk::Label::builder()
                .label(title)
                .max_width_chars(18)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .xalign(0.0)
                .build();
            let link = gtk::Box::new(gtk::Orientation::Horizontal, 4);
            link.append(&label);
            link.append(&gtk::Image::from_icon_name("go-next-symbolic"));
            let button = gtk::Button::builder()
                .child(&link)
                .tooltip_text(format!("Open parent · {title}"))
                .build();
            let w = self.clone();
            button.connect_clicked(move |_| w.open_note_direct(space, parent));
            button
        } else {
            gtk::Button::builder().label("No parent").sensitive(false).build()
        };
        button.add_css_class("zib-work-field-control");
        cell.append(&button);
        if !occurrence {
            cell.append(&self.parent_picker(space, item));
        }
        cell
    }

    fn parent_picker(&self, space: Id, item: &Item) -> gtk::MenuButton {
        let button = gtk::MenuButton::builder().icon_name("folder-symbolic").build();
        button.add_css_class("zib-work-parent");
        button.set_tooltip_text(Some("Move…"));
        button.update_property(&[gtk::accessible::Property::Label("Move…")]);
        let (w, note) = (self.clone(), item.note.id);
        button.set_create_popup_func(move |button| {
            if button.popover().is_none() {
                button.set_popover(Some(&w.parent_popover(space, note)));
            }
        });
        button
    }

    fn parent_popover(&self, space: Id, note: Id) -> gtk::Popover {
        let popup = gtk::Popover::new();
        self.track_work_popover(&popup);
        popup.set_child(Some(&self.parent_content(space, note, &popup)));
        popup
    }

    fn parent_content(&self, space: Id, note: Id, popup: &gtk::Popover) -> gtk::Box {
        let candidates = project_candidates(&self.inner().work.tree.borrow(), note);
        let content = panel();
        let search =
            gtk::SearchEntry::builder().placeholder_text("Search projects").search_delay(0).build();
        search.update_property(&[gtk::accessible::Property::Label("Search projects")]);
        let popover = popup.downgrade();
        search.connect_stop_search(move |_| {
            if let Some(popup) = popover.upgrade() {
                popup.popdown();
            }
        });
        content.append(&search);
        let list = gtk::ListBox::new();
        list.add_css_class("zib-work-picker-list");
        list.set_selection_mode(gtk::SelectionMode::None);
        for (_, title) in &candidates {
            let label = gtk::Label::builder()
                .label(title)
                .xalign(0.0)
                .wrap(true)
                .max_width_chars(36)
                .margin_start(8)
                .margin_end(8)
                .margin_top(6)
                .margin_bottom(6)
                .build();
            list.append(&gtk::ListBoxRow::builder().child(&label).activatable(true).build());
        }
        list.set_placeholder(Some(&gtk::Label::new(Some("No matching projects"))));
        content.append(
            &gtk::ScrolledWindow::builder()
                .child(&list)
                .min_content_width(280)
                .max_content_height(280)
                .propagate_natural_height(true)
                .hscrollbar_policy(gtk::PolicyType::Never)
                .build(),
        );
        let detach = gtk::Button::with_label("No parent");
        content.append(&detach);
        let (rows, titles) = (
            list.downgrade(),
            candidates.iter().map(|(_, title)| title.to_lowercase()).collect::<Vec<_>>(),
        );
        search.connect_search_changed(move |search| {
            let words = search.text().to_lowercase();
            if let Some(list) = rows.upgrade() {
                for (index, title) in (0..).zip(&titles) {
                    if let Some(row) = list.row_at_index(index) {
                        row.set_visible(words.split_whitespace().all(|word| title.contains(word)));
                    }
                }
            }
        });
        let (w, popover, id) = (self.clone(), popup.downgrade(), note);
        list.connect_row_activated(move |_, row| {
            if let Some((parent, _)) =
                candidates.get(usize::try_from(row.index()).unwrap_or(usize::MAX))
            {
                if let Some(popup) = popover.upgrade() {
                    popup.popdown();
                }
                w.save_work_field(space, id, "parent-id", Some(Value::Link(*parent)));
            }
        });
        let (w, popover, id) = (self.clone(), popup.downgrade(), note);
        detach.connect_clicked(move |_| {
            if let Some(popup) = popover.upgrade() {
                popup.popdown();
            }
            w.save_work_field(space, id, "parent-id", None);
        });
        content
    }

    pub(super) fn connect_work_context_menu(
        &self,
        row: &gtk::Box,
        space: Id,
        item: &Item,
        tree: &Tree,
    ) {
        let popup = self.work_actions(space, item, tree);
        popup.set_has_arrow(false);
        row.append(&popup);

        let click = gtk::GestureClick::builder()
            .button(gdk::BUTTON_SECONDARY)
            .name("zib-work-context-menu")
            .build();
        let (w, menu) = (self.clone(), popup.clone());
        click.connect_pressed(move |gesture, _, x, y| {
            w.cancel_work_title_open();
            gesture.set_state(gtk::EventSequenceState::Claimed);
            #[allow(clippy::cast_possible_truncation)]
            menu.set_pointing_to(Some(&gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
            menu.popup();
        });
        row.add_controller(click);

        let keys = gtk::EventControllerKey::new();
        let (w, menu) = (self.clone(), popup.clone());
        keys.connect_key_pressed(move |_, key, _, modifiers| {
            if key == gdk::Key::Menu
                || (key == gdk::Key::F10 && modifiers.contains(gdk::ModifierType::SHIFT_MASK))
            {
                w.cancel_work_title_open();
                menu.set_pointing_to(None);
                menu.popup();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        row.add_controller(keys);
        row.connect_unmap(move |_| {
            if popup.is_visible() {
                popup.popdown();
            }
        });
    }

    fn work_actions(&self, space: Id, item: &Item, tree: &Tree) -> gtk::PopoverMenu {
        let note = item.note.id;
        let task = zib_core::work::is_task(&item.note.type_name);
        let menu = gio::Menu::new();
        let popup = gtk::PopoverMenu::from_model(None::<&gio::Menu>);
        // Keep the shared actions in the same order in both menus.
        let dates: Vec<_> = [("Add schedule date", "scheduled-on"), ("Add due date", "due-on")]
            .into_iter()
            .filter(|(_, field)| !item.archived && tree.date(note, field).is_none())
            .collect();
        for (label, field) in &dates {
            append_picker_menu(&menu, label, field);
        }
        let actions = gio::SimpleActionGroup::new();
        if task {
            self.add_recurrence_actions(space, note, tree, &menu, &popup, &actions);
        }
        let status = self.work_status_menu(&popup, space, note, tree);
        for index in 0..status.model.n_items() {
            menu.append_item(&gio::MenuItem::from_model(&status.model, index));
        }
        append_picker_menu(&menu, "Move…", "parent-id");
        {
            menu.append(Some("Rename…"), Some("task.rename"));
            let rename = gio::SimpleAction::new("rename", None);
            let (w, popover) = (self.clone(), popup.downgrade());
            rename.connect_activate(move |_, _| {
                if let Some(popup) = popover.upgrade() {
                    popup.popdown();
                }
                let w = w.clone();
                // Focus the title after the menu restores focus.
                glib::idle_add_local_once(move || w.edit_work_title(space, note));
            });
            actions.add_action(&rename);
        }
        if !item.archived || item.note.meta.archived {
            let archived = item.archived;
            menu.append(Some(if archived { "Restore" } else { "Archive" }), Some("task.archive"));
            let archive = gio::SimpleAction::new("archive", None);
            let (w, popover) = (self.clone(), popup.downgrade());
            archive.connect_activate(move |_, _| {
                if let Some(popup) = popover.upgrade() {
                    popup.popdown();
                }
                w.set_note_archived_at(space, note, !archived);
            });
            actions.add_action(&archive);
        }
        menu.append(
            Some(if task { "Delete task…" } else { "Delete project…" }),
            Some("task.delete"),
        );
        popup.set_menu_model(Some(&menu));
        status.attach(&popup);
        self.track_work_popover(popup.upcast_ref());
        popup.connect_show(|popup| popup.set_visible_submenu(Some("main")));
        for field in dates.into_iter().map(|(_, field)| field).chain(["parent-id"]) {
            let page = self.task_picker_page(&popup, space, note, field);
            assert!(popup.add_child(&page, field));
        }
        let delete = gio::SimpleAction::new("delete", None);
        let (w, popover) = (self.clone(), popup.downgrade());
        delete.connect_activate(move |_, _| {
            if let Some(popup) = popover.upgrade() {
                popup.popdown();
            }
            w.delete_note_at(space, note);
        });
        actions.add_action(&delete);
        popup.insert_action_group("task", Some(&actions));
        popup
    }

    fn task_picker_page(
        &self,
        popup: &gtk::PopoverMenu,
        space: Id,
        note: Id,
        field: &'static str,
    ) -> gtk::Box {
        let page = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let (w, popover) = (self.clone(), popup.downgrade());
        // Build each picker only when its submenu opens, preserving its input on return visits.
        page.connect_map(move |page| {
            if page.first_child().is_none() {
                let Some(popup) = popover.upgrade() else { return };
                let content = if field == "parent-id" {
                    w.parent_content(space, note, popup.upcast_ref())
                } else {
                    let picker = {
                        let tree = w.inner().work.tree.borrow();
                        let Some(item) = tree.items.get(&note) else { return };
                        date_picker(item, &tree, field)
                    };
                    w.date_content(space, &picker, popup.upcast_ref())
                };
                page.append(&content);
            }
            focus_picker(page);
        });
        page
    }

    pub(super) fn track_work_popover(&self, popup: &gtk::Popover) {
        let counted = Rc::new(Cell::new(false));
        let (w, shown) = (self.clone(), counted.clone());
        popup.connect_show(move |_| {
            if !shown.replace(true) {
                w.inner().work.popovers.set(w.inner().work.popovers.get() + 1);
            }
        });
        let w = self.clone();
        popup.connect_closed(move |_| {
            let work = &w.inner().work;
            if counted.replace(false) {
                work.popovers.set(work.popovers.get().saturating_sub(1));
            }
            if work.popovers.get() == 0 {
                if work.refresh_pending.replace(false) {
                    w.refresh_work();
                }
                if work.results_pending.replace(false) {
                    w.reload_notes();
                }
            }
        });
    }
}

fn date_icon(due: bool) -> gtk::DrawingArea {
    let icon = gtk::DrawingArea::builder().content_width(16).content_height(16).build();
    icon.set_draw_func(move |icon, cx, width, height| {
        let ink = icon.color();
        cx.translate(f64::from(width - 16) / 2.0, f64::from(height - 16) / 2.0);
        cx.set_source_rgba(
            f64::from(ink.red()),
            f64::from(ink.green()),
            f64::from(ink.blue()),
            f64::from(ink.alpha()),
        );
        cx.set_line_width(1.4);
        cx.set_line_cap(gtk::cairo::LineCap::Round);
        cx.set_line_join(gtk::cairo::LineJoin::Round);
        if due {
            cx.move_to(3.5, 14.0);
            cx.line_to(3.5, 3.0);
            cx.curve_to(7.0, 0.0, 9.0, 6.0, 13.0, 3.0);
            cx.line_to(13.0, 9.5);
            cx.curve_to(9.0, 12.5, 7.0, 6.5, 3.5, 9.5);
        } else {
            cx.rectangle(2.0, 3.5, 12.0, 10.5);
            for x in [5.0, 11.0] {
                cx.move_to(x, 2.0);
                cx.line_to(x, 5.0);
            }
            cx.move_to(2.0, 7.0);
            cx.line_to(14.0, 7.0);
        }
        let _ = cx.stroke();
    });
    icon
}

pub(super) fn focus_picker(page: &gtk::Box) {
    let Some(input) = page.first_child().and_then(|content| content.first_child()) else { return };
    let input = input.downgrade();
    page.add_tick_callback(move |page, _| {
        let stack = page.ancestor(gtk::Stack::static_type()).and_downcast::<gtk::Stack>();
        if stack.is_some_and(|stack| stack.is_transition_running()) {
            return glib::ControlFlow::Continue;
        }
        let input = input.clone();
        // Focus after the frame's layout and the native menu's queued focus changes.
        glib::idle_add_local_full(glib::Priority::LOW, move || {
            if let Some(input) = input.upgrade().filter(gtk::Widget::is_mapped) {
                let visible = input
                    .ancestor(gtk::Stack::static_type())
                    .and_downcast::<gtk::Stack>()
                    .and_then(|stack| stack.visible_child());
                if visible.is_none_or(|child| input.is_ancestor(&child)) && !input.grab_focus() {
                    input.child_focus(gtk::DirectionType::TabForward);
                }
            }
            glib::ControlFlow::Break
        });
        glib::ControlFlow::Break
    });
}

pub(super) fn connect_calendar_pick(calendar: &gtk::Calendar, picked: impl Fn(&str) + 'static) {
    let click = gtk::GestureClick::builder()
        .button(gdk::BUTTON_PRIMARY)
        .propagation_phase(gtk::PropagationPhase::Capture)
        .build();
    let pressed = Rc::new(Cell::new(false));
    let started = pressed.clone();
    click.connect_pressed(move |gesture, _, x, y| {
        started.set(gesture.widget().is_some_and(|widget| calendar_day_at(&widget, x, y)));
    });
    click.connect_released(move |gesture, _, x, y| {
        let Some(calendar) = gesture.widget().and_downcast::<gtk::Calendar>() else { return };
        if !pressed.replace(false) || !calendar_day_at(calendar.upcast_ref(), x, y) {
            return;
        }
        // GTK selects on press, but doesn't emit day-selected for the existing selection.
        if let Ok(date) = calendar.date().format("%Y-%m-%d") {
            picked(&date);
        }
    });
    calendar.add_controller(click);
}

fn calendar_day_at(widget: &gtk::Widget, x: f64, y: f64) -> bool {
    widget.pick(x, y, gtk::PickFlags::DEFAULT).is_some_and(|hit| hit.has_css_class("day-number"))
}

fn date_picker(item: &Item, tree: &Tree, field: &'static str) -> DatePicker {
    let date = tree.date(item.note.id, field);
    DatePicker {
        explicit: item.explicit_date(field).is_some(),
        field,
        note: item.note.id,
        source: date
            .as_ref()
            .filter(|date| date.source != item.note.id)
            .map(|date| tree.items[&date.source].title.clone()),
        value: date.map(|date| date.value),
    }
}

pub(super) fn append_picker_menu(menu: &gio::Menu, label: &str, name: &str) {
    let submenu = gio::Menu::new();
    let item = gio::MenuItem::new(None, None);
    item.set_attribute_value("custom", Some(&name.to_variant()));
    submenu.append_item(&item);
    menu.append_submenu(Some(label), &submenu);
}

const CSS: &str = "
list.zib-work-picker-list > row {
    margin: 0;
    min-height: 0;
    padding: 1px 2px;
}
.zib-work-emphasis.zib-work-overdue {
    color: @error_color;
}
.zib-work-emphasis.zib-work-warning {
    color: @zib_due_warning;
}
.zib-work-emphasis.zib-work-overdue .zib-work-title-text,
.zib-work-emphasis.zib-work-warning .zib-work-title-text {
    font-weight: bold;
}
button.zib-work-field-control,
menubutton.zib-work-field-control > button {
    font-weight: bold;
    padding-left: 8px;
    padding-right: 8px;
}
checkbutton.zib-work-field-control {
    padding-left: 0;
}
menubutton.zib-work-quiet > button:hover {
    background-color: transparent;
    background-image: none;
    box-shadow: none;
}
menubutton.zib-work-parent > button image {
    -gtk-icon-transform: scaleX(-1);
}
button.zib-work-title,
button.zib-work-title label {
    font-weight: normal;
}
flowbox.zib-task-controls > flowboxchild {
    padding: 0;
}
flowbox.zib-task-controls > flowboxchild > menubutton > button,
box.zib-work-details > menubutton > button {
    padding-left: 0;
    padding-right: 3px;
}
box.zib-work-details > menubutton > button {
    font-weight: normal;
    min-height: 18px;
    padding-bottom: 0;
    padding-top: 0;
}
box.zib-task-after {
    box-shadow: inset 0 -2px @accent_color;
}
box.zib-task-before {
    box-shadow: inset 0 2px @accent_color;
}
box.zib-task-subtask {
    background-color: alpha(@accent_bg_color, 0.15);
    border-radius: 4px;
    box-shadow: inset 0 0 0 1px @accent_color;
}
";

fn style() {
    thread_local! {
        static ADDED: Cell<bool> = const { Cell::new(false) };
    }
    if ADDED.replace(true) {
        return;
    }
    let Some(display) = gdk::Display::default() else { return };
    let provider = gtk::CssProvider::new();
    let manager = adw::StyleManager::default();
    load_style(&provider, manager.is_dark());
    gtk::style_context_add_provider_for_display(
        &display,
        &provider,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
    manager.connect_dark_notify(move |manager| load_style(&provider, manager.is_dark()));
}

fn load_style(provider: &gtk::CssProvider, dark: bool) {
    let warning = if dark { "#ffc300" } else { "#d6a400" };
    provider.load_from_string(&format!("@define-color zib_due_warning {warning};\n{CSS}"));
}

fn project_candidates(tree: &Tree, note: Id) -> Vec<(Id, String)> {
    let mut candidates: Vec<_> = tree
        .items
        .iter()
        .filter(|(id, item)| {
            **id != note
                && item.note.type_name == schema::PROJECT
                && !tree.ancestors(**id).contains(&note)
        })
        .map(|(id, item)| (*id, display_title(&item.title).to_owned()))
        .collect();
    candidates
        .sort_by_cached_key(|(id, title)| (tree.items[id].archived, title.to_lowercase(), *id));
    candidates
}

pub(super) fn select_date(calendar: &gtk::Calendar, date: &str) {
    if let Ok(date) = glib::DateTime::from_iso8601(&format!("{date}T12:00:00Z"), None) {
        calendar.select_day(&date);
    }
}
