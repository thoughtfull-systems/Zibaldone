//! The main window: the spaces that show, one list of their notes, search, and the note editor.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, HashMap};
use std::fmt::Write as _;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use adw::prelude::*;
use gtk::{gdk, gio, glib, graphene};
use zib_core::body;
use zib_core::clipboard::Fragment;
use zib_core::editing::{Drawing, LinkTarget};
use zib_core::editor::display::LinkTitle;
use zib_core::render::Kind;
use zib_core::schema::{self, Value};
use zib_core::search::{Hit, MATCH_END, MATCH_START, Sort};
use zib_core::sync::{LiveEvent, Selection, SyncState};
use zib_core::{Channel, Id};

use crate::app::core;
use crate::editor_widget::{EditorWidget, MARGIN_SIDES_PX, PasteTarget, SpellingAction};
use crate::state::State;
use crate::tables;

mod media;
mod pdf;
mod properties;
mod quick_search;
mod results;
mod search_completion;
mod search_pane;
mod search_sidebar;
mod tasks;
#[cfg(test)]
mod tests;
mod workspace;

use search_completion::SearchCompletion;
use search_pane::SearchPane;
use search_sidebar::SearchSidebar;
use workspace::{TaskView, Workspace};

const CHAT_DEFAULT_WIDTH: i32 = 320;
const CHAT_WIDTH_PAUSE: Duration = Duration::from_millis(500);
const EDITOR_SIDE_GUTTER: i32 = 30;

/// How long metadata and search updates wait after typing stops, or while editing live.
const REPORT_LIVE: Duration = Duration::from_millis(50);
const REPORT_PAUSE: Duration = Duration::from_secs(3);

/// The window, which the instance opens on `activate`.
#[derive(Clone)]
pub struct Window(Rc<Inner>);

#[derive(Clone, Copy, Eq, PartialEq)]
enum Location {
    Empty,
    Note(Id, Id),
    Tasks(TaskView),
}

pub struct Inner {
    chat: crate::chat::Chat,
    chat_width: Cell<Option<i32>>,
    chat_width_restored: Cell<bool>,
    chat_width_timer: RefCell<Option<glib::SourceId>>,
    panes: gtk::Paned,
    state: Arc<State>,
    window: adw::ApplicationWindow,
    toasts: adw::ToastOverlay,
    search_sidebar: SearchSidebar,
    sidebar_split: SearchPane,
    /// Each space, by pet name, with whether its notes are hidden.
    spaces: RefCell<Vec<(Id, String, bool)>>,
    /// The space the owner last put a note into.
    last_space: Cell<Option<Id>>,
    quick_search: gtk::Popover,
    search: gtk::TextView,
    search_completion: SearchCompletion,
    sort: Cell<Sort>,
    list: gtk::ListBox,
    results_scroll: gtk::ScrolledWindow,
    rows: RefCell<Vec<(Id, Id)>>,
    /// Counts reloads of the list, so only the latest one fills it.
    generation: Cell<u64>,
    /// Orders restoration, URI lookups, and direct note navigation.
    opening: Cell<u64>,
    /// Counts title lookups, so an older result cannot overwrite a newer title.
    label_generation: Cell<u64>,
    /// Counts metadata lookups, including those that read the note's archive state.
    metadata_generation: Cell<u64>,
    /// Counts drawing refreshes so typing waits for a short pause before rendering.
    drawing_generation: Cell<u64>,
    archive: gio::SimpleAction,
    stack: gtk::Stack,
    note_properties: RefCell<Option<adw::Dialog>>,
    /// The note's text above the notes that link to it, which show only when there are some.
    backlinks_label: gtk::Label,
    backlinks_panel: gtk::Expander,
    backlinks_list: gtk::ListBox,
    /// The space, identifier, and title of each note in the backlinks list, in its order.
    backlink_rows: RefCell<Vec<Backlink>>,
    /// Counts backlink lookups, so an older result cannot replace a newer list.
    backlinks_generation: Cell<u64>,
    /// Set while a lookup that also restores the open note's backlinks height is under way.
    backlinks_restoring: Cell<bool>,
    editor_scroll: gtk::ScrolledWindow,
    /// The earlier and later locations, with the closest location at the end of each list.
    back: RefCell<Vec<Location>>,
    forward: RefCell<Vec<Location>>,
    back_button: gtk::Button,
    forward_button: gtk::Button,
    media_image: gtk::Picture,
    media_notes_width: Cell<Option<i32>>,
    media_notes_write: Arc<tokio::sync::Mutex<()>>,
    media_pane: gtk::Stack,
    media_source: Cell<Option<media::Source>>,
    media_split: gtk::Paned,
    media_status: adw::StatusPage,
    media_toggle: gtk::Button,
    pdf: RefCell<Option<Rc<pdf::Reader>>>,
    pdf_highlight: Cell<Option<Id>>,
    pdf_position_saved: RefCell<Option<async_channel::Receiver<()>>>,
    status: gtk::MenuButton,
    status_icon: gtk::Image,
    editor: RefCell<Option<Editor>>,
    /// Whether the note that opens next takes the focus, as a new note does.
    focus_body: Cell<bool>,
    /// The note editor, backed directly by the space's Loro text.
    widget: EditorWidget,
    work: tasks::WorkPanel,
    workspace: Workspace,
    /// The metadata and search update after a pause in typing.
    body_timer: RefCell<Option<glib::SourceId>>,
}

/// The note open in the editor.
struct Editor {
    archive_source: Option<Id>,
    space: Id,
    note: Id,
    type_name: String,
    fields: Vec<(String, Value)>,
    titles: HashMap<Id, LinkTitle>,
    cursors: Option<tokio::sync::broadcast::Sender<(Id, Vec<Selection>)>>,
}

#[derive(PartialEq)]
struct Backlink {
    note: Id,
    preview: String,
    space: Id,
    title: String,
}

/// A link target that already exists, or a note to create before inserting its link.
#[derive(Clone)]
enum LinkPick {
    Create { space: Id, title: String },
    Note(PickerNote),
}

impl LinkPick {
    fn row(&self, names: &HashMap<Id, String>) -> adw::ActionRow {
        match self {
            Self::Create { space, title } => {
                picker_row(&format!("Create note “{title}”"), *space, names)
            }
            Self::Note(note) => note.row(names),
        }
    }
}

