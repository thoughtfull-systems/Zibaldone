//! Workspace navigation, search entry points, and the cross-space task views.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;

use adw::prelude::*;
use gtk::{gio, glib};
use zib_core::Id;
use zib_core::search::Sort;

use crate::app::core;

use super::results::ResultItem;
use super::tasks::DrawerOrigin;
use super::{Location, Window};

#[derive(Clone, Copy, Default, Eq, PartialEq)]
pub(super) enum TaskView {
    #[default]
    Today,
    Upcoming,
    Anytime,
    Projects,
}

impl TaskView {
    const ALL: [Self; 4] = [Self::Today, Self::Upcoming, Self::Anytime, Self::Projects];

    fn action() -> gio::SimpleAction {
        gio::SimpleAction::new_stateful(
            "task-view",
            Some(glib::VariantTy::STRING),
            &Self::default().label().to_variant(),
        )
    }

    fn label(self) -> &'static str {
        match self {
            Self::Today => "Today",
            Self::Upcoming => "Upcoming",
            Self::Anytime => "Anytime",
            Self::Projects => "Projects",
        }
    }

    fn query(self) -> (String, Sort) {
        let (query, sort) = match self {
            Self::Today => ("@type=task AND @scheduled-on=today", Sort::Due),
            Self::Upcoming => ("@type=task AND @scheduled-on>today", Sort::Due),
            Self::Anytime => ("@type=task AND @scheduled-on!?", Sort::Due),
            Self::Projects => ("@type=project AND @parent-id!?", Sort::Title),
        };
        (format!("{query} AND @archived=false AND @completed-on!? AND @skipped-on!?"), sort)
    }
}

pub(super) struct Workspace {
    pub breadcrumb: gtk::Box,
    pub create_work: gtk::Button,
    pub editor_status: gtk::Label,
    pub footer: gtk::Box,
    pub last_note: Cell<Option<(Id, Id)>>,
    pub note_menu: gtk::MenuButton,
    note_actions: Cell<Option<(bool, &'static str)>>,
    pub note_tools: gtk::Box,
    pub overview: gtk::ScrolledWindow,
    pub results_header: gtk::Box,
    pub search_button: gtk::Button,
    pub showing_tasks: Cell<bool>,
    pub space_button: gtk::MenuButton,
    pub views: gtk::Box,
    create_note: RefCell<Option<gtk::Button>>,
    close_search: gtk::Button,
    edit_search: gtk::Button,
    generation: Cell<u64>,
    notes: gtk::Button,
    overview_list: gtk::ListBox,
    overview_rows: RefCell<Vec<(Id, Id)>>,
    overview_status: gtk::Label,
    overview_scope: gtk::Label,
    overview_title: gtk::Label,
    saved: gtk::MenuButton,
    search: gtk::Popover,
    space_choice: Cell<Option<Id>>,
    space_label: adw::ButtonContent,
    space_options: gio::Menu,
    pub task_view: Cell<TaskView>,
    task_view_action: gio::SimpleAction,
    tasks: gtk::Button,
}

impl Workspace {
    pub fn new() -> Self {
        let notes = icon_button("Notes", "accessories-text-editor-symbolic");
        let tasks = icon_button("Tasks", "view-list-symbolic");
        let saved = gtk::MenuButton::builder()
            .child(&icon_content("Saved searches", "user-bookmarks-symbolic"))
            .build();
        for button in [&notes, &tasks] {
            button.add_css_class("flat");
            button.add_css_class("zib-mode");
        }
        saved.add_css_class("flat");
        saved.set_halign(gtk::Align::End);
        saved.set_hexpand(true);
        let views = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        views.add_css_class("zib-view-bar");
        views.append(&notes);
        views.append(&tasks);
        views.append(&saved);

        let footer = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        footer.add_css_class("zib-footer");
        let spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        spacer.set_hexpand(true);
        footer.append(&spacer);
        let editor_status = gtk::Label::new(None);
        editor_status.add_css_class("zib-secondary");
        editor_status.set_margin_end(8);
        footer.append(&editor_status);

        let search = gtk::Popover::new();
        let search_button = search_button();
        let (results_header, edit_search, close_search) = results_header();

        let create_work = icon_button("New task", "list-add-symbolic");
        create_work.add_css_class("suggested-action");
        create_work.set_visible(false);
        let breadcrumb = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        breadcrumb.add_css_class("zib-breadcrumb");
        breadcrumb.set_visible(false);
        let note_menu = gtk::MenuButton::builder()
            .icon_name("view-more-symbolic")
            .tooltip_text("Note actions")
            .halign(gtk::Align::End)
            .css_classes(["flat"])
            .build();
        let note_tools = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        note_tools.add_css_class("zib-note-tools");
        let spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        spacer.set_hexpand(true);
        note_tools.append(&breadcrumb);
        note_tools.append(&spacer);
        note_tools.append(&note_menu);
        let overview_title = gtk::Label::builder().label("Today").xalign(0.0).build();
        overview_title.add_css_class("zib-page-title");
        let overview_scope = gtk::Label::builder().label("All spaces").xalign(0.0).build();
        overview_scope.add_css_class("zib-secondary");
        let overview_list = gtk::ListBox::new();
        overview_list.set_selection_mode(gtk::SelectionMode::None);
        overview_list.add_css_class("boxed-list");
        overview_list.add_css_class("zib-task-list");
        let overview_status = gtk::Label::builder().xalign(0.0).wrap(true).build();
        overview_status.add_css_class("dim-label");
        overview_list.set_placeholder(Some(&overview_status));
        let overview = task_overview(&overview_title, &overview_scope, &overview_list);
        let space_label = icon_content("All spaces", "folder-symbolic");
        let space_button = gtk::MenuButton::builder().child(&space_label).build();
        space_button.set_always_show_arrow(true);
        space_button.add_css_class("flat");
        Self {
            breadcrumb,
            create_work,
            editor_status,
            footer,
            last_note: Cell::default(),
            note_menu,
            note_actions: Cell::default(),
            note_tools,
            overview,
            results_header,
            search_button,
            showing_tasks: Cell::new(false),
            space_button,
            views,
            create_note: RefCell::default(),
            close_search,
            edit_search,
            generation: Cell::new(0),
            notes,
            overview_list,
            overview_rows: RefCell::default(),
            overview_status,
            overview_scope,
            overview_title,
            saved,
            search,
            space_choice: Cell::default(),
            space_label,
            space_options: gio::Menu::new(),
            task_view: Cell::default(),
            task_view_action: TaskView::action(),
            tasks,
        }
    }

