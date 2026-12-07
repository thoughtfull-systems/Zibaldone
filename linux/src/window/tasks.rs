//! Project context, compact task rows, and their inline title and date controls.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::Duration;

use adw::prelude::*;
use gtk::glib;
use zib_core::Id;
use zib_core::schema::{self, Value};
use zib_core::work::{Item, Tree};

use crate::app::core;

use super::{Window, ask};

mod controls;
mod drag;
mod drawer;
mod flow;
mod quick_add;
mod recurrence;
mod status;
mod titles;

pub(super) use drawer::DrawerOrigin;
use quick_add::Section;

type AdditionKey = (Id, Id, &'static str);

pub(super) struct WorkPanel {
    additions: RefCell<HashMap<AdditionKey, Rc<quick_add::AddRow>>>,
    completed: Cell<bool>,
    dragging: Cell<bool>,
    pub drawer: drawer::TaskDrawer,
    expanded: RefCell<HashSet<Id>>,
    pub filters: gtk::Box,
    generation: Cell<u64>,
    pub header: gtk::Box,
    pub(super) popovers: Cell<usize>,
    project_waiting: RefCell<Option<Rc<status::ProjectWaiting>>>,
    refresh_pending: Cell<bool>,
    pub(super) results_pending: Cell<bool>,
    reveal: Cell<bool>,
    row_expanders: gtk::SizeGroup,
    row_indicators: gtk::SizeGroup,
    pub selected: Cell<Option<Id>>,
    pub start_body: gtk::Button,
    title_open: RefCell<Option<glib::SourceId>>,
    titles: RefCell<HashMap<(Id, Id), Rc<titles::TitleEdit>>>,
    pub tree: RefCell<Tree>,
    pub widget: gtk::Box,
}

impl WorkPanel {
    pub fn new() -> Self {
        let filters = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        filters.add_css_class("zib-work-filters");
        filters.set_halign(gtk::Align::End);
        filters.set_visible(false);
        let start_body = notes_button("");
        start_body.set_visible(false);
        let header = gtk::Box::new(gtk::Orientation::Vertical, 6);
        header.add_css_class("zib-work-header");
        let widget = gtk::Box::new(gtk::Orientation::Vertical, 6);
        widget.add_css_class("zib-work-sections");
        header.set_visible(false);
        widget.set_visible(false);
        Self {
            additions: RefCell::default(),
            completed: Cell::new(false),
            dragging: Cell::new(false),
            drawer: drawer::TaskDrawer::new(),
            expanded: RefCell::default(),
            filters,
            generation: Cell::new(0),
            header,
            popovers: Cell::new(0),
            project_waiting: RefCell::default(),
            refresh_pending: Cell::new(false),
            results_pending: Cell::new(false),
            reveal: Cell::new(false),
            row_expanders: gtk::SizeGroup::new(gtk::SizeGroupMode::Horizontal),
            row_indicators: gtk::SizeGroup::new(gtk::SizeGroupMode::Horizontal),
            selected: Cell::new(None),
            start_body,
            title_open: RefCell::default(),
            titles: RefCell::default(),
            tree: RefCell::default(),
            widget,
        }
    }
}

pub(super) fn style_work_row(row: &impl IsA<gtk::Widget>, item: &Item, tree: &Tree) {
    row.add_css_class("zib-work-emphasis");
    if item.completed() {
        row.add_css_class("dim-label");
    } else {
        let due = tree.date(item.note.id, "due-on");
        let (_, class) = zib_core::work::urgency(due.as_ref().map(|date| date.value.as_str()));
        match class {
            "error" => row.add_css_class("zib-work-overdue"),
            "warning" => row.add_css_class("zib-work-warning"),
            _ => {}
        }
    }
}

fn panel() -> gtk::Box {
    gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(8)
        .margin_start(12)
        .margin_end(12)
        .margin_top(12)
        .margin_bottom(12)
        .build()
}

fn work_expander(expanded: bool, project: bool) -> gtk::Button {
    let button = gtk::Button::builder()
        .icon_name(if expanded { "pan-down-symbolic" } else { "pan-end-symbolic" })
        .valign(gtk::Align::Center)
        .build();
    button.add_css_class("flat");
    button.add_css_class("zib-task-expander");
    button.set_tooltip_text(Some(if project {
        "Expand or collapse subprojects"
    } else {
        "Expand or collapse subtasks"
    }));
    button
}

pub(super) fn recurrence_indicator() -> gtk::Image {
    let icon = gtk::Image::from_icon_name("media-playlist-repeat-symbolic");
    icon.set_tooltip_text(Some("Recurring task"));
    icon.update_property(&[gtk::accessible::Property::Label("Recurring task")]);
    icon
}

fn display_title(title: &str) -> &str {
    if title.trim().is_empty() { "Untitled" } else { title }
}

fn clear(panel: &gtk::Box) {
    while let Some(child) = panel.first_child() {
        panel.remove(&child);
    }
}

fn notes_button(label: &str) -> gtk::Button {
    let button =
        gtk::Button::builder().label(label).css_classes(["flat", "zib-work-start-body"]).build();
    if let Some(text) = button.child().and_downcast::<gtk::Label>() {
        text.set_xalign(0.0);
    }
    button
}

fn work_body(kind: &str, title: &str) -> String {
    let mut body = if kind == schema::PROJECT { "# ".to_owned() } else { String::new() };
    for character in title.trim().chars() {
        if character.is_ascii_punctuation() {
            body.push('\\');
        }
        body.push(character);
    }
    body.push_str("\n\n");
    body
}

impl Window {
    pub(super) fn connect_work(&self) {
        self.connect_task_drawer();
        let weak = std::rc::Rc::downgrade(&self.0);
        let mut date = zib_core::work::today();
        // Queries using today and urgency labels must refresh even when no note changes.
        glib::timeout_add_local(Duration::from_secs(30), move || {
            let Some(inner) = weak.upgrade() else { return glib::ControlFlow::Break };
            let today = zib_core::work::today();
            if date != today {
                date = today;
                let window = Window(inner);
                window.reload_notes();
                window.refresh_work();
            }
            glib::ControlFlow::Continue
        });
    }

    /// Opens an occurrence or reveals a task in its nearest work context.
    pub fn open_note(&self, space: Id, note: Id) {
        self.open_note_at_highlight(space, note, None);
    }

    pub(super) fn open_note_at_highlight(&self, space: Id, note: Id, highlight: Option<Id>) {
        self.open_work_context(space, note, false, highlight);
    }

    pub(super) fn open_search_result(&self, space: Id, note: Id) {
        self.open_work_context(space, note, true, None);
    }

    fn open_work_context(&self, space: Id, note: Id, search_result: bool, highlight: Option<Id>) {
        let opening = self.begin_open();
        let (w, state) = (self.clone(), self.inner().state.clone());
        glib::spawn_future_local(async move {
            let tree = core(async move { state.work_tree(space).await }).await;
            if w.inner().opening.get() != opening {
                return;
            }
            let mut context = note;
            if let Ok(tree) = tree {
                let open_series = search_result && tree.recurrence_rules.contains_key(&note);
                if !open_series {
                    context = tree.context(note);
                }
                if !open_series
                    && tree.items.get(&note).is_some_and(|item| {
                        item.note.type_name == schema::TASK && !item.note.is_task_occurrence()
                    })
                {
                    w.inner().work.selected.set(Some(note));
                    w.inner().work.reveal.set(true);
                    w.inner().work.expanded.borrow_mut().extend(tree.ancestors(note));
                } else {
                    w.inner().work.selected.set(None);
                }
            }
            let already_open = !w.inner().workspace.showing_tasks.get()
                && w.inner()
                    .editor
                    .borrow()
                    .as_ref()
                    .is_some_and(|e| e.space == space && e.note == context);
            if already_open {
                if context == note
                    && let Some(highlight) = highlight
                {
                    w.jump_to_pdf_highlight(highlight);
                }
                w.refresh_work();
            } else {
                w.open_note_direct_at_highlight(
                    space,
                    context,
                    highlight.filter(|_| context == note),
                );
            }
        });
    }

    fn open_task(&self, space: Id, task: Id) {
        self.inner().focus_body.set(true);
        self.open_note_direct(space, task);
    }

    pub(super) fn refresh_work(&self) {
        let Some((space, note)) = self.inner().editor.borrow().as_ref().map(|e| (e.space, e.note))
        else {
            return;
        };
        let work = &self.inner().work;
        if work.popovers.get() > 0 {
            work.refresh_pending.set(true);
            return;
        }
        let generation = work.generation.get().wrapping_add(1);
        work.generation.set(generation);
        let (w, state) = (self.clone(), self.inner().state.clone());
        glib::spawn_future_local(async move {
            let loaded = core(async move {
                let tree = state.work_tree(space).await?;
                let completed = state.show_completed(space, note).await?;
                Ok::<_, zib_core::Error>((tree, completed))
            })
            .await;
            let Ok((tree, completed)) = loaded else { return };
            if w.inner().work.generation.get() != generation
                || !w
                    .inner()
                    .editor
                    .borrow()
                    .as_ref()
                    .is_some_and(|e| e.space == space && e.note == note)
            {
                return;
            }
            if w.inner().work.popovers.get() > 0 || w.inner().work.dragging.get() {
                w.inner().work.refresh_pending.set(true);
                return;
            }
            let selected = w.inner().work.selected.get();
            if selected.is_some_and(|id| tree.context(id) != note) {
                w.inner().work.selected.set(None);
            }
            w.inner().work.completed.set(completed);
            *w.inner().work.tree.borrow_mut() = tree;
            w.draw_work(space, note);
        });
    }

    fn draw_work(&self, space: Id, note: Id) {
        let work = &self.inner().work;
        let focused = self
            .focused_task_title()
            .or_else(|| self.focused_work_addition())
            .or_else(|| self.focused_project_waiting());
        clear(&work.header);
        clear(&work.filters);
        work.filters.set_visible(false);
        self.detach_task_drawer(DrawerOrigin::Hierarchy);
        clear(&work.widget);
        let tree = work.tree.borrow();
        let Some(item) = tree.items.get(&note) else {
            work.header.set_visible(false);
            work.widget.set_visible(false);
            self.finish_task_drawer_layout(DrawerOrigin::Hierarchy);
            return;
        };
        let series = tree.series.contains(&note);
        work.header.set_visible(true);
        work.widget.set_visible(true);
        let (projects, tasks): (Vec<_>, Vec<_>) = tree
            .children(note)
            .into_iter()
            .partition(|id| tree.items[id].note.type_name == schema::PROJECT);
        self.update_work_breadcrumb(space, item, &tree);
        let project = item.note.type_name == schema::PROJECT;
        let completion =
            (!series && !item.note.is_task_occurrence()).then(|| self.completion(space, item));
        work.header.append(&self.work_controls(space, item, &tree, None, completion.as_ref()));
        work.start_body.set_label(if project {
            "Add project notes…"
        } else {
            "Add task notes…"
        });
        work.header.append(&work.start_body);
        self.update_work_body_action();
        if !projects.is_empty() || !tasks.is_empty() {
            let completed = self.show_completed_checkbox(space, note);
            work.filters.append(&completed);
            work.filters.set_visible(true);
        }
        if project {
            self.draw_work_section(space, note, Section::Subprojects, projects, &tree);
        }
        if series {
            self.draw_occurrence_history(space, note, &tree);
        }
        let section = if project { Section::Tasks } else { Section::Subtasks };
        self.draw_work_section(space, note, section, tasks, &tree);
        drop(tree);
        self.finish_task_drawer_layout(DrawerOrigin::Hierarchy);
        if let Some(entry) = focused.filter(|entry| {
            entry.is_ancestor(&work.widget)
                || (entry.get_visible() && entry.is_ancestor(&work.header))
        }) {
            if let Some(view) = entry.parent().and_downcast::<gtk::Stack>() {
                view.set_visible_child_name("entry");
            }
            entry.grab_focus_without_selecting();
        }
        if work.reveal.replace(false) {
            self.reveal_task_title();
        }
    }

    pub(super) fn update_work_body_action(&self) {
        let inner = self.inner();
        let show = inner.work.header.get_visible() && inner.widget.offers_work_body();
        inner.work.start_body.set_visible(show);
    }

    fn draw_work_section(
        &self,
        space: Id,
        note: Id,
        section: Section,
        items: Vec<Id>,
        tree: &Tree,
    ) {
        let empty = items.is_empty();
        if !empty || self.work_addition_revealed(space, note, section) {
            self.draw_work_list(space, section, items, tree);
        }
        self.work_addition(space, note, section, empty);
    }

    fn show_completed_checkbox(&self, space: Id, note: Id) -> gtk::CheckButton {
        let completed = gtk::CheckButton::with_label("Show completed");
        completed.set_active(self.inner().work.completed.get());
        let w = self.clone();
        completed.connect_toggled(move |button| {
            button.set_sensitive(false);
            let completed = button.is_active();
            let (w, state) = (w.clone(), w.inner().state.clone());
            glib::spawn_future_local(async move {
                let saved =
                    core(async move { state.set_show_completed(space, note, completed).await })
                        .await;
                if let Err(error) = saved {
                    w.toast(&format!("Couldn't save Show completed: {error}"));
                }
                w.refresh_work();
            });
        });
        completed
    }

    fn draw_work_list(&self, space: Id, section: Section, items: Vec<Id>, tree: &Tree) {
        let work = &self.inner().work;
        let heading = gtk::Label::builder().label(section.title()).xalign(0.0).build();
        heading.add_css_class("zib-work-section-title");
        heading.add_css_class("heading");
        work.widget.append(&heading);
        let show_completed = work.completed.get();
        let selected = work.selected.get();
        let visible = |id: &Id| {
            show_completed
                || self.task_drawer_matches(DrawerOrigin::Hierarchy, space, *id)
                || selected == Some(*id)
                || !tree.items[id].completed()
                || tree.unfinished_below(*id)
        };
        let mut pending: Vec<_> =
            items.into_iter().rev().filter(&visible).map(|id| (id, 0)).collect();
        while let Some((id, depth)) = pending.pop() {
            let item = &tree.items[&id];
            let mut children = tree
                .children(id)
                .into_iter()
                .rev()
                .filter(|id| tree.items[id].note.type_name == section.kind())
                .filter(&visible)
                .peekable();
            let has_children = children.peek().is_some();
            let expanded = has_children && work.expanded.borrow().contains(&id);
            self.work_hierarchy_row(space, item, depth, tree, has_children, expanded);
            if expanded {
                pending.extend(children.map(|id| (id, depth + 1)));
            }
        }
    }

    fn work_hierarchy_row(
        &self,
        space: Id,
        item: &Item,
        depth: i32,
        tree: &Tree,
        has_children: bool,
        expanded: bool,
    ) {
        let id = item.note.id;
        let toggle = work_expander(expanded, item.note.type_name == schema::PROJECT);
        toggle.set_sensitive(has_children);
        let w = self.clone();
        toggle.connect_clicked(move |_| {
            let mut expanded = w.inner().work.expanded.borrow_mut();
            if !expanded.remove(&id) {
                expanded.insert(id);
            }
            drop(expanded);
            w.refresh_work();
        });
        let indicator = if tree.series.contains(&id) {
            recurrence_indicator().upcast()
        } else {
            self.completion(space, item).upcast()
        };
        let row = self.work_row(space, item, depth, tree, &toggle, &indicator);
        let list = &self.inner().work.widget;
        list.append(&row);
        self.attach_task_drawer(DrawerOrigin::Hierarchy, list, space, item, tree);
    }

    fn work_row(
        &self,
        space: Id,
        item: &Item,
        depth: i32,
        tree: &Tree,
        expander: &gtk::Button,
        indicator: &gtk::Widget,
    ) -> gtk::Box {
        let work = &self.inner().work;
        let row = gtk::Box::new(gtk::Orientation::Vertical, 0);
        row.add_css_class("zib-work-row");
        style_work_row(&row, item, tree);
        row.set_margin_start(depth.min(8) * 14);
        let grid = gtk::Grid::new();
        work.row_expanders.add_widget(expander);
        grid.attach(expander, 0, 0, 1, 1);
        let heading = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        heading.add_css_class("zib-work-row-heading");
        indicator.add_css_class("zib-work-row-indicator");
        indicator.set_valign(gtk::Align::Center);
        work.row_indicators.add_widget(indicator);
        heading.append(indicator);
        let title = self.work_title_view(space, item);
        if let Some(parent) = title.parent().and_downcast::<gtk::Box>() {
            parent.remove(&title);
        }
        heading.append(&title);
        grid.attach(&heading, 1, 0, 1, 1);
        let details = self.work_details(space, item, tree);
        if details.is_visible() {
            let line = gtk::Box::new(gtk::Orientation::Horizontal, 0);
            line.add_css_class("zib-work-column-content");
            let spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
            work.row_indicators.add_widget(&spacer);
            line.append(&spacer);
            line.append(&details);
            grid.attach(&line, 1, 1, 1, 1);
        }
        row.append(&grid);
        self.connect_work_context_menu(&row, space, item, tree);
        self.work_drop_target(&row, space, item);
        row
    }

    fn completion(&self, space: Id, item: &Item) -> gtk::CheckButton {
        let check = gtk::CheckButton::new();
        let label = format!("Complete {}", display_title(&item.title));
        check.update_property(&[gtk::accessible::Property::Label(&label)]);
        check.set_active(item.completed());
        check.set_tooltip_text(Some(&label));
        let (w, id) = (self.clone(), item.note.id);
        let occurrence = item.note.is_task_occurrence();
        check.connect_toggled(move |check| {
            if occurrence {
                use zib_core::recurrence::Outcome;
                let outcome = if check.is_active() { Outcome::Completed } else { Outcome::Open };
                w.save_occurrence(space, id, outcome, String::new());
                return;
            }
            let date = check.is_active().then(|| Value::Date(zib_core::work::today()));
            w.save_work_field(space, id, "completed-on", date);
        });
        check
    }

    pub(in crate::window) fn overview_completion(
        &self,
        space: Id,
        item: &Item,
        tree: &Tree,
    ) -> Option<gtk::Widget> {
        let id = item.note.id;
        if !zib_core::work::is_task(&item.note.type_name) {
            None
        } else if let Some(occurrence) = tree.occurrences.get(&id) {
            Some(self.occurrence_completion(space, item, occurrence).upcast())
        } else if tree.series.contains(&id) {
            Some(recurrence_indicator().upcast())
        } else {
            Some(self.completion(space, item).upcast())
        }
    }

    pub(super) fn forget_deleted_notes(&self, space: Id, deleted: &[Id]) {
        let last = &self.inner().workspace.last_note;
        if last.get().is_some_and(|(home, note)| home == space && deleted.contains(&note)) {
            last.set(None);
        }
        for id in deleted {
            self.discard_task_title(space, *id);
            self.inner().work.expanded.borrow_mut().remove(id);
        }
        self.inner()
            .work
            .additions
            .borrow_mut()
            .retain(|(s, parent, _), _| *s != space || !deleted.contains(parent));
        if self.inner().work.selected.get().is_some_and(|id| deleted.contains(&id)) {
            self.inner().work.selected.set(None);
        }
        for history in [&self.inner().back, &self.inner().forward] {
            history.borrow_mut().retain(|entry| match entry {
                super::Location::Note(s, id) => *s != space || !deleted.contains(id),
                _ => true,
            });
        }
        self.update_history();
        let open = self
            .inner()
            .editor
            .borrow()
            .as_ref()
            .is_some_and(|editor| editor.space == space && deleted.contains(&editor.note));
        if open {
            self.close_editor();
            self.inner().stack.set_visible_child_name("empty");
        }
        self.refresh_work();
        self.reload_notes();
    }

    fn save_work_field(&self, space: Id, note: Id, field: &'static str, value: Option<Value>) {
        let (w, state) = (self.clone(), self.inner().state.clone());
        glib::spawn_future_local(async move {
            match core(async move { state.set_work_field(space, note, field, value).await }).await {
                Ok(()) => {
                    if field == "parent-id" {
                        w.open_note(space, note);
                    } else {
                        w.refresh_work();
                    }
                    w.reload_notes();
                    w.reload_saved_searches();
                }
                Err(error) => w.toast(&format!("Couldn't update task or project: {error}")),
            }
        });
    }

    pub(super) fn new_work(&self, kind: &'static str) {
        let Some(default) = self.current_space_id() else {
            self.toast("Make a space first");
            return;
        };
        if kind == schema::PROJECT {
            self.new_named_project(default);
        } else {
            self.create_work_note(default, kind, "", None);
        }
    }

    fn new_named_project(&self, default: Id) {
        let spaces = self.inner().spaces.borrow().clone();
        let names: Vec<_> = spaces.iter().map(|(_, name, _)| name.as_str()).collect();
        let space = gtk::DropDown::from_strings(&names);
        if let Some(index) = spaces.iter().position(|(id, _, _)| *id == default) {
            space.set_selected(u32::try_from(index).unwrap_or(0));
        }
        space.update_property(&[gtk::accessible::Property::Label("Space")]);
        let title =
            gtk::Entry::builder().placeholder_text("Project name").activates_default(true).build();
        title.update_property(&[gtk::accessible::Property::Label("Project name")]);
        let content = gtk::Box::new(gtk::Orientation::Vertical, 8);
        content.append(&title);
        content.append(&gtk::Label::builder().label("Space").xalign(0.0).build());
        content.append(&space);
        let dialog = adw::AlertDialog::new(Some("New project"), None);
        dialog.add_responses(&[("cancel", "Cancel"), ("create", "Create project")]);
        dialog.set_default_response(Some("create"));
        dialog.set_response_appearance("create", adw::ResponseAppearance::Suggested);
        dialog.set_response_enabled("create", false);
        dialog.set_extra_child(Some(&content));
        title.connect_map(|entry| {
            let weak = entry.downgrade();
            glib::idle_add_local_once(move || {
                if let Some(entry) = weak.upgrade() {
                    entry.grab_focus();
                }
            });
        });
        title.connect_changed(glib::clone!(
            #[weak]
            dialog,
            move |title| dialog.set_response_enabled("create", !title.text().trim().is_empty())
        ));
        let w = self.clone();
        glib::spawn_future_local(async move {
            if dialog.choose_future(Some(&w.inner().window)).await == "create"
                && let Some((space, _, _)) = spaces.get(space.selected() as usize)
            {
                w.create_work_note(*space, schema::PROJECT, &title.text(), None);
            }
        });
    }

    pub(in crate::window) fn new_child_task(&self, space: Id, parent: Id) {
        let heading = if self
            .inner()
            .editor
            .borrow()
            .as_ref()
            .is_some_and(|editor| editor.type_name == schema::PROJECT)
        {
            "Add task"
        } else {
            "Add subtask"
        };
        let w = self.clone();
        glib::spawn_future_local(async move {
            if let Some(title) = ask(&w.inner().window, heading, "", "Add").await
                && !title.trim().is_empty()
            {
                w.create_work_note(space, schema::TASK, &title, Some(parent));
            }
        });
    }

    fn create_work_note(&self, space: Id, kind: &'static str, title: &str, parent: Option<Id>) {
        self.use_space(space);
        let body = if title.is_empty() { String::new() } else { work_body(kind, title) };
        let (w, state) = (self.clone(), self.inner().state.clone());
        glib::spawn_future_local(async move {
            match core(async move { state.create_work(space, kind, &body, parent).await }).await {
                Ok(note) => {
                    w.reload_notes();
                    w.reload_saved_searches();
                    w.open_task(space, note);
                }
                Err(error) => w.toast(&format!("Couldn't create {kind}: {error}")),
            }
        });
    }
}