impl Window {
    // The window's widgets read best built in one place.
    #[allow(clippy::too_many_lines)]
    pub fn new(app: &adw::Application, state: Arc<State>) -> Self {
        let window = adw::ApplicationWindow::builder()
            .application(app)
            .title(state.channel.title())
            .default_width(1100)
            .default_height(760)
            .build();
        if state.channel == Channel::Development {
            window.add_css_class("devel");
        }
        window.add_css_class("zib-window");
        crate::style::follow_desktop_theme(&window);
        let workspace = Workspace::new();
        let new_note = workspace::icon_button("New note", "list-add-symbolic");
        new_note.add_css_class("suggested-action");
        let menu = gio::Menu::new();
        menu.append(Some("Edit space dictionary…"), Some("win.edit-space-dictionary"));
        menu.append(Some("New space…"), Some("win.new-space"));
        menu.append(Some("Rename space…"), Some("win.rename-space"));
        menu.append(Some("Share space…"), Some("win.share-space"));
        menu.append(Some("Move notes to space…"), Some("win.move-notes"));
        workspace.configure_spaces(&menu);
        let settings = gtk::Button::builder()
            .icon_name("emblem-system-symbolic")
            .tooltip_text("Settings")
            .action_name("win.settings")
            .build();
        let sort_menu = gio::Menu::new();
        sort_menu.append(Some("Due date"), Some("win.sort-notes::due"));
        sort_menu.append(Some("Last modified"), Some("win.sort-notes::modified"));
        sort_menu.append(Some("Recurrence date"), Some("win.sort-notes::recurrence"));
        sort_menu.append(Some("Relevance"), Some("win.sort-notes::relevance"));
        sort_menu.append(Some("Title"), Some("win.sort-notes::title"));
        let sort = gtk::MenuButton::builder()
            .icon_name("view-sort-ascending-symbolic")
            .menu_model(&sort_menu)
            .tooltip_text("Sort notes")
            .build();
        sort.update_property(&[gtk::accessible::Property::Label("Sort notes")]);
        let search = gtk::TextView::builder()
            .wrap_mode(gtk::WrapMode::WordChar)
            .monospace(true)
            .top_margin(4)
            .bottom_margin(4)
            .left_margin(6)
            .right_margin(6)
            .build();
        search.buffer().set_enable_undo(true);
        search.update_property(&[gtk::accessible::Property::Label("Search definition")]);
        let search_sidebar = SearchSidebar::new(&search, &sort);
        let list = gtk::ListBox::new();
        list.add_css_class("navigation-sidebar");
        let sidebar_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(8)
            .css_classes(["zib-search-sidebar", "zib-sidebar"])
            .build();
        sidebar_box.append(&workspace.results_header);
        let results_scroll = gtk::ScrolledWindow::builder().child(&list).vexpand(true).build();
        sidebar_box.append(&results_scroll);

        let content_header = adw::HeaderBar::new();
        content_header.add_css_class("zib-top-bar");
        content_header.set_title_widget(Some(&gtk::Box::new(gtk::Orientation::Horizontal, 0)));
        let sidebar_toggle = gtk::ToggleButton::builder()
            .icon_name("sidebar-show-symbolic")
            .tooltip_text("Show or hide search results")
            .css_classes(["flat"])
            .build();
        sidebar_toggle.update_property(&[gtk::accessible::Property::Label("Search results")]);
        let quick_search = gtk::Popover::builder().position(gtk::PositionType::Bottom).build();
        let popup = quick_search.downgrade();
        workspace.search_button.connect_unrealize(move |_| {
            if let Some(popup) = popup.upgrade()
                && popup.parent().is_some()
            {
                popup.unparent();
            }
        });
        let chat_toggle = workspace::icon_button("Agent", "starred-symbolic");
        chat_toggle.add_css_class("flat");
        chat_toggle.set_tooltip_text(Some("Show or hide Agent (Ctrl+Tab)"));
        let media_toggle = gtk::Button::with_label("Show notes");
        media_toggle.set_visible(false);
        let back_button = gtk::Button::from_icon_name("go-previous-symbolic");
        back_button.set_tooltip_text(Some("Back"));
        let forward_button = gtk::Button::from_icon_name("go-next-symbolic");
        forward_button.set_tooltip_text(Some("Forward"));
        let archive = gio::SimpleAction::new("archive-note", None);
        archive.set_enabled(false);
        let status_icon = gtk::Image::from_icon_name("view-refresh-symbolic");
        let status_label = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        status_label.append(&status_icon);
        status_label.append(&gtk::Label::new(Some("Sync")));
        let sync_details = crate::status::popover(state.clone());
        let sync_settings =
            gtk::Button::builder().label("Sync settings…").action_name("win.sync-settings").build();
        let sync_panel = gtk::Box::new(gtk::Orientation::Vertical, 6);
        let child = sync_details.child().expect("sync details contain a list");
        sync_details.set_child(None::<&gtk::Widget>);
        sync_panel.append(&child);
        sync_panel.append(&sync_settings);
        sync_details.set_child(Some(&sync_panel));
        sync_settings.connect_clicked(glib::clone!(
            #[weak]
            sync_details,
            move |_| sync_details.popdown()
        ));
        let status = gtk::MenuButton::builder().child(&status_label).popover(&sync_details).build();
        status.add_css_class("flat");
        status.add_css_class("zib-sync");
        for button in [&back_button, &forward_button, &settings] {
            button.add_css_class("flat");
        }
        content_header.pack_start(&back_button);
        content_header.pack_start(&forward_button);
        content_header.pack_start(&workspace.space_button);
        content_header.pack_end(&settings);
        content_header.pack_end(&workspace.create_work);
        content_header.pack_end(&new_note);
        content_header.pack_end(&workspace.search_button);
        workspace.views.prepend(&sidebar_toggle);
        workspace.views.append(&media_toggle);
        workspace.footer.prepend(&status);
        workspace.footer.append(&chat_toggle);

        let widget = EditorWidget::default();
        widget.add_css_class("zib-note-editor");
        let work = tasks::WorkPanel::new();
        let backlinks_list = gtk::ListBox::new();
        backlinks_list.add_css_class("zib-backlink-list");
        backlinks_list.set_selection_mode(gtk::SelectionMode::None);
        let backlinks_label = gtk::Label::new(None);
        let linked = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        linked.append(&gtk::Image::from_icon_name("insert-link-symbolic"));
        linked.append(&backlinks_label);
        let backlinks_panel = gtk::Expander::builder()
            .label_widget(&linked)
            .child(&backlinks_list)
            .css_classes(["zib-backlinks"])
            .visible(false)
            .build();
        let editor_column = gtk::Box::new(gtk::Orientation::Vertical, 8);
        editor_column.add_css_class("zib-note-column");
        editor_column.set_margin_start(EDITOR_SIDE_GUTTER);
        editor_column.set_margin_end(EDITOR_SIDE_GUTTER);
        editor_column.append(&workspace.note_tools);
        widget.set_work_controls(&work.header, None, None);
        editor_column.append(&widget);
        editor_column.append(&work.filters);
        editor_column.append(&work.widget);
        editor_column.append(&backlinks_panel);
        let gutters = 2 * (EDITOR_SIDE_GUTTER + MARGIN_SIDES_PX);
        let size = column_size(window.default_width(), gutters);
        let editor_clamp = adw::Clamp::builder()
            .maximum_size(size)
            .tightening_threshold(size)
            .child(&editor_column)
            .build();
        let editor_scroll = gtk::ScrolledWindow::builder()
            .child(&editor_clamp)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .build();
        follow_column_width(&editor_clamp, &editor_scroll, gutters);
        if let Some(viewport) = editor_scroll.child().and_downcast::<gtk::Viewport>() {
            viewport.set_scroll_to_focus(false);
        }
        let empty = adw::StatusPage::builder()
            .icon_name("accessories-text-editor-symbolic")
            .title(state.channel.display_name())
            .description("Pick a note, or make a new one.")
            .build();
        let stack = gtk::Stack::new();
        stack.add_named(&empty, Some("empty"));
        stack.add_named(&workspace.overview, Some("tasks"));
        let media_image = gtk::Picture::builder()
            .can_shrink(true)
            .content_fit(gtk::ContentFit::Contain)
            .focusable(true)
            .build();
        let media_status = adw::StatusPage::new();
        let media_pane = gtk::Stack::new();
        media_pane.set_visible(false);
        media_pane.add_named(&media_image, Some("image"));
        media_pane.add_named(&media_status, Some("status"));
        let media_split = gtk::Paned::builder()
            .orientation(gtk::Orientation::Horizontal)
            .start_child(&media_pane)
            .end_child(&editor_scroll)
            .resize_end_child(false)
            .wide_handle(true)
            .build();
        stack.add_named(&media_split, Some("editor"));
        let content = adw::ToolbarView::new();
        content.set_content(Some(&stack));

        let chat = crate::chat::Chat::new(state.clone());
        let split = SearchPane::new(&sidebar_box, &content, &sidebar_toggle);
        let panes = gtk::Paned::builder()
            .orientation(gtk::Orientation::Horizontal)
            .start_child(&split.widget)
            .end_child(chat.widget())
            .resize_start_child(true)
            .resize_end_child(false)
            .shrink_start_child(false)
            .shrink_end_child(false)
            .wide_handle(true)
            .build();
        let toasts = adw::ToastOverlay::new();
        toasts.set_child(Some(&panes));
        let shell = adw::ToolbarView::new();
        shell.add_top_bar(&content_header);
        shell.add_top_bar(&workspace.views);
        shell.set_content(Some(&toasts));
        shell.add_bottom_bar(&workspace.footer);
        window.set_content(Some(&shell));

        let this = Self(Rc::new(Inner {
            chat,
            chat_width: Cell::new(None),
            chat_width_restored: Cell::new(false),
            chat_width_timer: RefCell::default(),
            panes,
            state,
            window,
            toasts,
            search_sidebar,
            sidebar_split: split,
            spaces: RefCell::default(),
            last_space: Cell::new(None),
            quick_search,
            search,
            search_completion: SearchCompletion::new(),
            sort: Cell::new(Sort::Relevance),
            list,
            results_scroll,
            rows: RefCell::default(),
            generation: Cell::new(0),
            opening: Cell::new(0),
            label_generation: Cell::new(0),
            metadata_generation: Cell::new(0),
            drawing_generation: Cell::new(0),
            archive,
            stack,
            note_properties: RefCell::default(),
            backlinks_label,
            backlinks_panel,
            backlinks_list,
            backlink_rows: RefCell::default(),
            backlinks_generation: Cell::new(0),
            backlinks_restoring: Cell::new(false),
            editor_scroll,
            back: RefCell::default(),
            forward: RefCell::default(),
            back_button,
            forward_button,
            media_image,
            media_notes_width: Cell::new(None),
            media_notes_write: Arc::default(),
            media_pane,
            media_source: Cell::new(None),
            media_split,
            media_status,
            media_toggle,
            pdf: RefCell::new(None),
            pdf_highlight: Cell::new(None),
            pdf_position_saved: RefCell::default(),
            status,
            status_icon,
            editor: RefCell::default(),
            focus_body: Cell::new(false),
            widget,
            work,
            workspace,
            body_timer: RefCell::default(),
        }));
        this.connect(&new_note);
        this.connect_workspace(&new_note);
        this.connect_quick_search();
        this.inner().search_completion.connect(&this);
        this.connect_search_sidebar();
        this.connect_search_pane();
        this.connect_chat_width();
        this.connect_work();
        let w = this.clone();
        this.inner().work.start_body.connect_clicked(move |_| w.inner().widget.start_work_body());
        this.inner().chat.connect(this.clone());
        let w = this.clone();
        chat_toggle.connect_clicked(move |_| w.toggle_agent());
        this.connect_files();
        let widget = &this.inner().widget;
        widget.set_clipboard_state(this.inner().state.clone());
        let w = this.clone();
        widget.connect_spelling_word(move |action, word| match action {
            SpellingAction::AddToSpace => w.spelling_dictionary(Some(word)),
            SpellingAction::IgnoreInNote => w.ignore_spelling_word(word),
        });
        let w = this.clone();
        widget.connect_edited(move || w.body_edited());
        let w = this.clone();
        widget.connect_selection_changed(move || w.cursor_moved());
        let w = this.clone();
        widget.connect_open_link(move |target| w.open_link(target));
        this.connect_link_picker(widget);
        let w = this.clone();
        widget.connect_paste_image(move |clipboard, target| {
            w.paste_image(clipboard, target);
        });
        let w = this.clone();
        widget.connect_paste_fragment(move |fragment, target| {
            let Some(space) = w.inner().editor.borrow().as_ref().map(|e| e.space) else {
                return;
            };
            w.paste_fragment(w.inner().widget.clone(), Some(space), fragment, target);
        });
        this.update_history();
        this.reload_spaces();
        this.watch_status();
        this.resend_cursor();
        this
    }

    fn inner(&self) -> &Inner {
        &self.0
    }

    pub fn present(&self) {
        self.inner().window.present();
    }

    fn begin_open(&self) -> u64 {
        self.cancel_work_title_open();
        let next = self.inner().opening.get().wrapping_add(1);
        self.inner().opening.set(next);
        next
    }

    /// Restores only an available note, and yields to any explicit navigation started meanwhile.
    pub fn restore_last_note(&self) {
        if self.inner().editor.borrow().is_some() {
            return;
        }
        let opening = self.begin_open();
        let w = self.clone();
        let state = self.inner().state.clone();
        glib::spawn_future_local(async move {
            let last = core(async move { state.last_note().await }).await;
            if w.inner().opening.get() == opening
                && let Some((space, note)) = last
            {
                w.open_note(space, note);
            }
        });
    }

    /// Restores the Agent pane's width after showing it and saves divider changes.
    fn connect_chat_width(&self) {
        let chat = self.inner().chat.widget();
        let w = self.clone();
        chat.connect_visible_notify(move |chat| {
            w.inner().chat_width_restored.set(false);
            if chat.is_visible() {
                w.restore_chat_width();
            }
        });
        let w = self.clone();
        self.inner().panes.connect_position_notify(move |_| {
            if !w.inner().chat_width_restored.get() {
                return;
            }
            if let Some(timer) = w.inner().chat_width_timer.take() {
                timer.remove();
            }
            let saving = w.clone();
            let timer = glib::timeout_add_local_once(CHAT_WIDTH_PAUSE, move || {
                saving.inner().chat_width_timer.take();
                saving.save_chat_width();
            });
            *w.inner().chat_width_timer.borrow_mut() = Some(timer);
        });
        let w = self.clone();
        let state = self.inner().state.clone();
        glib::spawn_future_local(async move {
            let width = core(async move { state.chat_width().await }).await;
            w.inner().chat_width.set(width.and_then(|width| i32::try_from(width).ok()));
            if w.inner().chat.widget().is_visible() {
                w.inner().chat_width_restored.set(false);
                w.restore_chat_width();
            }
        });
    }

    /// Moves the divider once the shown chat has a width, so the chat takes its saved width.
    fn restore_chat_width(&self) {
        let w = self.clone();
        self.inner().chat.widget().add_tick_callback(move |chat, _| {
            if !chat.is_visible() || w.inner().chat_width_restored.get() {
                return glib::ControlFlow::Break;
            }
            let actual = chat.width();
            if actual == 0 {
                return glib::ControlFlow::Continue;
            }
            let panes = &w.inner().panes;
            let width = w.inner().chat_width.get().unwrap_or(CHAT_DEFAULT_WIDTH);
            panes.set_position(panes.position() + actual - width);
            w.inner().chat_width_restored.set(true);
            glib::ControlFlow::Break
        });
    }

    fn save_chat_width(&self) {
        let chat = self.inner().chat.widget();
        let width = chat.width();
        if !chat.is_visible() || width == 0 || self.inner().chat_width.get() == Some(width) {
            return;
        }
        self.inner().chat_width.set(Some(width));
        let state = self.inner().state.clone();
        let Ok(width) = u32::try_from(width) else { return };
        glib::spawn_future_local(async move {
            let _ = core(async move { state.set_chat_width(width).await }).await;
        });
    }

    pub fn toast(&self, text: &str) {
        self.inner().toasts.add_toast(adw::Toast::new(text));
    }