    pub fn configure_spaces(&self, actions: &gio::Menu) {
        let menu = gio::Menu::new();
        menu.append_section(None, &self.space_options);
        let manage = gio::Menu::new();
        manage.append(Some("Import files…"), Some("win.import-files"));
        manage.append_submenu(Some("Manage spaces"), actions);
        menu.append_section(None, &manage);
        self.space_button.set_menu_model(Some(&menu));
    }

    pub fn scope(&self) -> Option<Id> {
        self.space_choice.get()
    }

    pub fn set_note_actions(&self, file: bool, archive_label: &'static str) {
        let state = Some((file, archive_label));
        if self.note_actions.replace(state) == state {
            return;
        }
        let menu = gio::Menu::new();
        let note = gio::Menu::new();
        note.append(Some("Note properties"), Some("win.note-properties"));
        note.append(Some("Copy note link"), Some("win.copy-note-link"));
        if file {
            note.append(Some("Open file externally"), Some("win.open-file"));
        }
        menu.append_section(None, &note);

        let manage = gio::Menu::new();
        manage.append(Some("Move note to space…"), Some("win.move-note"));
        manage.append(Some(archive_label), Some("win.archive-note"));
        menu.append_section(None, &manage);

        let print = gio::Menu::new();
        print.append(Some("Print note…"), Some("win.print"));
        print.append(Some("Print with linked notes…"), Some("win.print-linked"));
        menu.append_submenu(Some("Print"), &print);

        let delete = gio::Menu::new();
        delete.append(Some("Delete note…"), Some("win.delete-note"));
        menu.append_section(None, &delete);
        self.note_menu.set_menu_model(Some(&menu));
    }