    fn connect(&self, new_note: &gtk::Button) {
        let w = self.clone();
        self.inner().list.connect_row_activated(move |_, row| {
            let picked = w
                .inner()
                .rows
                .borrow()
                .get(usize::try_from(row.index()).unwrap_or(usize::MAX))
                .copied();
            if let Some((space, note)) = picked {
                w.open_search_result(space, note);
            }
        });
        let w = self.clone();
        new_note.connect_clicked(move |_| {
            if let Some(space) = w.current_space_id() {
                w.new_note(space);
            } else {
                w.toast("Make a space first");
            }
        });
        let w = self.clone();
        self.inner().archive.connect_activate(move |action, _| {
            if let Some(editor) = w.inner().editor.borrow().as_ref() {
                action.set_enabled(false);
                let target = editor.archive_source.unwrap_or(editor.note);
                w.set_note_archived_at(editor.space, target, editor.archive_source.is_none());
            }
        });
        let w = self.clone();
        self.inner().media_toggle.connect_clicked(move |_| w.toggle_media_notes());
        let w = self.clone();
        self.inner().back_button.connect_clicked(move |_| w.go(true));
        let w = self.clone();
        self.inner().forward_button.connect_clicked(move |_| w.go(false));
        let w = self.clone();
        self.inner().backlinks_list.connect_row_activated(move |_, row| {
            let picked = w
                .inner()
                .backlink_rows
                .borrow()
                .get(usize::try_from(row.index()).unwrap_or(usize::MAX))
                .map(|link| (link.space, link.note));
            if let Some((space, note)) = picked {
                w.open_note(space, note);
            }
        });
        let w = self.clone();
        self.inner().window.connect_close_request(move |window| {
            w.save_search_pane();
            w.save_chat_width();
            w.close_editor();
            window.set_visible(false);
            glib::Propagation::Stop
        });
        let actions = gio::SimpleActionGroup::new();
        actions.add_action(&self.inner().archive);
        for (name, handler) in [
            ("copy-note-link", Self::copy_note_link as fn(&Self)),
            ("delete-note", Self::delete_note),
            ("edit-space-dictionary", |w: &Self| w.spelling_dictionary(None)),
            ("import-files", Self::pick_files),
            ("move-note", Self::move_note),
            ("move-notes", |w: &Self| crate::sharing::move_all(w, w.inner().state.clone())),
            ("new-project", |w: &Self| w.new_work(zib_core::schema::PROJECT)),
            ("new-space", Self::new_space),
            ("new-task", |w: &Self| w.new_work(zib_core::schema::TASK)),
            ("note-properties", Self::open_note_properties),
            ("open-file", Self::open_file),
            ("print", |w: &Self| w.print(false)),
            ("print-linked", |w: &Self| w.print(true)),
            ("rename-space", Self::rename_space),
            ("settings", |w: &Self| crate::settings::show(w, w.inner().state.clone())),
            ("share-space", |w: &Self| crate::sharing::share(w, w.inner().state.clone())),
            ("sync-settings", |w: &Self| {
                crate::settings::show_page(w, w.inner().state.clone(), "synchronization");
            }),
            ("toggle-search", Self::toggle_search),
        ] {
            let action = gio::SimpleAction::new(name, None);
            let w = self.clone();
            action.connect_activate(move |_, _| handler(&w));
            actions.add_action(&action);
        }
        self.connect_sort(&actions);
        self.inner().window.insert_action_group("win", Some(&actions));
        self.connect_navigation();
    }

    fn connect_sort(&self, actions: &gio::SimpleActionGroup) {
        let sort = gio::SimpleAction::new_stateful(
            "sort-notes",
            Some(glib::VariantTy::STRING),
            &"relevance".to_variant(),
        );
        let w = self.clone();
        sort.connect_change_state(move |action, value| {
            let Some(value) = value else { return };
            let order = match value.str() {
                Some("due") => Sort::Due,
                Some("modified") => Sort::Modified,
                Some("recurrence") => Sort::Recurrence,
                Some("relevance") => Sort::Relevance,
                Some("title") => Sort::Title,
                _ => return,
            };
            action.set_state(value);
            w.inner().sort.set(order);
            w.search_edited();
        });
        actions.add_action(&sort);
    }

    /// Handles navigation shortcuts before the focused widget processes them.
    fn connect_navigation(&self) {
        let keys = gtk::EventControllerKey::builder()
            .propagation_phase(gtk::PropagationPhase::Capture)
            .build();
        let w = self.clone();
        keys.connect_key_pressed(move |_, key, _, modifiers| {
            let modifiers = modifiers & gtk::accelerator_get_default_mod_mask();
            if modifiers == gdk::ModifierType::CONTROL_MASK
                && matches!(key, gdk::Key::o | gdk::Key::O)
            {
                let followed = gtk::prelude::RootExt::focus(&w.inner().window)
                    .and_downcast::<EditorWidget>()
                    .is_some_and(|editor| editor.follow_link_at_caret());
                if !followed {
                    w.open_quick_search();
                }
                return glib::Propagation::Stop;
            }
            if modifiers == gdk::ModifierType::CONTROL_MASK
                && matches!(key, gdk::Key::k | gdk::Key::K)
            {
                w.open_search(true);
                return glib::Propagation::Stop;
            }
            // Ctrl+Tab shows the chat and moves into it, or hides it and returns to the note.
            if modifiers == gdk::ModifierType::CONTROL_MASK && key == gdk::Key::Tab {
                if w.inner().chat.has_focus() {
                    w.inner().chat.hide();
                    w.inner().widget.grab_focus();
                } else {
                    w.inner().chat.focus();
                }
                return glib::Propagation::Stop;
            }
            if modifiers != gdk::ModifierType::ALT_MASK {
                return glib::Propagation::Proceed;
            }
            match key {
                gdk::Key::Left | gdk::Key::KP_Left => w.go(true),
                gdk::Key::Right | gdk::Key::KP_Right => w.go(false),
                _ => return glib::Propagation::Proceed,
            }
            glib::Propagation::Stop
        });
        self.inner().window.add_controller(keys);
        // A mouse's back and forward buttons.
        let buttons = gtk::GestureClick::builder()
            .button(0)
            .propagation_phase(gtk::PropagationPhase::Capture)
            .build();
        let w = self.clone();
        buttons.connect_pressed(move |gesture, _, _, _| match gesture.current_button() {
            8 => w.go(true),
            9 => w.go(false),
            _ => {}
        });
        self.inner().window.add_controller(buttons);
    }

    fn location(&self) -> Location {
        let inner = self.inner();
        if inner.workspace.showing_tasks.get() {
            Location::Tasks(inner.workspace.task_view.get())
        } else {
            inner
                .editor
                .borrow()
                .as_ref()
                .map_or(Location::Empty, |editor| Location::Note(editor.space, editor.note))
        }
    }

    fn record_navigation(&self, next: Location) {
        let current = self.location();
        let inner = self.inner();
        let mut back = inner.back.borrow_mut();
        if current == next
            || (current == Location::Empty
                && matches!(next, Location::Note(..))
                && back.is_empty()
                && inner.forward.borrow().is_empty())
        {
            return;
        }
        back.push(current);
        if back.len() > 100 {
            back.remove(0);
        }
        inner.forward.borrow_mut().clear();
    }

    fn visit(&self, next: Location) {
        self.record_navigation(next);
        self.show_location(next);
    }

    fn show_location(&self, next: Location) {
        let inner = self.inner();
        match next {
            Location::Empty => {
                inner.workspace.showing_tasks.set(false);
                self.close_editor();
                self.show_mode();
            }
            Location::Note(space, note) => {
                let already_open = inner
                    .editor
                    .borrow()
                    .as_ref()
                    .is_some_and(|editor| (editor.space, editor.note) == (space, note));
                if already_open {
                    self.begin_open();
                    if inner.workspace.showing_tasks.replace(false) {
                        self.close_task_drawer();
                    }
                    self.show_mode();
                } else {
                    self.load_note(space, note);
                }
            }
            Location::Tasks(view) => self.show_task_overview(view),
        }
        self.update_history();
    }

    fn go(&self, back: bool) {
        let inner = self.inner();
        let (from, to) =
            if back { (&inner.back, &inner.forward) } else { (&inner.forward, &inner.back) };
        let Some(next) = from.borrow_mut().pop() else { return };
        to.borrow_mut().push(self.location());
        self.show_location(next);
    }

    fn update_history(&self) {
        let inner = self.inner();
        inner.back_button.set_sensitive(!inner.back.borrow().is_empty());
        inner.forward_button.set_sensitive(!inner.forward.borrow().is_empty());
    }

    /// The space that new notes and files go into: the one the owner last used, if it shows, or
    /// else the open note's, or else the first that shows.
    pub fn current_space_id(&self) -> Option<Id> {
        let spaces = self.inner().spaces.borrow();
        let shows = |id: &Id| spaces.iter().any(|(s, _, hidden)| s == id && !hidden);
        let open = self.inner().editor.borrow().as_ref().map(|e| e.space);
        self.inner()
            .workspace
            .scope()
            .filter(shows)
            .or_else(|| self.inner().last_space.get().filter(shows))
            .or(open.filter(shows))
            .or_else(|| spaces.iter().find(|(_, _, hidden)| !hidden).map(|(id, _, _)| *id))
            .or_else(|| spaces.first().map(|(id, _, _)| *id))
    }

    /// The spaces whose notes show, with their pet names.
    fn shown_spaces(&self) -> Vec<(Id, String)> {
        let spaces = self.inner().spaces.borrow();
        spaces.iter().filter(|(_, _, hidden)| !hidden).map(|(id, n, _)| (*id, n.clone())).collect()
    }

    /// Refreshes the available spaces, saved searches, and results.
    fn reload_spaces(&self) {
        let w = self.clone();
        let state = self.inner().state.clone();
        glib::spawn_future_local(async move {
            let (spaces, last) =
                core(async move { (state.space_list().await, state.last_space().await) }).await;
            *w.inner().spaces.borrow_mut() = spaces;
            w.inner().last_space.set(last);
            w.reload_space_picker();
            w.reload_saved_searches();
            w.refresh_search_completion();
            w.reload_notes();
        });
    }

    fn search_error(&self, error: &zib_core::Error) {
        self.search_validated(false);
        self.inner().rows.borrow_mut().clear();
        self.inner().list.remove_all();
        let row = adw::ActionRow::builder()
            .title("Couldn't search")
            .subtitle(escape(&error.to_string()))
            .selectable(false)
            .build();
        self.inner().list.append(&row);
    }

    /// Something in a space changed through sync or a derivation.
    pub fn space_changed(&self, space: Id) {
        if let Some(reader) = self.inner().pdf.borrow().as_ref().filter(|r| r.source.space == space)
        {
            reader.refresh_highlights();
        }
        self.inner().chat.refresh_resources(self);
        self.refresh_task_drawer_body(space);
        if !self.inner().spaces.borrow().iter().any(|(id, _, _)| *id == space) {
            self.reload_spaces();
            return;
        }
        self.reload_saved_searches();
        self.refresh_search_completion();
        self.reload_notes();
        self.refresh_link_titles();
        self.refresh_images(true);
        // Notes in any space can link to the open note.
        self.refresh_backlinks(false);
        let open = self.inner().editor.borrow().as_ref().map(|e| (e.space, e.note));
        if open.is_some_and(|(s, _)| s == space) {
            self.refresh_open();
            self.refresh_note_metadata();
            self.refresh_work();
        }
    }