    pub fn update_view(&self, overview: bool, kind: Option<&str>) {
        let work = kind.is_some_and(zib_core::work::is_work);
        self.editor_status.set_visible(!overview && kind.is_some());
        mode_style(&self.notes, !(overview || work));
        mode_style(&self.tasks, overview || work);
        self.create_work.set_visible(overview || work);
        let label = if overview {
            if self.task_view.get() == TaskView::Projects { "New project" } else { "New task" }
        } else if kind == Some(zib_core::schema::PROJECT) {
            "Add task"
        } else {
            "Add subtask"
        };
        self.create_work.set_child(Some(&icon_content(label, "list-add-symbolic")));
        if let Some(button) = &*self.create_note.borrow() {
            button.set_visible(!(overview || work));
        }
    }
}

pub(super) fn icon_content(label: &str, icon: &str) -> adw::ButtonContent {
    adw::ButtonContent::builder().icon_name(icon).label(label).build()
}

pub(super) fn icon_button(label: &str, icon: &str) -> gtk::Button {
    gtk::Button::builder().child(&icon_content(label, icon)).build()
}

fn task_overview(
    title: &gtk::Label,
    scope: &gtk::Label,
    list: &gtk::ListBox,
) -> gtk::ScrolledWindow {
    const GUTTER: i32 = 24;

    let overview_heading = gtk::Box::new(gtk::Orientation::Vertical, 4);
    overview_heading.add_css_class("zib-task-heading");
    overview_heading.append(title);
    overview_heading.append(scope);
    let content = gtk::Box::new(gtk::Orientation::Vertical, 18);
    content.add_css_class("zib-overview");
    content.set_margin_start(GUTTER);
    content.set_margin_end(GUTTER);
    content.append(&overview_heading);
    content.append(&task_filters());
    content.append(list);
    let clamp = adw::Clamp::builder().child(&content).build();
    let scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .child(&clamp)
        .build();
    super::follow_column_width(&clamp, &scroll, 2 * GUTTER);
    scroll
}

fn task_filters() -> gtk::Box {
    let tabs = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    tabs.add_css_class("zib-task-filters");
    let mut first: Option<gtk::ToggleButton> = None;
    for view in TaskView::ALL {
        let filter = gtk::ToggleButton::with_label(view.label());
        filter.add_css_class("flat");
        if let Some(first) = &first {
            filter.set_group(Some(first));
        } else {
            filter.set_active(true);
            first = Some(filter.clone());
        }
        filter.set_action_name(Some("workspace.task-view"));
        filter.set_action_target_value(Some(&view.label().to_variant()));
        tabs.append(&filter);
    }
    tabs
}

fn search_button() -> gtk::Button {
    let search_button = gtk::Button::new();
    let search_label = gtk::Box::new(gtk::Orientation::Horizontal, 7);
    search_label.append(&icon_content("Search", "edit-find-symbolic"));
    let shortcut = gtk::Label::new(Some("Ctrl K"));
    shortcut.add_css_class("zib-secondary");
    search_label.append(&shortcut);
    search_button.set_child(Some(&search_label));
    search_button.add_css_class("zib-search-button");
    search_button.set_tooltip_text(Some("Search notes (Ctrl+K)"));
    search_button
}

fn results_header() -> (gtk::Box, gtk::Button, gtk::Button) {
    let edit_search = gtk::Button::from_icon_name("document-edit-symbolic");
    edit_search.set_tooltip_text(Some("Edit search"));
    edit_search.add_css_class("flat");
    let close_search = gtk::Button::from_icon_name("window-close-symbolic");
    close_search.set_tooltip_text(Some("Close search results"));
    close_search.add_css_class("flat");
    let results_header = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    let label = gtk::Label::builder().label("Search results").hexpand(true).xalign(0.0).build();
    label.add_css_class("heading");
    results_header.append(&label);
    results_header.append(&edit_search);
    results_header.append(&close_search);
    (results_header, edit_search, close_search)
}

fn breadcrumb_button(text: &str) -> gtk::Button {
    let label = gtk::Label::builder()
        .label(text)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .max_width_chars(22)
        .build();
    gtk::Button::builder().child(&label).tooltip_text(text).css_classes(["flat"]).build()
}

fn mode_style(button: &gtk::Button, active: bool) {
    if active {
        button.add_css_class("zib-mode-active");
    } else {
        button.remove_css_class("zib-mode-active");
    }
    button.update_state(&[gtk::accessible::State::Selected(Some(active))]);
}

impl Window {
    pub(super) fn connect_workspace(&self, create_note: &gtk::Button) {
        let inner = self.inner();
        let workspace = &inner.workspace;
        *workspace.create_note.borrow_mut() = Some(create_note.clone());
        let w = self.clone();
        workspace.notes.connect_clicked(move |_| w.show_notes_workspace());
        let w = self.clone();
        workspace.tasks.connect_clicked(move |_| {
            w.visit(Location::Tasks(w.inner().workspace.task_view.get()));
        });
        let w = self.clone();
        workspace.create_work.connect_clicked(move |_| w.create_from_task_view());
        let w = self.clone();
        workspace.edit_search.connect_clicked(move |_| w.open_search(false));
        let w = self.clone();
        workspace.close_search.connect_clicked(move |_| {
            w.inner().sidebar_split.set_show_sidebar(false);
        });

        let search = &inner.search_sidebar;
        let search_toolbar = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let new_search = gtk::Button::with_label("New search");
        let show_results = gtk::Button::with_label("View results");
        show_results.add_css_class("suggested-action");
        search_toolbar.append(&new_search);
        search_toolbar.append(&show_results);
        search.widget.append(&search_toolbar);
        workspace.search.set_child(Some(&search.widget));
        let w = self.clone();
        new_search.connect_clicked(move |_| w.open_search(true));
        let w = self.clone();
        show_results.connect_clicked(move |_| {
            w.inner().workspace.search.popdown();
            w.show_search_results();
        });
        let saved_list = gtk::ListBox::new();
        saved_list.add_css_class("navigation-sidebar");
        let saved = gtk::Popover::builder().child(&super::picker_scroll(&saved_list)).build();
        workspace.saved.set_popover(Some(&saved));
        rebuild_saved_list(&saved_list, &search.picker);
        search.picker.connect_model_notify(glib::clone!(
            #[weak]
            saved_list,
            move |picker| rebuild_saved_list(&saved_list, picker)
        ));
        let w = self.clone();
        saved_list.connect_row_activated(move |_, row| {
            if let Ok(index) = u32::try_from(row.index()) {
                saved.popdown();
                w.inner().search_sidebar.picker.set_selected(index + 1);
                w.show_search_results();
            }
        });
        let w = self.clone();
        workspace.search_button.connect_clicked(move |_| w.open_search(true));
        let popup = workspace.search.downgrade();
        workspace.search_button.connect_unrealize(move |_| {
            if let Some(popup) = popup.upgrade()
                && popup.parent().is_some()
            {
                popup.unparent();
            }
        });
        let w = self.clone();
        inner.search.buffer().connect_changed(move |_| {
            if w.inner().workspace.search.is_visible() {
                w.show_search_results();
            }
        });
        self.connect_task_filters();
        self.show_mode();
    }