    /// Opens a `zib:note/` URI.
    pub fn open_uri(&self, uri: &str) {
        let Some(rest) = uri.get(9..).filter(|_| uri.to_ascii_lowercase().starts_with("zib:note/"))
        else {
            self.toast(&format!("Zib can't open {uri}"));
            return;
        };
        let (id, fragment) = rest.split_once('#').unwrap_or((rest, ""));
        let highlight = zib_core::pdf::highlight_fragment(fragment);
        let Ok(note) = Id::parse(id) else {
            self.toast("That link doesn't name a note");
            return;
        };
        let w = self.clone();
        let state = self.inner().state.clone();
        let opening = self.begin_open();
        glib::spawn_future_local(async move {
            let space = core(async move { state.find_note(note).await }).await;
            if w.inner().opening.get() != opening {
                return;
            }
            match space {
                Some(space) => w.open_note_at_highlight(space, note, highlight),
                None => w.toast("This machine doesn't hold that note"),
            }
        });
    }

    fn new_note(&self, space: Id) {
        self.use_space(space);
        let w = self.clone();
        let state = self.inner().state.clone();
        glib::spawn_future_local(async move {
            if let Ok(note) = core(async move { state.create_note(space, "").await }).await {
                w.reload_notes();
                w.inner().focus_body.set(true);
                w.open_note(space, note);
            }
        });
    }

    fn delete_note(&self) {
        let Some((space, note)) = self.inner().editor.borrow().as_ref().map(|e| (e.space, e.note))
        else {
            return;
        };
        self.delete_note_at(space, note);
    }

    fn set_note_archived_at(&self, space: Id, note: Id, archived: bool) {
        let w = self.clone();
        let state = self.inner().state.clone();
        glib::spawn_future_local(async move {
            if let Err(error) =
                core(async move { state.set_note_archived(space, note, archived).await }).await
            {
                let action = if archived { "archive" } else { "restore" };
                w.toast(&format!("Couldn't {action} the note: {error}"));
                w.inner().archive.set_enabled(true);
            }
            w.reload_notes();
            w.refresh_note_metadata();
            w.refresh_work();
        });
    }

    fn delete_note_at(&self, space: Id, note: Id) {
        let w = self.clone();
        let state = self.inner().state.clone();
        glib::spawn_future_local(async move {
            let reading = state.clone();
            let item = match core(async move { reading.note(space, note).await }).await {
                Ok(item) => item,
                Err(error) => {
                    w.toast(&format!("Couldn't delete note: {error}"));
                    return;
                }
            };
            if item.is_task_occurrence() {
                w.toast("Skip the occurrence to remove it from open work");
                return;
            }
            let (heading, body) = match item.type_name.as_str() {
                "project" => (
                    "Delete this project?",
                    "This also deletes all subprojects and tasks, including completed tasks. \
                      Links keep each item's last title.",
                ),
                "task" => (
                    "Delete this task?",
                    "This also deletes all subtasks, including completed tasks. \
                      Links keep each item's last title.",
                ),
                _ => ("Delete this note?", "Links to it will show its last title."),
            };
            let dialog = adw::AlertDialog::new(Some(heading), Some(body));
            dialog.add_responses(&[("cancel", "Cancel"), ("delete", "Delete")]);
            dialog.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
            if dialog.choose_future(Some(&w.inner().window)).await != "delete" {
                return;
            }
            match core(async move { state.delete_note(space, note).await }).await {
                Ok(deleted) => w.forget_deleted_notes(space, &deleted),
                Err(error) => w.toast(&format!("Couldn't delete note: {error}")),
            }
        });
    }

    /// Opens a note in the editor, and adds the open one to the history.
    fn open_note_direct(&self, space: Id, note: Id) {
        self.open_note_direct_at_highlight(space, note, None);
    }

    fn open_note_direct_at_highlight(&self, space: Id, note: Id, highlight: Option<Id>) {
        self.record_navigation(Location::Note(space, note));
        self.update_history();
        self.load_note_at_highlight(space, note, highlight);
    }

    /// Opens the shared body and starts live sessions. A newer load discards earlier results.
    fn load_note(&self, space: Id, note: Id) {
        self.load_note_at_highlight(space, note, None);
    }

    fn load_note_at_highlight(&self, space: Id, note: Id, highlight: Option<Id>) {
        self.inner().workspace.showing_tasks.set(false);
        self.close_editor();
        let session = self.inner().widget.session();
        let w = self.clone();
        let state = self.inner().state.clone();
        glib::spawn_future_local(async move {
            // An immediate reopen must read the preference after the last toggle saves it.
            w.finish_media_notes().await;
            let loaded = core({
                let state = state.clone();
                async move {
                    let (loaded, fields, archive_source) =
                        state.note_with_fields(space, note).await?;
                    let body = state.open_body(space, note).await?;
                    let targets: Vec<Id> =
                        body::editor_link_targets(&loaded.body).into_iter().collect();
                    let titles = state.link_titles(&targets).await;
                    let media = media::Source::for_note(&state, space, &loaded).await;
                    Ok::<_, zib_core::Error>((loaded, body, titles, fields, archive_source, media))
                }
            })
            .await;
            if w.inner().widget.session() != session {
                return;
            }
            let (loaded, body, titles, fields, archive_source, media) = match loaded {
                Ok(loaded) => loaded,
                Err(error) => {
                    w.toast(&format!("Couldn't open the note: {error}"));
                    return;
                }
            };
            *w.inner().editor.borrow_mut() = Some(Editor {
                archive_source,
                space,
                note,
                type_name: loaded.type_name.clone(),
                fields: Vec::new(),
                titles: titles.clone(),
                cursors: None,
            });
            if !zib_core::work::is_work(&loaded.type_name) {
                w.inner().workspace.last_note.set(Some((space, note)));
            }
            let widget = &w.inner().widget;
            widget.set_note_kind(&loaded.type_name);
            widget.set_editor(Some(zib_core::editor::Editor::new(body)));
            w.inner().editor_scroll.vadjustment().set_value(0.0);
            widget.set_titles(titles);
            w.show_archive_state(archive_source);
            w.update_note_properties(fields);
            w.refresh_images(false);
            w.clear_breadcrumb();
            w.update_title();
            w.show_mode();
            w.set_media_source(media);
            if let Some(highlight) = highlight {
                w.jump_to_pdf_highlight(highlight);
            }
            w.refresh_work();
            w.refresh_backlinks(true);
            if w.inner().focus_body.take() && media.is_none() {
                widget.grab_focus();
            }
            let session = widget.session();
            let remembering = state.clone();
            if let Err(error) =
                core(async move { remembering.remember_note(space, note).await }).await
            {
                w.toast(&format!("Couldn't remember the open note: {error}"));
            }
            if widget.session() != session {
                return;
            }
            let opened = core(async move { state.open_note(space, note).await }).await;
            if w.inner().widget.session() != session {
                return;
            }
            if let Ok(mut opened) = opened {
                if let Some(editor) = w.inner().editor.borrow_mut().as_mut() {
                    editor.cursors = Some(opened.cursors.clone());
                }
                w.cursor_moved();
                let listening = w.clone();
                glib::spawn_future_local(async move {
                    while let Some(event) = core_recv(&mut opened.events).await {
                        if listening.inner().widget.session() != session {
                            break;
                        }
                        listening.live_event(space, note, event);
                    }
                });
            }
        });
    }

    fn refresh_note_metadata(&self) {
        let Some((space, note)) = self.inner().editor.borrow().as_ref().map(|e| (e.space, e.note))
        else {
            return;
        };
        let session = self.inner().widget.session();
        let generation = self.inner().metadata_generation.get().wrapping_add(1);
        self.inner().metadata_generation.set(generation);
        let w = self.clone();
        let state = self.inner().state.clone();
        glib::spawn_future_local(async move {
            if let Ok((fields, archive_source, media)) = core(async move {
                let (loaded, fields, archive_source) = state.note_with_fields(space, note).await?;
                let media = media::Source::for_note(&state, space, &loaded).await;
                Ok::<_, zib_core::Error>((fields, archive_source, media))
            })
            .await
                && w.inner().widget.session() == session
                && w.inner().metadata_generation.get() == generation
            {
                w.show_archive_state(archive_source);
                w.update_note_properties(fields);
                w.set_media_source(media);
            }
        });
    }

    fn show_archive_state(&self, source: Option<Id>) {
        let inner = self.inner();
        let mut open = inner.editor.borrow_mut();
        let Some(editor) = open.as_mut() else { return };
        editor.archive_source = source;
        let label = match source {
            None => "Archive",
            Some(id) if id == editor.note => "Restore",
            Some(_) => "Restore series",
        };
        let file = matches!(editor.type_name.as_str(), schema::FILE | schema::IMAGE | schema::PDF);
        inner.workspace.set_note_actions(file, label);
        inner.archive.set_enabled(true);
    }

    fn update_title(&self) {
        if self.inner().workspace.showing_tasks.get() {
            return;
        }
        let editor = self.inner().editor.borrow();
        let Some(editor) = editor.as_ref() else { return };
        let text = self.inner().widget.text().unwrap_or_default();
        let title = body::title(&text, &mut |id| {
            editor.titles.get(&id).map(|t| body::Title {
                plain: body::plain_text(&t.markdown),
                markdown: t.markdown.clone(),
            })
        });
        let shown = if title.is_empty() { "Untitled".to_owned() } else { title.plain };
        self.inner().window.set_title(Some(&shown));
        self.inner().workspace.editor_status.set_label(if self.inner().widget.is_live() {
            "Editing live"
        } else {
            "Auto-save on"
        });
    }

    /// Edits already live in the shared body. Metadata and search follow after a short pause.
    fn body_edited(&self) {
        if self.inner().editor.borrow().is_none() {
            return;
        }
        self.update_work_body_action();
        self.update_title();
        self.refresh_link_titles();
        self.refresh_images(false);
        if let Some(timer) = self.inner().body_timer.take() {
            timer.remove();
        }
        let w = self.clone();
        let wait = if self.inner().widget.is_live() { REPORT_LIVE } else { REPORT_PAUSE };
        let timer = glib::timeout_add_local_once(wait, move || {
            w.inner().body_timer.take();
            w.report_body_edited_now();
        });
        *self.inner().body_timer.borrow_mut() = Some(timer);
    }

    /// Resolves labels across all spaces, and discards a lookup if the open body changed.
    fn refresh_link_titles(&self) {
        let widget = self.inner().widget.clone();
        let Some(text) = widget.text() else { return };
        let generation = self.inner().label_generation.get().wrapping_add(1);
        self.inner().label_generation.set(generation);
        let open = self.inner().editor.borrow().as_ref().map(|e| (e.space, e.note));
        let state = self.inner().state.clone();
        let w = self.clone();
        glib::spawn_future_local(async move {
            let targets: Vec<Id> = body::editor_link_targets(&text).into_iter().collect();
            let titles = core(async move { state.link_titles(&targets).await }).await;
            if w.inner().label_generation.get() == generation
                && w.inner().editor.borrow().as_ref().map(|e| (e.space, e.note)) == open
                && widget.text().as_deref() == Some(&text)
            {
                if let Some(editor) = w.inner().editor.borrow_mut().as_mut() {
                    editor.titles.clone_from(&titles);
                }
                widget.set_titles(titles);
                w.update_title();
            }
        });
    }