    fn connect_task_filters(&self) {
        let inner = self.inner();
        let workspace = &inner.workspace;
        let w = self.clone();
        workspace.overview_list.connect_row_activated(move |_, row| {
            let target = usize::try_from(row.index())
                .ok()
                .and_then(|index| w.inner().workspace.overview_rows.borrow().get(index).copied());
            if let Some((space, note)) = target {
                if w.inner().workspace.task_view.get() == TaskView::Projects {
                    w.open_note_direct(space, note);
                } else {
                    w.toggle_task_drawer(DrawerOrigin::Overview, space, note);
                }
            }
        });
        let w = self.clone();
        workspace.task_view_action.connect_activate(move |_, value| {
            let Some(label) = value.and_then(glib::Variant::str) else {
                return;
            };
            let Some(view) = TaskView::ALL.into_iter().find(|view| view.label() == label) else {
                return;
            };
            w.visit(Location::Tasks(view));
        });
        let actions = gtk::gio::SimpleActionGroup::new();
        actions.add_action(&workspace.task_view_action);
        let scope = gio::SimpleAction::new_stateful(
            "scope",
            Some(glib::VariantTy::STRING),
            &"".to_variant(),
        );
        let w = self.clone();
        scope.connect_activate(move |action, value| {
            let Some(value) = value.and_then(glib::Variant::str) else { return };
            let id = Id::parse(value).ok();
            w.inner().workspace.space_choice.set(id);
            action.set_state(&value.to_variant());
            w.update_space_label();
            w.set_ad_hoc_scope(id);
            w.refresh_task_overview();
        });
        actions.add_action(&scope);
        inner.window.insert_action_group("workspace", Some(&actions));
    }

    pub(super) fn reload_space_picker(&self) {
        let workspace = &self.inner().workspace;
        let menu = &workspace.space_options;
        let spaces = self.shown_spaces();
        menu.remove_all();
        menu.append(Some("All spaces"), Some("workspace.scope('')"));
        for (id, name) in &spaces {
            menu.append(Some(name), Some(&format!("workspace.scope('{id}')")));
        }
        if workspace.scope().is_some_and(|scope| !spaces.iter().any(|(id, _)| *id == scope)) {
            let _ = WidgetExt::activate_action(
                &self.inner().window,
                "workspace.scope",
                Some(&"".to_variant()),
            );
        }
        self.update_space_label();
    }

    fn update_space_label(&self) {
        let workspace = &self.inner().workspace;
        let name = self.space_name(workspace.scope()).unwrap_or_else(|| "All spaces".into());
        workspace.space_label.set_label(&name);
    }

    fn space_name(&self, space: Option<Id>) -> Option<String> {
        self.inner()
            .spaces
            .borrow()
            .iter()
            .find_map(|(id, name, _)| (Some(*id) == space).then(|| name.clone()))
    }

    pub(super) fn clear_breadcrumb(&self) {
        let trail = &self.inner().workspace.breadcrumb;
        while let Some(child) = trail.first_child() {
            trail.remove(&child);
        }
        trail.set_visible(false);
    }

    pub(super) fn update_work_breadcrumb(
        &self,
        space: Id,
        item: &zib_core::work::Item,
        tree: &zib_core::work::Tree,
    ) {
        self.clear_breadcrumb();
        let inner = self.inner();
        let trail = &inner.workspace.breadcrumb;
        trail.set_visible(true);
        let project = item.note.type_name == zib_core::schema::PROJECT;
        let mode = if project { "Projects" } else { "Tasks" };
        let space_button =
            breadcrumb_button(&self.space_name(Some(space)).unwrap_or_else(|| "Space".into()));
        let home = breadcrumb_button(mode);
        let w = self.clone();
        space_button.connect_clicked(move |_| {
            let _ = WidgetExt::activate_action(
                &w.inner().window,
                "workspace.scope",
                Some(&space.to_string().to_variant()),
            );
            w.open_work_overview(project);
        });
        let w = self.clone();
        home.connect_clicked(move |_| w.open_work_overview(project));
        trail.append(&space_button);
        trail.append(&gtk::Label::new(Some("/")));
        trail.append(&home);
        for id in tree.ancestors(item.note.id).into_iter().rev() {
            let name = &tree.items[&id].title;
            let button = breadcrumb_button(if name.is_empty() { "Untitled" } else { name });
            let w = self.clone();
            button.connect_clicked(move |_| w.open_note_direct(space, id));
            trail.append(&gtk::Label::new(Some("/")));
            trail.append(&button);
        }
    }