    fn refresh_images(&self, reload: bool) {
        self.refresh_drawings(reload);
        self.refresh_embed_images(&self.inner().widget, reload);
    }

    fn refresh_embed_images(&self, widget: &EditorWidget, reload: bool) {
        let (generation, targets) = widget.image_requests(reload);
        for target in targets {
            let (widget, state) = (widget.clone(), self.inner().state.clone());
            glib::spawn_future_local(async move {
                let texture = embedded_texture(state, target, |preview| {
                    widget.set_image(generation, target, Some(preview.clone()));
                })
                .await;
                widget.set_image(generation, target, texture);
            });
        }
    }

    /// Render after a short pause, then let the widget reject results from an older note session.
    /// Results use the complete source as their key, so an older formula can't replace an edit.
    fn refresh_drawings(&self, reload: bool) {
        let widget = self.inner().widget.clone();
        if reload {
            widget.reload_tables();
        }
        let generation = self.inner().drawing_generation.get().wrapping_add(1);
        self.inner().drawing_generation.set(generation);
        let w = self.clone();
        glib::timeout_add_local_once(Duration::from_millis(120), move || {
            if w.inner().drawing_generation.get() != generation {
                return;
            }
            let (session, targets) = widget.drawing_requests();
            for drawing in targets {
                if let Drawing::Table(table) = &drawing {
                    let (state, widget, table) =
                        (w.inner().state.clone(), widget.clone(), table.clone());
                    let revision = widget.table_revision();
                    glib::spawn_future_local(async move {
                        let refs = table_refs(state, &table).await;
                        widget.set_table(session, revision, drawing, refs);
                    });
                    continue;
                }
                let (kind, source) = match &drawing {
                    Drawing::InlineMath(s) => (Kind::InlineMath, s.clone()),
                    Drawing::DisplayMath(s) => (Kind::DisplayMath, s.clone()),
                    Drawing::Diagram(s) => (Kind::Mermaid, s.clone()),
                    _ => continue,
                };
                let (state, widget) = (w.inner().state.clone(), widget.clone());
                glib::spawn_future_local(async move {
                    let result = core(async move { state.render(kind, source).await }).await;
                    let result = result.map_err(|error| error.to_string()).and_then(|image| {
                        let size = zib_core::editor::display::ImageSize {
                            width: image.width,
                            height: image.height,
                        };
                        gdk::Texture::from_bytes(&glib::Bytes::from(&image.png))
                            .map(|texture| (texture, size))
                            .map_err(|error| error.to_string())
                    });
                    widget.set_drawing(session, drawing, result);
                });
            }
        });
    }

    /// Reports the editor's edits now if a report waits.
    fn report_body_edited(&self) {
        if let Some(timer) = self.inner().body_timer.take() {
            timer.remove();
            self.report_body_edited_now();
        }
    }

    /// Has the core record the open note's edits: its metadata, search, saving, and sync.
    fn report_body_edited_now(&self) {
        let Some((space, note)) = self.inner().editor.borrow().as_ref().map(|e| (e.space, e.note))
        else {
            return;
        };
        let w = self.clone();
        let state = self.inner().state.clone();
        glib::spawn_future_local(async move {
            let _ = core(async move { state.body_edited(space, note).await }).await;
            w.reload_notes();
            w.refresh_note_metadata();
            w.refresh_work();
        });
    }

    /// Reports pending metadata and ends the note's live sessions.
    fn close_editor(&self) {
        self.close_task_drawer();
        self.save_task_titles();
        self.inner().work.header.set_visible(false);
        self.inner().work.filters.set_visible(false);
        self.inner().work.widget.set_visible(false);
        self.begin_open();
        self.inner().label_generation.set(self.inner().label_generation.get().wrapping_add(1));
        self.inner().drawing_generation.set(self.inner().drawing_generation.get().wrapping_add(1));
        self.report_body_edited();
        self.inner().widget.set_editor(None);
        self.inner().archive.set_enabled(false);
        if let Some(editor) = self.inner().editor.borrow_mut().take() {
            let state = self.inner().state.clone();
            let (space, note) = (editor.space, editor.note);
            glib::spawn_future_local(async move {
                core(async move { state.close_note(space, note).await }).await;
            });
        }
        self.inner().pdf_highlight.set(None);
        self.set_media_source(None);
        let inner = self.inner();
        inner.backlinks_generation.set(inner.backlinks_generation.get().wrapping_add(1));
        inner.backlinks_restoring.set(false);
        inner.backlinks_panel.set_expanded(false);
        inner.backlinks_panel.set_visible(false);
        inner.backlinks_list.remove_all();
        inner.backlink_rows.borrow_mut().clear();
        inner.workspace.note_menu.popdown();
        let properties = inner.note_properties.borrow().clone();
        if let Some(dialog) = properties {
            dialog.close();
        }
    }

    /// Another machine's change or cursor arrived while the note is open.
    fn live_event(&self, space: Id, note: Id, event: LiveEvent) {
        let is_open = self
            .inner()
            .editor
            .borrow()
            .as_ref()
            .is_some_and(|e| e.space == space && e.note == note);
        if !is_open {
            return;
        }
        let widget = &self.inner().widget;
        match event {
            LiveEvent::Started { machine } => {
                widget.remote_started(machine);
                self.report_body_edited();
                self.cursor_moved();
            }
            LiveEvent::Changed { machine } => {
                widget.remote_started(machine);
                self.refresh_open();
                let state = self.inner().state.clone();
                let w = self.clone();
                glib::spawn_future_local(async move {
                    core(async move { state.live_changed(space).await }).await;
                    w.refresh_work();
                    w.reload_notes();
                });
            }
            LiveEvent::Cursor { machine, selections } => {
                // A delayed name lookup mustn't replace a newer selection or revive a session.
                widget.remote_received(machine, selections);
                let (state, widget, session) =
                    (self.inner().state.clone(), widget.clone(), widget.session());
                glib::spawn_future_local(async move {
                    if let Some(name) =
                        core(async move { state.machine_name(space, machine).await }).await
                    {
                        widget.remote_name(session, machine, name);
                    }
                });
            }
            LiveEvent::Ended { machine } => widget.remote_ended(machine),
        }
        self.update_title();
    }

    /// Reads imported edits from the shared body without replacing the owner's editor state.
    fn refresh_open(&self) {
        self.inner().widget.refresh();
        self.update_work_body_action();
        self.inner().widget.refresh_spelling();
        self.update_title();
        self.refresh_link_titles();
        self.refresh_images(false);
    }

    fn spelling_dictionary(&self, word: Option<String>) {
        let open = self.inner().editor.borrow().as_ref().map(|e| e.space);
        let Some(space) = open.or_else(|| self.current_space_id()) else {
            self.toast("Make a space first");
            return;
        };
        let opening = word.is_none().then(|| self.begin_open());
        let state = self.inner().state.clone();
        let w = self.clone();
        glib::spawn_future_local(async move {
            let result =
                core(async move { state.spelling_dictionary(space, word.as_deref()).await }).await;
            match result {
                Ok(note) => {
                    w.reload_notes();
                    if opening == Some(w.inner().opening.get()) {
                        w.inner().focus_body.set(true);
                        w.open_note(space, note);
                    } else if w.inner().editor.borrow().as_ref().is_some_and(|e| e.space == space) {
                        w.inner().widget.refresh();
                        w.update_work_body_action();
                        w.inner().widget.refresh_spelling();
                    }
                }
                Err(error) => w.toast(&format!("Couldn't update the space dictionary: {error}")),
            }
        });
    }

    fn ignore_spelling_word(&self, word: String) {
        let Some((space, note)) = self.inner().editor.borrow().as_ref().map(|e| (e.space, e.note))
        else {
            return;
        };
        let state = self.inner().state.clone();
        let w = self.clone();
        glib::spawn_future_local(async move {
            match core(async move { state.ignore_spelling_word(space, note, &word).await }).await {
                Ok(()) => {
                    if w.inner()
                        .editor
                        .borrow()
                        .as_ref()
                        .is_some_and(|e| e.space == space && e.note == note)
                    {
                        w.inner().widget.refresh_spelling();
                    }
                }
                Err(error) => w.toast(&format!("Couldn't ignore the word: {error}")),
            }
        });
    }

    /// Sends the owner's actual Loro selection to machines editing the same note.
    fn cursor_moved(&self) {
        self.update_work_body_action();
        let editor = self.inner().editor.borrow();
        let Some(editor) = editor.as_ref() else { return };
        if let Some(sender) = &editor.cursors
            && let Some(selection) = self.inner().widget.encoded_selection()
        {
            let _ = sender.send((editor.note, vec![selection]));
        }
    }

    /// Repeats the owner's selection and removes remote cursors that go quiet.
    fn resend_cursor(&self) {
        let w = Rc::downgrade(&self.0);
        glib::timeout_add_local(zib_core::sync::CURSOR_REPEAT, move || {
            let Some(w) = w.upgrade().map(Self) else { return glib::ControlFlow::Break };
            w.cursor_moved();
            w.inner().widget.expire_remote();
            glib::ControlFlow::Continue
        });
    }

    /// Shows the editor, or the empty page when no note is open.
    fn show_mode(&self) {
        self.update_history();
        let inner = self.inner();
        let overview = inner.workspace.showing_tasks.get();
        let open = inner.editor.borrow();
        inner.stack.set_visible_child_name(if overview {
            "tasks"
        } else if open.is_some() {
            "editor"
        } else {
            "empty"
        });
        inner
            .workspace
            .update_view(overview, open.as_ref().map(|editor| editor.type_name.as_str()));
        if overview || open.is_none() {
            inner.window.set_title(Some(&inner.state.channel.title()));
        } else {
            self.update_title();
        }
    }

    /// Adds files dropped on the editor as notes. The widget handles image clipboard input.
    fn connect_files(&self) {
        let w = self.clone();
        let target = gtk::DropTarget::new(gdk::FileList::static_type(), gdk::DragAction::COPY);
        target.connect_drop(move |_, value, _, _| {
            if let Ok(files) = value.get::<gdk::FileList>() {
                w.add_files(files.files());
            }
            true
        });
        self.inner().widget.add_controller(target);
    }

    fn pick_files(&self) {
        let w = self.clone();
        glib::spawn_future_local(async move {
            let dialog = gtk::FileDialog::builder().title("Import files").modal(true).build();
            if let Ok(files) = dialog.open_multiple_future(Some(&w.inner().window)).await {
                let files: Vec<gio::File> = (0..files.n_items())
                    .filter_map(|i| files.item(i).and_then(|o| o.downcast::<gio::File>().ok()))
                    .collect();
                w.add_files(files);
            }
        });
    }

    /// Adds files as notes in the current space, and opens the last one.
    pub fn add_files(&self, files: Vec<gio::File>) {
        let Some(space) = self.current_space_id() else {
            self.toast("Make a space first");
            return;
        };
        self.use_space(space);
        let w = self.clone();
        let state = self.inner().state.clone();
        glib::spawn_future_local(async move {
            let mut last = None;
            for file in files {
                let Some(path) = file.path() else { continue };
                let (content_type, _) = gio::content_type_guess(Some(&path), None::<&[u8]>);
                let media = gio::content_type_get_mime_type(&content_type)
                    .map_or_else(|| "application/octet-stream".to_owned(), |m| m.to_string());
                let state = state.clone();
                match core(async move { state.add_file(space, path, media).await }).await {
                    Ok(note) => last = Some(note),
                    Err(error) => w.toast(&format!("Couldn't add the file: {error}")),
                }
            }
            w.reload_notes();
            if let Some(note) = last {
                w.open_note(space, note);
            }
        });
    }

    fn paste_image(&self, clipboard: gdk::Clipboard, target: PasteTarget) {
        let Some(space) = self.inner().editor.borrow().as_ref().map(|e| e.space) else { return };
        let widget = self.inner().widget.clone();
        let w = self.clone();
        let state = self.inner().state.clone();
        glib::spawn_future_local(async move {
            match pasted_image(state.clone(), space, clipboard).await {
                Ok((note, _)) => {
                    widget.insert_image(&target, note);
                    w.report_body_edited();
                    w.reload_notes();
                    let _ = core(async move { state.derive(space).await }).await;
                }
                Err(error) => w.toast(&format!("Couldn't paste the image: {error}")),
            }
        });
    }

    fn paste_fragment(
        &self,
        widget: EditorWidget,
        space: Option<Id>,
        fragment: Fragment,
        target: PasteTarget,
    ) {
        let w = self.clone();
        let state = self.inner().state.clone();
        glib::spawn_future_local(async move {
            let space = if let Some(space) = space {
                space
            } else {
                let lookup = state.clone();
                let spaces = core(async move { lookup.spaces().await }).await;
                let Some(space) =
                    crate::chat::choose_destination(&w, &spaces, "Pasted images").await
                else {
                    return;
                };
                space
            };
            let destination = state.clone();
            let result =
                core(async move { destination.prepare_clipboard_paste(space, fragment).await })
                    .await
                    .and_then(|mut prepared| {
                        widget.paste_prepared(&target, || prepared.import_images(&state))
                    });
            match result {
                Ok(true) => {
                    w.reload_notes();
                    let _ = core(async move { state.derive(space).await }).await;
                }
                Ok(false) => {}
                Err(error) => w.toast(&format!("Couldn't paste the selection: {error}")),
            }
        });
    }

    /// Opens the file a `file` or `image` note holds in the desktop's app for it.
    fn open_file(&self) {
        let Some((space, note, type_name)) =
            self.inner().editor.borrow().as_ref().map(|e| (e.space, e.note, e.type_name.clone()))
        else {
            return;
        };
        let field = if type_name == "image" { "image" } else { "file" };
        let w = self.clone();
        let state = self.inner().state.clone();
        glib::spawn_future_local(async move {
            let path = core(async move {
                let (hash, _) = state
                    .note_file(space, note, field)
                    .await?
                    .ok_or_else(|| zib_core::Error::NotFound("a file".into()))?;
                state.blob_path(space, hash).await
            })
            .await;
            match path {
                Ok(path) => open_path(&path, &w),
                Err(error) => w.toast(&format!("Couldn't open the file: {error}")),
            }
        });
    }

    fn new_space(&self) {
        let w = self.clone();
        glib::spawn_future_local(async move {
            let Some(name) = ask(&w.inner().window, "New space", "", "Create").await else {
                return;
            };
            let state = w.inner().state.clone();
            match core(async move { state.create_space(&name).await }).await {
                Ok(_) => w.reload_spaces(),
                Err(error) => w.toast(&format!("Couldn't make the space: {error}")),
            }
        });
    }

    /// Asks which space to rename, and its new name.
    fn rename_space(&self) {
        let spaces = self.inner().spaces.borrow().clone();
        if spaces.is_empty() {
            return;
        }
        let names: Vec<&str> = spaces.iter().map(|(_, name, _)| name.as_str()).collect();
        let picker = gtk::DropDown::from_strings(&names);
        let current = self.current_space_id();
        let index = spaces.iter().position(|(id, _, _)| Some(*id) == current).unwrap_or(0);
        picker.set_selected(u32::try_from(index).unwrap_or(0));
        let entry = gtk::Entry::builder().activates_default(true).build();
        let fill = {
            let (entry, spaces) = (entry.clone(), spaces.clone());
            move |picker: &gtk::DropDown| {
                let index = usize::try_from(picker.selected()).unwrap_or(0);
                entry.set_text(spaces.get(index).map_or("", |(_, name, _)| name.as_str()));
            }
        };
        fill(&picker);
        picker.connect_selected_notify(fill);
        let fields = gtk::Box::new(gtk::Orientation::Vertical, 8);
        fields.append(&picker);
        fields.append(&entry);
        let dialog = adw::AlertDialog::new(Some("Rename space"), None);
        dialog.add_responses(&[("cancel", "Cancel"), ("ok", "Rename")]);
        dialog.set_default_response(Some("ok"));
        dialog.set_response_appearance("ok", adw::ResponseAppearance::Suggested);
        dialog.set_extra_child(Some(&fields));
        let w = self.clone();
        glib::spawn_future_local(async move {
            let response = dialog.choose_future(Some(&w.inner().window)).await;
            let name = entry.text().trim().to_owned();
            let index = usize::try_from(picker.selected()).unwrap_or(0);
            let Some(&(space, _, _)) = spaces.get(index) else { return };
            if response != "ok" || name.is_empty() {
                return;
            }
            let state = w.inner().state.clone();
            let _ = core(async move { state.rename_space(space, &name).await }).await;
            w.reload_spaces();
        });
    }

    /// Asks the owner to name a space that `from` shared with this machine, which the pairing
    /// specification asks for. Without an answer, it keeps the name it arrived with.
    pub fn name_space(&self, space: Id, from: String, arrived: String) {
        let w = self.clone();
        glib::spawn_future_local(async move {
            let heading = format!("Name the space from {from}");
            let Some(name) = ask(&w.inner().window, &heading, &arrived, "Name").await else {
                return;
            };
            let state = w.inner().state.clone();
            let _ = core(async move { state.rename_space(space, &name).await }).await;
            w.reload_spaces();
        });
    }

    /// Prints the open note, and with `linked`, the notes it links to, through GTK's print dialog,
    /// which sends the PDF to a printer or saves it.
    fn print(&self, linked: bool) {
        self.report_body_edited();
        let Some(note) = self.inner().editor.borrow().as_ref().map(|e| e.note) else { return };
        let w = self.clone();
        let state = self.inner().state.clone();
        self.toast("Preparing to print…");
        glib::spawn_future_local(async move {
            let path = state.dirs.cache.join(format!("print-{note}.pdf"));
            let written = {
                let path = path.clone();
                core(async move {
                    let pdf = state.print(&[note], linked).await?;
                    std::fs::write(&path, pdf).map_err(|e| zib_core::Error::io(path, e))
                })
                .await
            };
            if let Err(error) = written {
                w.toast(&format!("Couldn't print: {error}"));
                return;
            }
            let dialog = gtk::PrintDialog::new();
            let file = gio::File::for_path(&path);
            let printed = dialog
                .print_file_future(Some(&w.inner().window), None::<&gtk::PrintSetup>, &file)
                .await;
            if let Err(error) = printed
                && !error.matches(gtk::DialogError::Dismissed)
                && !error.matches(gtk::DialogError::Cancelled)
            {
                w.toast(&format!("Couldn't print: {error}"));
            }
            let _ = std::fs::remove_file(&path);
        });
    }

    /// Remembers the space a note or file went into, where the next ones go.
    fn use_space(&self, space: Id) {
        if self.inner().last_space.replace(Some(space)) == Some(space) {
            return;
        }
        let state = self.inner().state.clone();
        glib::spawn_future_local(async move {
            let _ = core(async move { state.set_last_space(space).await }).await;
        });
    }

    fn connect_link_picker(&self, widget: &EditorWidget) {
        let (w, editing) = (self.clone(), widget.clone());
        widget.connect_pick_link(move |range| w.open_link_picker(&editing, range));
    }

    fn open_link_picker(&self, widget: &EditorWidget, range: std::ops::Range<usize>) {
        let Some(text) = widget.text() else { return };
        let Some(expected) = text.get(range.clone()).map(str::to_owned) else { return };
        let session = widget.session();
        let editing = widget.clone();
        let pick = move |target| {
            if editing.session() == session {
                editing.insert_link(range.clone(), &expected, target);
            }
        };
        let editing = widget.clone();
        self.show_link_picker(widget, &widget.cursor_rectangle(), pick, move || {
            editing.grab_focus();
        });
    }

    /// The link picker's search and results.
    fn show_link_picker(
        &self,
        parent: &impl IsA<gtk::Widget>,
        place: &gdk::Rectangle,
        on_pick: impl Fn(Id) + 'static,
        on_closed: impl Fn() + 'static,
    ) {
        let popover =
            gtk::Popover::builder().pointing_to(place).position(gtk::PositionType::Bottom).build();
        popover.set_parent(parent);
        let entry = gtk::SearchEntry::builder().placeholder_text("Link to a note").build();
        let list = gtk::ListBox::new();
        list.add_css_class("navigation-sidebar");
        let scroll = picker_scroll(&list);
        let content = gtk::Box::new(gtk::Orientation::Vertical, 6);
        content.append(&entry);
        content.append(&scroll);
        popover.set_child(Some(&content));
        let found: Rc<RefCell<Vec<LinkPick>>> = Rc::default();
        let generation = Rc::new(Cell::new(0u64));
        let fill = {
            let (w, list, found) = (self.clone(), list.clone(), found.clone());
            move |query: String| {
                list.remove_all();
                found.borrow_mut().clear();
                generation.set(generation.get() + 1);
                let (w, list, found, generation, mine) =
                    (w.clone(), list.clone(), found.clone(), generation.clone(), generation.get());
                glib::spawn_future_local(async move {
                    let notes = w.link_candidates(query).await;
                    if generation.get() != mine {
                        return;
                    }
                    let names = w
                        .inner()
                        .spaces
                        .borrow()
                        .iter()
                        .map(|(id, name, _)| (*id, name.clone()))
                        .collect();
                    for note in &notes {
                        list.append(&note.row(&names));
                    }
                    // Keep creation visible at the top, but prefer an existing match for Enter.
                    let default =
                        i32::from(notes.len() > 1 && matches!(notes[0], LinkPick::Create { .. }));
                    if let Some(row) = list.row_at_index(default) {
                        list.select_row(Some(&row));
                    }
                    *found.borrow_mut() = notes;
                });
            }
        };
        fill(String::new());
        let chosen = Rc::new(Cell::new(false));
        let pick = {
            let (popover, found) = (popover.clone(), found.clone());
            let chosen = chosen.clone();
            let on_pick = Rc::new(on_pick);
            let w = self.clone();
            move |index: i32| {
                let target =
                    usize::try_from(index).ok().and_then(|i| found.borrow().get(i).cloned());
                let Some(target) = target else { return };
                if !chosen.replace(true) {
                    w.pick_link(target, on_pick.clone());
                    popover.popdown();
                }
            }
        };
        let picked = pick.clone();
        list.connect_row_activated(move |_, row| picked(row.index()));
        let selected = list.clone();
        entry.connect_activate(move |_| pick(selected.selected_row().map_or(0, |r| r.index())));
        entry.connect_changed(move |entry| fill(entry.text().to_string()));
        entry.add_controller(arrow_keys(&list, &scroll));
        let closing = popover.clone();
        entry.connect_stop_search(move |_| closing.popdown());
        popover.connect_closed(move |popover| {
            on_closed();
            let popover = popover.clone();
            glib::idle_add_local_once(move || popover.unparent());
        });
        popover.popup();
        entry.grab_focus();
    }