    fn open_work_overview(&self, project: bool) {
        let view =
            if project { TaskView::Projects } else { self.inner().workspace.task_view.get() };
        self.visit(Location::Tasks(view));
    }

    pub(super) fn open_search(&self, new: bool) {
        let inner = self.inner();
        inner.quick_search.popdown();
        if new {
            inner.search_sidebar.picker.set_selected(0);
            self.set_ad_hoc_scope(inner.workspace.scope());
        }
        if inner.workspace.search.parent().is_none() {
            inner.workspace.search.set_parent(&inner.workspace.search_button);
        }
        self.show_search_results();
        inner.workspace.search.popup();
        inner.search.grab_focus();
    }

    pub(super) fn close_search_popup(&self) {
        self.inner().workspace.search.popdown();
    }

    fn show_search_results(&self) {
        self.inner().sidebar_split.set_show_sidebar(true);
    }

    pub(super) fn toggle_agent(&self) {
        self.inner().chat.toggle();
    }

    pub(super) fn copy_note_link(&self) {
        let inner = self.inner();
        if let Some(note) = inner.editor.borrow().as_ref() {
            inner.window.clipboard().set_text(&format!("zib:note/{}", note.note));
            self.toast("Note link copied");
        }
    }

    pub(super) fn show_task_overview(&self, view: TaskView) {
        let inner = self.inner();
        self.begin_open();
        if self.location() != Location::Tasks(view) {
            self.close_task_drawer();
        }
        inner.workspace.task_view.set(view);
        inner.workspace.task_view_action.set_state(&view.label().to_variant());
        inner.workspace.showing_tasks.set(true);
        self.show_mode();
        self.refresh_task_overview();
    }

    fn show_notes_workspace(&self) {
        let inner = self.inner();
        let note = inner
            .editor
            .borrow()
            .as_ref()
            .filter(|editor| !zib_core::work::is_work(&editor.type_name))
            .map(|editor| (editor.space, editor.note))
            .or(inner.workspace.last_note.get());
        self.visit(note.map_or(Location::Empty, |(space, note)| Location::Note(space, note)));
    }

    pub(super) fn refresh_task_overview(&self) {
        let inner = self.inner();
        let workspace = &inner.workspace;
        if !workspace.showing_tasks.get() {
            return;
        }
        let generation = workspace.generation.get().wrapping_add(1);
        workspace.generation.set(generation);
        let view = workspace.task_view.get();
        workspace.overview_title.set_label(view.label());
        let name = self.space_name(workspace.scope()).unwrap_or_else(|| "All spaces".into());
        let scope = if view == TaskView::Today {
            format!("{} · {name}", chrono::Local::now().format("%A, %B %-d"))
        } else {
            name
        };
        workspace.overview_scope.set_label(&scope);
        let spaces: Vec<_> = self
            .shown_spaces()
            .into_iter()
            .filter(|(space, _)| workspace.scope().is_none_or(|id| id == *space))
            .collect();
        let (query, sort) = view.query();
        let (w, state) = (self.clone(), inner.state.clone());
        glib::spawn_future_local(async move {
            let names: HashMap<_, _> = spaces.into_iter().collect();
            let ids: Vec<_> = names.keys().copied().collect();
            let result = core(async move {
                let hits = state.search_shown(&ids, &query, sort, usize::MAX)?;
                let mut trees = HashMap::new();
                for space in ids {
                    trees.insert(space, state.work_tree(space).await?);
                }
                Ok::<_, zib_core::Error>((hits, trees))
            })
            .await;
            let workspace = &w.inner().workspace;
            if workspace.generation.get() != generation || !workspace.showing_tasks.get() {
                return;
            }
            w.detach_task_drawer(DrawerOrigin::Overview);
            workspace.overview_list.remove_all();
            workspace.overview_rows.borrow_mut().clear();
            match result {
                Ok((hits, trees)) => {
                    workspace.overview_status.set_label(if view == TaskView::Projects {
                        "No projects in the visible spaces."
                    } else {
                        "No tasks in this view."
                    });
                    for (space, hit) in hits {
                        let note = hit.id;
                        let row = w.task_overview_row(space, hit, trees.get(&space), &names);
                        workspace.overview_list.append(&row);
                        workspace.overview_rows.borrow_mut().push((space, note));
                    }
                }
                Err(error) => workspace.overview_status.set_label(&error.to_string()),
            }
            w.finish_task_drawer_layout(DrawerOrigin::Overview);
        });
    }

    fn task_overview_row(
        &self,
        space: Id,
        hit: zib_core::search::Hit,
        tree: Option<&zib_core::work::Tree>,
        names: &HashMap<Id, String>,
    ) -> gtk::ListBoxRow {
        let note = hit.id;
        let row = self.result_row(&ResultItem { hit, space }, tree, names);
        if let Some(tree) = tree
            && let Some(item) = tree.items.get(&note)
            && let Some(content) = row.child()
        {
            row.set_child(None::<&gtk::Widget>);
            let heading = gtk::Box::new(gtk::Orientation::Horizontal, 4);
            if let Some(check) = self.overview_completion(space, item, tree) {
                check.set_valign(gtk::Align::Center);
                heading.append(&check);
            }
            heading.append(&content);
            let body = gtk::Box::new(gtk::Orientation::Vertical, 0);
            body.append(&heading);
            row.set_child(Some(&body));
            if self.attach_task_drawer(DrawerOrigin::Overview, &body, space, item, tree) {
                row.set_activatable(false);
                row.remove_css_class("dim-label");
            }
        }
        row
    }

    fn create_from_task_view(&self) {
        let inner = self.inner();
        if inner.workspace.showing_tasks.get() {
            let kind = if inner.workspace.task_view.get() == TaskView::Projects {
                zib_core::schema::PROJECT
            } else {
                zib_core::schema::TASK
            };
            self.new_work(kind);
        } else if let Some((space, parent)) =
            inner.editor.borrow().as_ref().map(|editor| (editor.space, editor.note))
        {
            self.new_child_task(space, parent);
        }
    }
}

fn rebuild_saved_list(list: &gtk::ListBox, picker: &gtk::DropDown) {
    list.remove_all();
    let Some(model) = picker.model().and_downcast::<gtk::StringList>() else { return };
    for index in 1..model.n_items() {
        if let Some(name) = model.string(index) {
            let row =
                adw::ActionRow::builder().title(super::escape(&name)).activatable(true).build();
            list.append(&row);
        }
    }
    let empty = gtk::Label::new(Some("No saved searches"));
    empty.add_css_class("dim-label");
    list.set_placeholder(Some(&empty));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::State;
    use crate::test_support::{init_gtk, present, until};
    use zib_core::channel::Dirs;
    use zib_core::schema::Value;

    #[test]
    fn task_views_exclude_completed_and_archived_items() {
        let runtime = crate::app::test_runtime();
        let root = tempfile::tempdir().unwrap();
        runtime.block_on(async {
            let state = State::for_test(Dirs::under(root.path())).await.unwrap();
            let space = state.spaces().await[0].0;
            let today = chrono::Local::now().date_naive();
            for (view, kind, scheduled) in [
                (TaskView::Today, "task", Some(today)),
                (TaskView::Upcoming, "task", Some(today + chrono::Days::new(1))),
                (TaskView::Anytime, "task", None),
                (TaskView::Projects, "project", None),
            ] {
                let active = state.create_work(space, kind, "Active", None).await.unwrap();
                let archived = state.create_work(space, kind, "Archived", None).await.unwrap();
                let completed = state.create_work(space, kind, "Completed", None).await.unwrap();
                if let Some(date) = scheduled {
                    for id in [active, archived, completed] {
                        state
                            .set_work_field(
                                space,
                                id,
                                "scheduled-on",
                                Some(Value::Date(date.to_string())),
                            )
                            .await
                            .unwrap();
                    }
                }
                state.set_note_archived(space, archived, true).await.unwrap();
                let completion = Value::Date(today.to_string());
                state
                    .set_work_field(space, completed, "completed-on", Some(completion))
                    .await
                    .unwrap();
                let (query, sort) = view.query();
                let hits = state.search_shown(&[space], &query, sort, usize::MAX).unwrap();
                assert_eq!(hits.into_iter().map(|(_, hit)| hit.id).collect::<Vec<_>>(), [active]);
            }
            state.finish().await;
        });
    }

    #[test]
    fn workspace_keeps_backlinks_below_the_editor_and_opens_both_sidebars() {
        init_gtk();
        adw::StyleManager::default().set_color_scheme(adw::ColorScheme::ForceDark);
        let runtime = crate::app::test_runtime();
        let root = tempfile::tempdir().unwrap();
        let state = runtime.block_on(State::for_test(Dirs::under(root.path()))).unwrap();
        let (space, note) = runtime.block_on(async {
            let space = state.create_space("Home").await.unwrap();
            let dimensions = state.create_note(space, "# Bench dimensions").await.unwrap();
            let reference = format!("Use the measurements in [[{dimensions}|Bench dimensions]].");
            let text = format!(
                concat!(
                    "# Workshop lighting\n\n",
                    "The bench needs one even strip of light across the full work surface. ",
                    "Try a diffused fixture and check for shadows at the vise before mounting.\n\n",
                    "{}\n\n## Before drilling\n\n",
                    "- Mark the centerline above the bench.\n",
                    "- Test the fixture against the wall at night.\n",
                ),
                reference
            );
            let note = state.create_note(space, &text).await.unwrap();
            let first = format!("# Bench references\n\nSee [[{note}]] and [[{dimensions}]].");
            state.create_note(space, &first).await.unwrap();
            let second =
                format!("# Winter workshop checklist\n\nSee [[{note}|the lighting plan]].");
            state.create_note(space, &second).await.unwrap();
            (space, note)
        });
        let app = adw::Application::builder().flags(gio::ApplicationFlags::NON_UNIQUE).build();
        app.register(None::<&gio::Cancellable>).unwrap();
        let window = Window::new(&app, state.clone());
        let inner = window.inner();
        inner.window.set_default_size(1010, 704);
        present(inner.window.upcast_ref());
        window.open_note(space, note);
        until(|| inner.backlinks_panel.is_mapped() && inner.backlinks_label.text().ends_with('2'));
        present(inner.window.upcast_ref());
        let column = inner.widget.parent().unwrap();
        assert_eq!(inner.backlinks_panel.parent(), Some(column.clone()));
        assert!(
            inner.backlinks_panel.compute_bounds(&column).unwrap().y()
                >= inner.widget.compute_bounds(&column).unwrap().bottom_left().y()
        );
        assert!(!inner.backlinks_panel.is_expanded());

        inner.backlinks_panel.set_expanded(true);
        until(|| inner.backlinks_list.is_mapped());
        for (index, expected) in
            ["See Workshop lighting and Bench dimensions.", "See the lighting plan."]
                .into_iter()
                .enumerate()
        {
            let row = inner
                .backlinks_list
                .row_at_index(i32::try_from(index).unwrap())
                .and_downcast::<adw::ActionRow>()
                .unwrap();
            assert_eq!(row.subtitle().as_deref(), Some(expected));
        }

        window.open_search(true);
        window.close_search_popup();
        let sidebar = inner.sidebar_split.widget.start_child().unwrap();
        assert!(inner.workspace.results_header.is_ancestor(&sidebar));
        assert_eq!(inner.panes.end_child().as_ref(), Some(inner.chat.widget().upcast_ref()));
        until(|| sidebar.width() > 0 && inner.workspace.results_header.is_mapped());
        let sidebar = sidebar.compute_bounds(&inner.panes).unwrap();
        let editor = inner.stack.compute_bounds(&inner.panes).unwrap();
        assert!(sidebar.bottom_right().x() <= editor.x());
        window.toggle_agent();
        until(|| inner.chat.widget().is_mapped() && inner.workspace.results_header.is_mapped());
        present(inner.window.upcast_ref());
        let editor = inner.stack.compute_bounds(&inner.panes).unwrap();
        let agent = inner.chat.widget().compute_bounds(&inner.panes).unwrap();
        assert!(agent.x() >= editor.x() + editor.width() - 1.0, "{editor:?} {agent:?}");
        inner.sidebar_split.set_show_sidebar(false);
        until(|| inner.chat.widget().is_mapped() && !inner.workspace.results_header.is_mapped());
        window.open_search(true);
        window.close_search_popup();
        until(|| inner.chat.widget().is_mapped() && inner.workspace.results_header.is_mapped());
        window.toggle_agent();
        until(|| !inner.chat.widget().is_mapped() && inner.workspace.results_header.is_mapped());

        WidgetExt::activate_action(
            &inner.window,
            "workspace.scope",
            Some(&space.to_string().to_variant()),
        )
        .unwrap();
        assert_eq!(window.current_space_id(), Some(space));
        assert_eq!(window.search_definition().scope, Some(space));

        window.close_editor();
        runtime.block_on(state.finish());
        inner.window.destroy();
    }

    #[test]
    fn task_views_keep_their_width_and_restore_back_and_forward_history() {
        init_gtk();
        let runtime = crate::app::test_runtime();
        let root = tempfile::tempdir().unwrap();
        let state = runtime.block_on(State::for_test(Dirs::under(root.path()))).unwrap();
        let (space, note, project) = runtime.block_on(async {
            let space = state.spaces().await[0].0;
            let note = state.create_note(space, "Writing").await.unwrap();
            let project = state.create_work(space, "project", "A project", None).await.unwrap();
            (space, note, project)
        });
        let app = adw::Application::builder().flags(gio::ApplicationFlags::NON_UNIQUE).build();
        app.register(None::<&gio::Cancellable>).unwrap();
        let window = Window::new(&app, state.clone());
        let inner = window.inner();
        inner.window.set_default_size(1400, 760);
        present(inner.window.upcast_ref());
        window.open_note(space, note);
        until(|| inner.widget.text().as_deref() == Some("Writing"));

        let workspace = &inner.workspace;
        let check = |view: TaskView| {
            assert!(workspace.showing_tasks.get());
            assert_eq!(workspace.task_view_action.state().unwrap().str(), Some(view.label()));
            assert_eq!(workspace.overview_title.text(), view.label());
        };
        for view in TaskView::ALL {
            WidgetExt::activate_action(
                &inner.window,
                "workspace.task-view",
                Some(&view.label().to_variant()),
            )
            .unwrap();
            check(view);
        }
        until(|| workspace.overview_rows.borrow().as_slice() == [(space, project)]);
        until(|| workspace.overview_list.width() == inner.window.width() * 3 / 5);
        inner.window.set_default_size(1560, 760);
        until(|| {
            inner.window.width() >= 1560
                && workspace.overview_list.width() == inner.window.width() * 3 / 5
        });

        for view in [TaskView::Anytime, TaskView::Upcoming, TaskView::Today] {
            window.go(true);
            check(view);
        }
        window.go(true);
        until(|| {
            !workspace.showing_tasks.get() && inner.widget.text().as_deref() == Some("Writing")
        });
        for view in TaskView::ALL {
            window.go(false);
            check(view);
        }

        until(|| workspace.overview_rows.borrow().as_slice() == [(space, project)]);
        let row = workspace.overview_list.row_at_index(0).unwrap();
        workspace.overview_list.emit_by_name::<()>("row-activated", &[&row]);
        until(|| inner.widget.text().as_deref() == Some("A project"));
        window.go(true);
        check(TaskView::Projects);
        window.go(false);
        until(|| inner.widget.text().as_deref() == Some("A project"));
        window.close_editor();
        runtime.block_on(state.finish());
        inner.window.destroy();
    }

    #[test]
    fn today_opens_nested_and_standalone_tasks_below_their_rows() {
        init_gtk();
        let runtime = crate::app::test_runtime();
        let root = tempfile::tempdir().unwrap();
        let state = runtime.block_on(State::for_test(Dirs::under(root.path()))).unwrap();
        let (home, nested, other, standalone, ordinary) = runtime.block_on(async {
            let home = state.spaces().await[0].0;
            let other = state.create_space("Other").await.unwrap();
            let ordinary = state.create_note(home, "Writing").await.unwrap();
            let project = state.create_work(home, "project", "Workshop", None).await.unwrap();
            let child = state.create_work(home, "project", "Bench", Some(project)).await.unwrap();
            let nested = state.create_work(home, "task", "Mount light", Some(child)).await.unwrap();
            let standalone = state.create_work(other, "task", "Return book", None).await.unwrap();
            state.create_work(other, "task", "Unscheduled", None).await.unwrap();
            for (space, note) in [(home, project), (other, standalone)] {
                state
                    .set_work_field(
                        space,
                        note,
                        "scheduled-on",
                        Some(Value::Date(zib_core::work::today())),
                    )
                    .await
                    .unwrap();
            }
            (home, nested, other, standalone, ordinary)
        });
        let app = adw::Application::builder().flags(gtk::gio::ApplicationFlags::NON_UNIQUE).build();
        app.register(None::<&gtk::gio::Cancellable>).unwrap();
        let window = Window::new(&app, state.clone());
        let inner = window.inner();
        present(inner.window.upcast_ref());
        window.open_note(home, ordinary);
        until(|| inner.widget.text().as_deref() == Some("Writing"));
        let workspace = &inner.workspace;
        workspace.tasks.emit_clicked();
        let expected = [(home, nested), (other, standalone)];
        until(|| {
            let rows = workspace.overview_rows.borrow();
            rows.len() == expected.len() && expected.iter().all(|item| rows.contains(item))
        });
        WidgetExt::activate_action(
            &inner.window,
            "workspace.scope",
            Some(&home.to_string().to_variant()),
        )
        .unwrap();
        until(|| workspace.overview_rows.borrow().as_slice() == [(home, nested)]);
        WidgetExt::activate_action(&inner.window, "workspace.scope", Some(&"".to_variant()))
            .unwrap();
        until(|| workspace.overview_rows.borrow().len() == expected.len());
        for (space, task) in expected {
            workspace.tasks.emit_clicked();
            until(|| workspace.overview_rows.borrow().contains(&(space, task)));
            let index = workspace
                .overview_rows
                .borrow()
                .iter()
                .position(|item| *item == (space, task))
                .unwrap();
            let row = workspace.overview_list.row_at_index(i32::try_from(index).unwrap()).unwrap();
            workspace.overview_list.emit_by_name::<()>("row-activated", &[&row]);
            let drawer = &inner.work.drawer;
            let expected = if task == nested { "Mount light" } else { "Return book" };
            until(|| {
                drawer.revealer.is_child_revealed()
                    && drawer.editor.text().as_deref() == Some(expected)
            });
            assert!(drawer.revealer.is_ancestor(&workspace.overview_list));
            assert_eq!(inner.stack.visible_child_name().as_deref(), Some("tasks"));
            assert_eq!(inner.editor.borrow().as_ref().unwrap().note, ordinary);
        }
        workspace.notes.emit_clicked();
        until(|| inner.widget.text().as_deref() == Some("Writing"));
        window.close_editor();
        runtime.block_on(state.finish());
        inner.window.destroy();
    }
}