    /// Inserts an existing target, or creates the requested note without leaving the editor.
    fn pick_link(&self, target: LinkPick, on_pick: Rc<impl Fn(Id) + 'static>) {
        let (space, title) = match target {
            LinkPick::Create { space, title } => (space, title),
            LinkPick::Note(note) => {
                on_pick(note.hit.id);
                return;
            }
        };
        let w = self.clone();
        let state = self.inner().state.clone();
        let body = format!("# {title}");
        glib::spawn_future_local(async move {
            match core(async move { state.create_note(space, &body).await }).await {
                Ok(note) => {
                    w.use_space(space);
                    w.reload_notes();
                    on_pick(note);
                }
                Err(error) => w.toast(&format!("Couldn't make the note: {error}")),
            }
        });
    }

    /// Offers recent notes or search results and creation with a nonblank query as the title.
    async fn link_candidates(&self, query: String) -> Vec<LinkPick> {
        let state = self.inner().state.clone();
        let shown: Vec<Id> = self.shown_spaces().into_iter().map(|(id, _)| id).collect();
        let open = self.inner().editor.borrow().as_ref().map(|e| e.note);
        let creation = self
            .current_space_id()
            .filter(|_| !query.trim().is_empty())
            .map(|space| LinkPick::Create { space, title: query.trim().to_owned() });
        let found = core(async move {
            let limit = 20 + usize::from(open.is_some());
            let hits = if query.trim().is_empty() {
                state.search_titles(&shown, "", limit).unwrap_or_default()
            } else {
                state.search(&query, limit)
            };
            let hits = hits.into_iter().filter(|(_, hit)| Some(hit.id) != open).take(20).collect();
            picker_notes(&state, hits).await
        })
        .await;
        creation.into_iter().chain(found.into_iter().map(LinkPick::Note)).collect()
    }

    /// Fills the pane of notes that link to the open note, and hides it when there are none. When
    /// `restore` is set, the pane also takes the height the owner gave this note's pane.
    fn refresh_backlinks(&self, restore: bool) {
        let generation = self.inner().backlinks_generation.get().wrapping_add(1);
        self.inner().backlinks_generation.set(generation);
        // A lookup that replaces one still restoring the height restores it in its place.
        let restore = restore || self.inner().backlinks_restoring.get();
        self.inner().backlinks_restoring.set(restore);
        let Some((space, note)) = self.inner().editor.borrow().as_ref().map(|e| (e.space, e.note))
        else {
            return;
        };
        let w = self.clone();
        let state = self.inner().state.clone();
        glib::spawn_future_local(async move {
            let (sources, height) = core(async move {
                let sources = state.backlinks(note);
                let mut ids: BTreeSet<Id> = sources.iter().map(|(_, id)| *id).collect();
                let mut excerpts = Vec::with_capacity(sources.len());
                for (space, id) in sources {
                    let line = state
                        .note(space, id)
                        .await
                        .ok()
                        .and_then(|item| backlink_line(&item.body, note).map(str::to_owned));
                    if let Some(line) = &line {
                        ids.extend(
                            body::wikilinks(line)
                                .into_iter()
                                .filter(|link| link.label.is_none())
                                .map(|link| link.target),
                        );
                    }
                    excerpts.push((space, id, line));
                }
                let ids: Vec<_> = ids.into_iter().collect();
                let titles = state.titles(&ids).await;
                let height = if restore { state.backlinks_height(space, note).await } else { None };
                let mut links = Vec::with_capacity(excerpts.len());
                for (space, id, line) in excerpts {
                    let title = titles.get(&id).map(|t| body::plain_text(t)).unwrap_or_default();
                    let title = if title.trim().is_empty() { "Untitled".to_owned() } else { title };
                    let preview =
                        line.map_or_else(String::new, |line| backlink_preview(&line, &titles));
                    links.push(Backlink { note: id, preview, space, title });
                }
                links.sort_by(|a, b| {
                    Sort::compare_titles(&a.title, &b.title).then_with(|| a.note.cmp(&b.note))
                });
                (links, height)
            })
            .await;
            if w.inner().backlinks_generation.get() != generation {
                return;
            }
            let inner = w.inner();
            inner.backlinks_restoring.set(false);
            // Filling the list again only when it changes keeps where the owner scrolled it.
            if *inner.backlink_rows.borrow() != sources {
                inner.backlinks_list.remove_all();
                for link in &sources {
                    let row = adw::ActionRow::builder()
                        .title(escape(&link.title))
                        .subtitle(escape(&link.preview))
                        .activatable(true)
                        .css_classes(["zib-backlink"])
                        .build();
                    inner.backlinks_list.append(&row);
                }
                inner.backlinks_panel.set_visible(!sources.is_empty());
                inner.backlinks_label.set_label(&format!("Linked from · {}", sources.len()));
                if sources.is_empty() {
                    inner.backlinks_panel.set_expanded(false);
                }
                *inner.backlink_rows.borrow_mut() = sources;
            }
            if restore && height.is_some() && inner.backlinks_panel.is_visible() {
                inner.backlinks_panel.set_expanded(true);
            }
        });
    }

    fn open_link(&self, target: LinkTarget) {
        match target {
            LinkTarget::Note(note) => {
                let highlight = self.inner().editor.borrow().as_ref().and_then(|editor| {
                    (editor.type_name == zib_core::schema::PDF_HIGHLIGHT
                        && editor.fields.iter().any(|(name, value)| {
                            name == "source-id" && *value == Value::Link(note)
                        }))
                    .then_some(editor.note)
                });
                let uri = highlight.map_or_else(
                    || format!("zib:note/{note}"),
                    |highlight| zib_core::pdf::highlight_uri(note, highlight),
                );
                self.open_uri(&uri);
            }
            LinkTarget::NoteFragment(note, fragment) => {
                self.open_uri(&format!("zib:note/{note}#{fragment}"));
            }
            LinkTarget::Web(url)
                if url.get(..9).is_some_and(|s| s.eq_ignore_ascii_case("zib:note/")) =>
            {
                self.open_uri(&url);
            }
            LinkTarget::Web(url) => {
                let launched =
                    gio::AppInfo::launch_default_for_uri(&url, None::<&gio::AppLaunchContext>);
                if launched.is_err() {
                    self.toast(&format!("No app opens {url}"));
                }
            }
        }
    }

    /// Moves the open note to another space, once its pending edits are in the document.
    fn move_note(&self) {
        self.report_body_edited();
        let Some((space, note)) = self.inner().editor.borrow().as_ref().map(|e| (e.space, e.note))
        else {
            return;
        };
        crate::sharing::move_note(self, self.inner().state.clone(), space, note);
    }

    /// Follows notes that moved to another space, so the open note and the history point there.
    pub fn notes_moved(&self, from: Id, to: Id, notes: &[Id]) {
        for history in [&self.inner().back, &self.inner().forward] {
            for entry in history.borrow_mut().iter_mut() {
                if let Location::Note(space, note) = entry
                    && *space == from
                    && notes.contains(note)
                {
                    *space = to;
                }
            }
        }
        let open = self.inner().editor.borrow().as_ref().map(|e| (e.space, e.note));
        if let Some((_, note)) = open.filter(|(s, n)| *s == from && notes.contains(n)) {
            self.load_note(to, note);
        }
        self.reload_notes();
    }

    pub fn gtk_window(&self) -> gtk::Window {
        self.inner().window.clone().upcast()
    }

    pub(crate) fn agent_context(&self) -> Option<zib_core::agent::Context> {
        let editor = self.inner().editor.borrow();
        Some(zib_core::agent::Context {
            id: editor.as_ref()?.note,
            title: self.inner().window.title().unwrap_or_default().to_string(),
        })
    }

    /// Connects the same link, image, table, and drawing features for detached markdown editors.
    pub(crate) fn connect_aux_editor(&self, widget: &EditorWidget, editable: bool) {
        widget.set_clipboard_state(self.inner().state.clone());
        let w = self.clone();
        widget.connect_open_link(move |target| w.open_link(target));
        if !editable {
            return;
        }
        self.connect_link_picker(widget);
        let (w, editing) = (self.clone(), widget.clone());
        widget.connect_paste_fragment(move |fragment, target| {
            w.paste_fragment(editing.clone(), None, fragment, target);
        });
        let (w, editing) = (self.clone(), widget.clone());
        widget.connect_paste_image(move |clipboard, target| {
            let (w, editing) = (w.clone(), editing.clone());
            glib::spawn_future_local(async move {
                let state = w.inner().state.clone();
                let spaces = core(async move { state.spaces().await }).await;
                let Some(space) =
                    crate::chat::choose_destination(&w, &spaces, "Pasted image").await
                else {
                    return;
                };
                match pasted_image(w.inner().state.clone(), space, clipboard).await {
                    Ok((note, _)) => {
                        editing.insert_image(&target, note);
                        w.reload_notes();
                    }
                    Err(error) => w.toast(&format!("Couldn't paste the image: {error}")),
                }
            });
        });
    }

    pub(crate) fn refresh_aux_editor(&self, widget: &EditorWidget) {
        self.aux_resources(widget, false);
    }

    pub(crate) fn reload_aux_editor(&self, widget: &EditorWidget) {
        self.aux_resources(widget, true);
    }

    fn aux_resources(&self, widget: &EditorWidget, reload: bool) {
        if reload {
            widget.reload_tables();
        }
        let (widget, state) = (widget.clone(), self.inner().state.clone());
        let text = widget.text().unwrap_or_default();
        let session = widget.session();
        let (labels, label_state) = (widget.clone(), state.clone());
        glib::spawn_future_local(async move {
            let targets: Vec<Id> = body::editor_link_targets(&text).into_iter().collect();
            let titles = core(async move { label_state.link_titles(&targets).await }).await;
            if labels.session() == session && labels.text().as_deref() == Some(&text) {
                labels.set_titles(titles);
            }
        });
        self.refresh_embed_images(&widget, reload);
        let (session, drawings) = widget.drawing_requests();
        for drawing in drawings {
            let (widget, state) = (widget.clone(), state.clone());
            if let Drawing::Table(table) = &drawing {
                let table = table.clone();
                let revision = widget.table_revision();
                glib::spawn_future_local(async move {
                    let refs = table_refs(state, &table).await;
                    widget.set_table(session, revision, drawing, refs);
                });
                continue;
            }
            let (kind, source) = match &drawing {
                Drawing::InlineMath(s) => (Kind::InlineMath, s.clone()),
                Drawing::DisplayMath(s) => (Kind::DisplayMath, s.clone()),
                Drawing::Diagram(s) => (Kind::Mermaid, s.clone()),
                _ => continue,
            };
            glib::spawn_future_local(async move {
                let image = core(async move { state.render(kind, source).await }).await;
                let result = image.map_err(|e| e.to_string()).and_then(|image| {
                    let size = zib_core::editor::display::ImageSize {
                        width: image.width,
                        height: image.height,
                    };
                    gdk::Texture::from_bytes(&glib::Bytes::from(&image.png))
                        .map(|texture| (texture, size))
                        .map_err(|e| e.to_string())
                });
                widget.set_drawing(session, drawing, result);
            });
        }
    }

    pub(crate) fn agent_notes_changed(&self) {
        self.reload_notes();
    }

    /// Shows the sync status in the footer, every few seconds.
    fn watch_status(&self) {
        let w = self.clone();
        glib::spawn_future_local(async move {
            loop {
                let state = w.inner().state.clone();
                let status = core(async move { state.status().await }).await;
                let (icon, text, class) = match status {
                    SyncState::Synced => {
                        ("view-refresh-symbolic", "Every machine has every change", "success")
                    }
                    SyncState::PartlySynced => {
                        ("emblem-synchronizing-symbolic", "Some machines lack changes", "warning")
                    }
                    SyncState::NotSynced => (
                        "network-offline-symbolic",
                        "Changes here haven't reached another machine",
                        "error",
                    ),
                };
                let button = &w.inner().status;
                w.inner().status_icon.set_icon_name(Some(icon));
                button.set_tooltip_text(Some(text));
                for name in ["success", "warning", "error"] {
                    button.remove_css_class(name);
                }
                button.add_css_class(class);
                glib::timeout_future(Duration::from_secs(5)).await;
            }
        });
    }
}

fn column_size(window_width: i32, gutters: i32) -> i32 {
    window_width * 3 / 5 + gutters
}

fn follow_column_width(clamp: &adw::Clamp, scroll: &gtk::ScrolledWindow, gutters: i32) {
    clamp.connect_map(move |clamp| update_column_width(clamp, gutters));
    scroll.hadjustment().connect_page_size_notify(glib::clone!(
        #[weak]
        clamp,
        move |_| update_column_width(&clamp, gutters)
    ));
}

fn update_column_width(clamp: &adw::Clamp, gutters: i32) {
    let clamp = clamp.downgrade();
    // The viewport can announce a resize during allocation. Set the next request after it finishes.
    glib::idle_add_local_once(move || {
        let Some(clamp) = clamp.upgrade() else { return };
        let Some(window) = clamp.root().and_downcast::<gtk::Window>() else { return };
        if window.width() > 0 {
            let size = column_size(window.width(), gutters);
            if clamp.maximum_size() != size {
                clamp.set_maximum_size(size);
                clamp.set_tightening_threshold(size);
            }
        }
    });
}

fn backlink_line(markdown: &str, target: Id) -> Option<&str> {
    let id = target.to_string();
    markdown.lines().find(|line| line.contains(&id))
}

fn backlink_preview(line: &str, titles: &HashMap<Id, String>) -> String {
    let mut content = line.to_owned();
    for link in body::wikilinks(line).into_iter().rev() {
        let label = link.label.unwrap_or_else(|| match titles.get(&link.target) {
            Some(title) if body::plain_text(title).trim().is_empty() => "Untitled".to_owned(),
            Some(title) => title.clone(),
            None => link.target.to_string(),
        });
        content.replace_range(link.range, &label);
    }
    let plain = body::plain_text(&content);
    let mut characters = plain.trim().chars();
    let mut excerpt: String = characters.by_ref().take(180).collect();
    if characters.next().is_some() {
        excerpt.push('…');
    }
    excerpt
}

/// Receives the next live event from the core's channel, on GTK's main loop.
async fn core_recv(events: &mut tokio::sync::mpsc::Receiver<LiveEvent>) -> Option<LiveEvent> {
    events.recv().await
}

/// Opens a file in the desktop's app for its type.
pub fn open_path(path: &std::path::Path, window: &Window) {
    let uri = gio::File::for_path(path).uri();
    if let Err(error) = gio::AppInfo::launch_default_for_uri(&uri, None::<&gio::AppLaunchContext>) {
        window.toast(&format!("No app opens this file: {error}"));
    }
}

/// Asks for a line of text.
pub async fn ask(
    parent: &impl IsA<gtk::Widget>,
    heading: &str,
    text: &str,
    action: &str,
) -> Option<String> {
    let entry = gtk::Entry::builder().text(text).activates_default(true).build();
    let dialog = adw::AlertDialog::new(Some(heading), None);
    dialog.add_responses(&[("cancel", "Cancel"), ("ok", action)]);
    dialog.set_default_response(Some("ok"));
    dialog.set_response_appearance("ok", adw::ResponseAppearance::Suggested);
    dialog.set_extra_child(Some(&entry));
    // The dialog focuses its buttons as it opens, so the entry takes the focus once it shows.
    entry.connect_map(|entry| {
        let entry = entry.clone();
        glib::idle_add_local_once(move || {
            entry.grab_focus();
        });
    });
    let response = dialog.choose_future(Some(parent)).await;
    let name = entry.text().trim().to_owned();
    (response == "ok" && !name.is_empty()).then_some(name)
}

/// Escapes text for Pango markup.
fn field_text(value: &Value) -> String {
    match value {
        Value::Text(text) if text.is_empty() => "(empty)".to_owned(),
        Value::Text(text)
        | Value::Decimal(text)
        | Value::Date(text)
        | Value::Time(text)
        | Value::Choice(text) => text.clone(),
        Value::Integer(number) => number.to_string(),
        Value::Boolean(value) => value.to_string(),
        Value::Timestamp(when) => glib::DateTime::from_unix_utc(when.div_euclid(1000))
            .and_then(|date| date.to_local())
            .and_then(|date| date.format("%x %X"))
            .map_or_else(|_| when.to_string(), |date| date.to_string()),
        Value::Link(id) => id.to_string(),
        Value::File(hash) => hash.to_string(),
        Value::List(items) if items.is_empty() => "[]".to_owned(),
        Value::List(items) => items.iter().map(field_text).collect::<Vec<_>>().join("\n"),
    }
}

fn escape(text: &str) -> String {
    glib::markup_escape_text(text).to_string()
}

/// A search snippet as Pango markup, with each match in bold. The markers are split out before
/// escaping, which would otherwise turn them into character references.
fn snippet_markup(snippet: &str) -> String {
    let mut out = String::new();
    for (i, part) in snippet.replace('\n', " ").split([MATCH_START, MATCH_END]).enumerate() {
        if i % 2 == 1 {
            let _ = write!(out, "<b>{}</b>", escape(part));
        } else {
            out.push_str(&escape(part));
        }
    }
    out
}

fn picker_scroll(list: &gtk::ListBox) -> gtk::ScrolledWindow {
    // A minimum height keeps several notes in view when the popover has little room.
    gtk::ScrolledWindow::builder()
        .child(list)
        .width_request(360)
        .min_content_height(240)
        .max_content_height(320)
        .propagate_natural_height(true)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .build()
}

#[derive(Clone)]
struct PickerNote {
    hit: Hit,
    recurring: bool,
    space: Id,
}

impl PickerNote {
    fn row(&self, names: &HashMap<Id, String>) -> adw::ActionRow {
        let title = if self.hit.title.trim().is_empty() { "Untitled" } else { &self.hit.title };
        let row = picker_row(title, self.space, names);
        if self.hit.archived {
            row.add_css_class("zib-archived");
        }
        row.add_suffix(&results::type_pill(&self.hit.type_name));
        if self.recurring {
            row.add_suffix(&tasks::recurrence_indicator());
        }
        row
    }
}

async fn picker_notes(state: &State, hits: Vec<(Id, Hit)>) -> Vec<PickerNote> {
    let mut notes = Vec::with_capacity(hits.len());
    for (space, hit) in hits {
        let recurring = hit.type_name == zib_core::schema::TASK
            && state.recurrence_rule(space, hit.id).await.is_ok_and(|rule| rule.is_some());
        notes.push(PickerNote { hit, recurring, space });
    }
    notes
}

fn picker_row(title: &str, space: Id, names: &HashMap<Id, String>) -> adw::ActionRow {
    adw::ActionRow::builder()
        .title(escape(title))
        .title_lines(1)
        .subtitle(escape(names.get(&space).map_or("", String::as_str)))
        .subtitle_lines(1)
        .activatable(true)
        .build()
}

/// Lets Up and Down in a search entry move the selection in `list`.
fn arrow_keys(list: &gtk::ListBox, scroll: &gtk::ScrolledWindow) -> gtk::EventControllerKey {
    let (list, scroll) = (list.clone(), scroll.downgrade());
    let keys = gtk::EventControllerKey::builder()
        .propagation_phase(gtk::PropagationPhase::Capture)
        .build();
    keys.connect_key_pressed(move |_, key, _, _| {
        let step = match key {
            gdk::Key::Down | gdk::Key::KP_Down => 1,
            gdk::Key::Up | gdk::Key::KP_Up => -1,
            _ => return glib::Propagation::Proceed,
        };
        let at = list.selected_row().map_or(-1, |row| row.index()) + step;
        if let Some(row) = list.row_at_index(at.max(0)) {
            list.select_row(Some(&row));
            if let (Some(scroll), Some(bounds)) = (scroll.upgrade(), row.compute_bounds(&list)) {
                let top = f64::from(bounds.y());
                scroll.vadjustment().clamp_page(top, top + f64::from(bounds.height()));
            }
        }
        glib::Propagation::Stop
    });
    keys
}

/// Resolves drawing images and linked titles throughout a table, including nested cells.
async fn table_refs(state: Arc<State>, table: &zib_core::body::ListTable) -> tables::Refs {
    let targets = tables::link_targets(table);
    let drawings = tables::drawings(table);
    core(async move {
        let mut refs =
            tables::Refs { titles: state.link_titles(&targets).await, ..Default::default() };
        for (kind, source) in drawings {
            let key = tables::drawing_key(kind, &source);
            if let Ok(image) = state.render(kind, source).await {
                refs.images.insert(key, image);
            }
        }
        refs
    })
    .await
}

/// Loads the image for an embed and shows any local fallback while its blob arrives.
async fn embedded_texture(
    state: Arc<State>,
    target: Id,
    show_preview: impl FnOnce(&gdk::Texture),
) -> Option<gdk::Texture> {
    let lookup = state.clone();
    let image = core(async move { lookup.embed_image(target).await }).await?;
    let preview = image.preview.and_then(|path| gdk::Texture::from_filename(path).ok());
    if let Some(preview) = &preview {
        show_preview(preview);
    }
    let path = core(async move { state.blob_path(image.space, image.hash).await }).await;
    path.ok().and_then(|path| gdk::Texture::from_filename(path).ok()).or(preview)
}

/// Adds a clipboard image as a note in the current space.
async fn pasted_image(
    state: Arc<State>,
    space: Id,
    clipboard: gdk::Clipboard,
) -> Result<(Id, String), String> {
    let now = glib::DateTime::now_local().and_then(|t| t.format("%F %H.%M.%S"));
    let name =
        now.map_or_else(|_| "Pasted image.png".to_owned(), |now| format!("Pasted image {now}.png"));
    let texture = clipboard
        .read_texture_future()
        .await
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "the clipboard is empty".to_owned())?;
    let bytes = texture.save_to_png_bytes().to_vec();
    let title = name.clone();
    let note =
        core(async move { state.add_bytes(space, bytes, title, "image/png".to_owned()).await })
            .await
            .map_err(|error| error.to_string())?;
    Ok((note, name))
}

fn pane_event_point(pane: &gtk::Paned, event: &gdk::Event) -> Option<graphene::Point> {
    let (x, y) = event.position()?;
    let native = pane.native()?;
    let (dx, dy) = native.surface_transform();
    #[allow(clippy::cast_possible_truncation)]
    let point = graphene::Point::new((x - dx) as f32, (y - dy) as f32);
    native.compute_point(pane, &point)
}
