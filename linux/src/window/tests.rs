use std::process::Command;

use zib_core::channel::Dirs;

use super::*;
use crate::test_support::{init_gtk, present, until};

fn editor_keys(widget: &EditorWidget) -> gtk::EventControllerKey {
    let controllers = widget.observe_controllers();
    (0..controllers.n_items())
        .filter_map(|i| controllers.item(i)?.downcast::<gtk::EventControllerKey>().ok())
        .find(|keys| keys.im_context().is_some())
        .expect("the editor's key controller")
}

fn input(widget: &EditorWidget) -> gtk::IMContext {
    editor_keys(widget).im_context().expect("the editor's input method")
}

#[test]
fn clipboard_copies_formatted_text_and_images_between_instances() {
    init_gtk();
    let runtime = crate::app::test_runtime();
    let source_root = tempfile::tempdir().unwrap();
    let other_root = tempfile::tempdir().unwrap();
    let mut png = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgb8(16, 24).write_to(&mut png, image::ImageFormat::Png).unwrap();
    let png = png.into_inner();
    let (source, source_space, source_note, original, selection, other, other_space, destination) =
        runtime.block_on(async {
            let source = State::for_test(Dirs::under(source_root.path())).await.unwrap();
            let space = source.spaces().await[0].0;
            let original = source
                .add_bytes(space, png.clone(), "Original.png".into(), "image/png".into())
                .await
                .unwrap();
            let selection = format!("## Heading\n\n**Before** ![[{original}|Caption]] after\n");
            let note = source.create_note(space, &selection).await.unwrap();
            let other = State::for_test(Dirs::under(other_root.path())).await.unwrap();
            let other_space = other.spaces().await[0].0;
            let destination = other.create_note(other_space, "Before paste").await.unwrap();
            (source, space, note, original, selection, other, other_space, destination)
        });
    let app = adw::Application::builder().flags(gio::ApplicationFlags::NON_UNIQUE).build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let source = Window::new(&app, source);
    let destination_window = Window::new(&app, other.clone());
    let display = gdk::Display::open(None).expect("a separate Wayland clipboard connection");
    destination_window.gtk_window().set_display(&display);
    let press =
        |window: &Window, key| {
            assert!(editor_keys(&window.inner().widget).emit_by_name::<bool>(
                "key-pressed",
                &[&key, &0u32, &gdk::ModifierType::CONTROL_MASK],
            ));
        };

    present(&source.gtk_window());
    until(|| source.gtk_window().is_active());
    source.open_note(source_space, source_note);
    until(|| source.inner().widget.text().as_deref() == Some(&selection));
    assert!(source.inner().widget.grab_focus());
    press(&source, gdk::Key::a);
    // Wayland needs a real key event before GTK can offer the clipboard to another client.
    let copy = Command::new("wtype").args(["-M", "ctrl", "-k", "c", "-m", "ctrl"]).status();
    assert!(copy.unwrap().success());
    let clipboard = source.inner().widget.clipboard();
    until(|| clipboard.formats().contain_mime_type(zib_core::clipboard::MIME));

    present(&destination_window.gtk_window());
    destination_window.open_note(other_space, destination);
    let widget = &destination_window.inner().widget;
    until(|| widget.text().as_deref() == Some("Before paste"));
    let clipboard = widget.clipboard();
    until(|| clipboard.formats().contain_mime_type(zib_core::clipboard::MIME));
    assert!(!clipboard.is_local());
    let copied = Rc::new(RefCell::new(None));
    glib::spawn_future_local({
        let copied = copied.clone();
        async move {
            let plain = clipboard.read_text_future().await.unwrap().unwrap();
            let (stream, _) =
                clipboard.read_future(&["text/html"], glib::Priority::DEFAULT).await.unwrap();
            let (bytes, len, error) =
                stream.read_all_future(vec![0; 4096], glib::Priority::DEFAULT).await.unwrap();
            assert!(error.is_none());
            copied.replace(Some((plain, String::from_utf8(bytes[..len].to_vec()).unwrap())));
        }
    });
    until(|| copied.borrow().is_some());
    let (plain, html) = copied.take().unwrap();
    assert_eq!(plain.as_str(), selection);
    assert!(html.contains("<h2>Heading</h2><p><strong>Before</strong> <img"));
    assert!(html.contains("src=\"data:image/png;base64,"));
    assert!(html.contains("alt=\"Caption\"> after"));

    press(&destination_window, gdk::Key::a);
    press(&destination_window, gdk::Key::v);
    until(|| widget.text().is_some_and(|text| text.contains("Caption")));
    let pasted = widget.text().unwrap();
    let image = body::wikilinks(&pasted)[0].target;
    assert_ne!(image, original);
    assert_eq!(pasted, selection.replace(&original.to_string(), &image.to_string()));
    runtime.block_on(async {
        let (hash, media) = other.note_file(other_space, image, "image").await.unwrap().unwrap();
        assert_eq!(media, "image/png");
        let path = other.blob_path(other_space, hash).await.unwrap();
        assert_eq!(std::fs::read(path).unwrap(), png);
    });

    press(&destination_window, gdk::Key::z);
    assert_eq!(widget.text().as_deref(), Some("Before paste"));
    press(&destination_window, gdk::Key::v);
    until(|| widget.text().as_deref() == Some(&pasted));
    destination_window.gtk_window().close();
    source.gtk_window().close();
}

fn descendants(root: &impl IsA<gtk::Widget>) -> Vec<gtk::Widget> {
    let mut pending = vec![root.as_ref().clone()];
    let mut result = Vec::new();
    while let Some(widget) = pending.pop() {
        let mut child = widget.first_child();
        while let Some(next) = child {
            child = next.next_sibling();
            pending.push(next);
        }
        result.push(widget);
    }
    result
}

#[test]
fn synchronization_settings_show_shares_and_confirm_machine_removal() {
    init_gtk();
    let runtime = crate::app::test_runtime();
    let root = tempfile::tempdir().unwrap();
    let state = runtime.block_on(State::for_test(Dirs::under(root.path()))).unwrap();
    let machine = Id::generate();
    runtime.block_on(async {
        let id = state.spaces().await[0].0;
        let space = state.node.spaces().lock().await[&id].clone();
        let key = zib_core::address::MachineKey([21; 32]);
        space.lock().await.add_machine(machine, key, "Laptop", crate::state::POLICY).unwrap();
    });
    let app = adw::Application::builder().flags(gio::ApplicationFlags::NON_UNIQUE).build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = Window::new(&app, state);
    let host = &window.inner().window;
    present(&window.gtk_window());
    WidgetExt::activate_action(host, "win.settings", None).unwrap();
    until(|| host.visible_dialog().is_some());
    let settings = host.visible_dialog().unwrap().downcast::<adw::PreferencesDialog>().unwrap();
    settings.set_visible_page_name("synchronization");
    let page = settings.visible_page().unwrap();
    let laptop = || {
        descendants(&page)
            .into_iter()
            .filter_map(|widget| widget.downcast::<adw::ExpanderRow>().ok())
            .find(|row| row.title() == "Laptop")
    };
    until(|| laptop().is_some());
    let row = laptop().unwrap();
    assert_eq!(row.subtitle(), "Default");
    row.set_expanded(true);
    let remove = descendants(&row)
        .into_iter()
        .filter_map(|widget| widget.downcast::<gtk::Button>().ok())
        .find(|button| button.label().as_deref() == Some("Remove machine…"))
        .unwrap();
    for response in ["cancel", "remove"] {
        assert!(laptop().is_some());
        remove.emit_clicked();
        until(|| host.visible_dialog().and_downcast::<adw::AlertDialog>().is_some());
        let confirm = host.visible_dialog().unwrap().downcast::<adw::AlertDialog>().unwrap();
        assert_eq!(confirm.heading().as_deref(), Some("Remove Laptop?"));
        confirm.emit_by_name::<()>("response", &[&response]);
        confirm.close();
        until(|| remove.is_sensitive());
    }
    until(|| laptop().is_none());
    host.destroy();
}

fn work_ribbon(parent: &impl IsA<gtk::Widget>) -> gtk::Widget {
    descendants(parent).into_iter().find(|widget| widget.has_css_class("zib-work-fields")).unwrap()
}

fn task_title(window: &Window, title: &str) -> Option<gtk::Entry> {
    descendants(&window.inner().work.widget)
        .into_iter()
        .filter_map(|widget| widget.downcast::<gtk::Entry>().ok())
        .find(|entry| entry.has_css_class("zib-work-title-entry") && entry.text() == title)
}

fn show_completed_checks(parent: &impl IsA<gtk::Widget>) -> Vec<gtk::CheckButton> {
    descendants(parent)
        .into_iter()
        .filter_map(|widget| widget.downcast::<gtk::CheckButton>().ok())
        .filter(|button| button.label().as_deref() == Some("Show completed"))
        .collect()
}

fn task_row(window: &Window, title: &str) -> Option<gtk::Widget> {
    let mut next = task_title(window, title)?.parent();
    while let Some(widget) = next {
        if widget.has_css_class("zib-work-row") {
            return Some(widget);
        }
        next = widget.parent();
    }
    None
}

fn work_title_button(window: &Window, title: &str) -> gtk::Button {
    let entry = task_title(window, title).unwrap();
    let view = entry.parent().unwrap().downcast::<gtk::Stack>().unwrap();
    view.child_by_name("label").unwrap().downcast::<gtk::Button>().unwrap()
}

fn click_work_title(button: &gtk::Button, count: i32) {
    let controllers = button.observe_controllers();
    let gesture = (0..controllers.n_items())
        .filter_map(|i| controllers.item(i)?.downcast::<gtk::GestureClick>().ok())
        .find(|gesture| gesture.name().as_deref() == Some("zib-work-title-click"))
        .unwrap();
    gesture.emit_by_name::<()>("pressed", &[&count, &1.0_f64, &1.0_f64]);
    gesture.emit_by_name::<()>("released", &[&count, &1.0_f64, &1.0_f64]);
    button.emit_clicked();
}

fn edit_title(window: &Window, title: &str) -> gtk::Entry {
    let entry = task_title(window, title).unwrap();
    let button = work_title_button(window, title);
    click_work_title(&button, 1);
    click_work_title(&button, 2);
    entry
}

fn work_button(window: &Window, label: &str) -> Option<gtk::Button> {
    descendants(&window.inner().work.widget)
        .into_iter()
        .filter_map(|widget| widget.downcast::<gtk::Button>().ok())
        .find(|button| button.label().as_deref() == Some(label))
}

fn reveal_work_addition(window: &Window, button: &str, placeholder: &str) -> gtk::Entry {
    until(|| work_button(window, button).is_some_and(|button| button.is_mapped()));
    work_button(window, button).unwrap().emit_clicked();
    let focused_title = || {
        let focus = gtk::prelude::RootExt::focus(&window.inner().window)?;
        focus
            .clone()
            .downcast::<gtk::Entry>()
            .ok()
            .or_else(|| focus.ancestor(gtk::Entry::static_type()).and_downcast::<gtk::Entry>())
            .filter(|entry| entry.placeholder_text().as_deref() == Some(placeholder))
    };
    until(|| focused_title().is_some());
    focused_title().unwrap()
}

#[test]
fn image_notes_show_the_original_and_restore_their_own_sidebar() {
    init_gtk();
    let runtime = crate::app::test_runtime();
    let root = tempfile::tempdir().unwrap();
    let dirs = Dirs::under(root.path());
    let state = runtime.block_on(State::for_test(dirs.clone())).unwrap();
    let png = |width| {
        let mut bytes = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(width, 16)
            .write_to(&mut bytes, image::ImageFormat::Png)
            .unwrap();
        bytes.into_inner()
    };
    let (space, first, second) = runtime.block_on(async {
        let space = state.spaces().await[0].0;
        let first =
            state.add_bytes(space, png(24), "First.png".into(), "image/png".into()).await.unwrap();
        let second =
            state.add_bytes(space, png(32), "Second.png".into(), "image/png".into()).await.unwrap();
        (space, first, second)
    });
    let app = adw::Application::builder()
        .application_id("systems.thoughtfull.Zibaldone.ImageNotesPaneTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let open = |window: &Window, note, width| {
        window.open_note(space, note);
        let picture = &window.inner().media_image;
        until(|| {
            picture.is_mapped()
                && picture.paintable().is_some_and(|image| image.intrinsic_width() == width)
        });
    };
    let window = Window::new(&app, state.clone());
    present(&window.gtk_window());
    open(&window, first, 24);
    let inner = window.inner();
    assert!(!inner.widget.is_mapped());
    assert_eq!(inner.media_toggle.label().as_deref(), Some("Show notes"));
    inner.media_toggle.emit_clicked();
    until(|| inner.widget.is_mapped());
    assert!(inner.media_image.is_mapped());
    assert_eq!(inner.media_toggle.label().as_deref(), Some("Hide notes"));
    open(&window, second, 32);
    assert!(!inner.widget.is_mapped());
    open(&window, first, 24);
    assert!(inner.widget.is_mapped());
    window.gtk_window().close();
    runtime.block_on(state.finish());
    window.gtk_window().destroy();

    let state = runtime.block_on(State::for_test(dirs)).unwrap();
    let window = Window::new(&app, state);
    present(&window.gtk_window());
    open(&window, first, 24);
    let inner = window.inner();
    assert!(inner.widget.is_mapped());
    inner.media_toggle.emit_clicked();
    open(&window, second, 32);
    open(&window, first, 24);
    assert!(!inner.widget.is_mapped());
    assert_eq!(inner.media_toggle.label().as_deref(), Some("Show notes"));
    window.gtk_window().close();
}

#[test]
fn project_fields_notes_and_children_share_the_editor_scroll_area() {
    init_gtk();
    let runtime = crate::app::test_runtime();
    let root = tempfile::tempdir().unwrap();
    let state = runtime.block_on(State::for_test(Dirs::under(root.path()))).unwrap();
    let (space, project, ordinary, task) = runtime.block_on(async {
        let space = state.spaces().await[0].0;
        let body = concat!(
            "# Workshop lighting\n\n",
            "Install a diffused fixture over the bench. Check for shadows at the vise."
        );
        let project = state.create_work(space, "project", body, None).await.unwrap();
        state
            .set_work_field(space, project, "scheduled-on", Some(Value::Date("2027-01-09".into())))
            .await
            .unwrap();
        state.create_work(space, "project", "Bench setup", Some(project)).await.unwrap();
        let task = state
            .create_work(
                space,
                "task",
                "Measure the light throw\n\nCheck at both ends of the bench.",
                Some(project),
            )
            .await
            .unwrap();
        state.create_work(space, "task", "Empty task\n\n", Some(project)).await.unwrap();
        let ordinary = state.create_note(space, "Ordinary").await.unwrap();
        (space, project, ordinary, task)
    });
    let app = adw::Application::builder()
        .application_id("systems.thoughtfull.Zibaldone.ProjectEditorTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = Window::new(&app, state.clone());
    let inner = window.inner();
    inner.window.set_default_size(1320, 760);
    present(inner.window.upcast_ref());
    window.open_note(space, project);
    until(|| task_title(&window, "Measure the light throw").is_some());
    until(|| inner.work.header.width() > 0);
    let column = inner.widget.parent().unwrap();
    let editor = inner.widget.compute_bounds(&column).unwrap();
    let header = inner.work.header.compute_bounds(&column).unwrap();
    let hierarchy = inner.work.widget.compute_bounds(&column).unwrap();
    assert!(inner.work.header.is_ancestor(&inner.widget));
    assert!(inner.work.widget.is_ancestor(&inner.editor_scroll));
    assert!(header.y() > editor.y());
    assert!(header.bottom_left().y() < editor.bottom_left().y());
    assert!(editor.bottom_left().y() <= hierarchy.y());
    let fits_window = || (inner.work.widget.width() - inner.window.width() * 3 / 5).abs() <= 2;
    until(fits_window);
    inner.window.set_default_size(1600, 760);
    until(|| inner.window.width() >= 1600 && fits_window());
    let ribbon = work_ribbon(&inner.work.header);
    let complete = ribbon.first_child().and_downcast::<gtk::CheckButton>().unwrap();
    assert!(complete.label().is_none());
    let date_label = |ribbon: &gtk::Widget, field: &str| {
        descendants(ribbon)
            .into_iter()
            .find(|widget| {
                widget.has_css_class("zib-work-date")
                    && widget.tooltip_text().is_some_and(|hint| hint.starts_with(field))
            })
            .and_then(|chip| {
                descendants(&chip).into_iter().find_map(|child| child.downcast::<gtk::Label>().ok())
            })
            .unwrap()
            .text()
    };
    assert_eq!(date_label(&ribbon, "Scheduled date"), "2027-01-09");
    assert_eq!(date_label(&ribbon, "Due date"), "—");

    click_work_title(&work_title_button(&window, "Measure the light throw"), 1);
    let drawer = &inner.work.drawer;
    until(|| drawer.revealer.is_child_revealed() && drawer.editor.is_focus());
    assert_eq!(inner.editor.borrow().as_ref().unwrap().note, project);
    assert!(drawer.revealer.is_ancestor(&inner.work.widget));
    let row = task_row(&window, "Measure the light throw").unwrap();
    assert_eq!(row.next_sibling().as_ref(), Some(drawer.revealer.upcast_ref()));
    let action = descendants(&drawer.revealer)
        .into_iter()
        .find(|widget| widget.tooltip_text().as_deref() == Some("Close task editor"))
        .unwrap();
    let bounds = action.compute_bounds(&drawer.editor).unwrap();
    let title = drawer.editor.cursor_rectangle();
    assert!(f64::from(title.y()) < f64::from(bounds.bottom_right().y()));
    assert!(f64::from(title.y() + title.height()) > f64::from(bounds.y()));
    assert!(f64::from(title.x()) < f64::from(bounds.x()));

    let controllers = drawer.editor.observe_controllers();
    let motion = (0..controllers.n_items())
        .find_map(|index| controllers.item(index).and_downcast::<gtk::EventControllerMotion>())
        .unwrap();
    let cursor_at = |x: f64, y: f64| {
        motion.emit_by_name::<()>("motion", &[&x, &y]);
        drawer.editor.cursor().and_then(|cursor| cursor.name()).unwrap()
    };
    let center = bounds.center();
    assert_eq!(cursor_at(f64::from(center.x()), f64::from(center.y())), "pointer");
    assert_eq!(cursor_at(f64::from(title.x()) + 2.0, f64::from(title.y()) + 2.0), "text");

    let ribbon = work_ribbon(&drawer.revealer);
    assert_eq!(date_label(&ribbon, "Scheduled date"), "(2027-01-09)");
    assert_eq!(date_label(&ribbon, "Due date"), "—");
    let chip = descendants(&ribbon)
        .into_iter()
        .find(|widget| widget.has_css_class("zib-work-date"))
        .unwrap();
    let center = chip.compute_bounds(&drawer.editor).unwrap().center();
    assert_eq!(cursor_at(f64::from(center.x()), f64::from(center.y())), "pointer");
    assert!(!descendants(&drawer.revealer).iter().any(|widget| {
        widget.is_visible()
            && widget
                .downcast_ref::<gtk::Label>()
                .is_some_and(|label| label.text() == "Workshop lighting")
    }));
    assert!(descendants(&drawer.revealer).iter().any(|widget| {
        widget.is_visible() && widget.tooltip_text().as_deref() == Some("Move…")
    }));
    editor_keys(&drawer.editor).emit_by_name::<bool>(
        "key-pressed",
        &[&gdk::Key::End, &0u32, &gdk::ModifierType::CONTROL_MASK],
    );
    input(&drawer.editor).emit_by_name::<()>("commit", &[&" Compare readings."]);
    click_work_title(&work_title_button(&window, "Measure the light throw"), 1);
    until(|| !drawer.revealer.is_child_revealed());
    until(|| {
        runtime.block_on(state.note(space, task)).unwrap().body.ends_with("Compare readings.")
    });
    click_work_title(&work_title_button(&window, "Empty task"), 1);
    let hint = || {
        descendants(&drawer.revealer).into_iter().find_map(|child| {
            child.downcast::<gtk::Button>().ok().filter(|button| {
                button.is_mapped() && button.label().as_deref() == Some("Add task notes…")
            })
        })
    };
    until(|| drawer.revealer.is_child_revealed() && hint().is_some());
    let hint = hint().unwrap();
    let bounds = hint.compute_bounds(&drawer.editor).unwrap();
    let hit = drawer
        .editor
        .pick(
            f64::from(bounds.bottom_right().x()) - 8.0,
            f64::from(bounds.center().y()),
            gtk::PickFlags::DEFAULT,
        )
        .unwrap();
    assert!(hit == hint || hit.is_ancestor(&hint));
    hint.emit_clicked();
    assert_eq!(drawer.editor.text().as_deref(), Some("Empty task\n"));
    input(&drawer.editor).emit_by_name::<()>("commit", &[&"First line"]);
    assert_eq!(drawer.editor.text().as_deref(), Some("Empty task\nFirst line"));

    click_work_title(&work_title_button(&window, "Bench setup"), 1);
    until(|| inner.widget.text().as_deref() == Some("Bench setup"));
    let parent = || {
        descendants(&inner.workspace.breadcrumb)
            .into_iter()
            .filter_map(|child| child.downcast::<gtk::Button>().ok())
            .find(|button| button.tooltip_text().as_deref() == Some("Workshop lighting"))
    };
    until(|| parent().is_some());
    parent().unwrap().emit_clicked();
    until(|| task_title(&window, "Measure the light throw").is_some());

    window.open_note_direct(space, task);
    until(|| inner.work.header.is_mapped() && inner.workspace.breadcrumb.is_visible());
    assert!(
        descendants(&inner.workspace.breadcrumb)
            .iter()
            .any(|widget| { widget.tooltip_text().as_deref() == Some("Workshop lighting") })
    );
    assert!(descendants(&inner.work.header).iter().any(|widget| {
        widget.tooltip_text().as_deref() == Some("Open parent · Workshop lighting")
    }));

    window.open_note(space, ordinary);
    until(|| inner.widget.text().as_deref() == Some("Ordinary"));
    assert!(!inner.workspace.breadcrumb.is_visible());
    assert!(!inner.work.header.is_visible());
    assert!(!inner.work.widget.is_visible());
    inner.window.close();
}

#[test]
fn inline_additions_keep_focus_drafts_and_project_context() {
    init_gtk();
    let runtime = crate::app::test_runtime();
    let root = tempfile::tempdir().unwrap();
    let state = runtime.block_on(State::for_test(Dirs::under(root.path()))).unwrap();
    let (space, project) = runtime.block_on(async {
        let space = state.spaces().await[0].0;
        let project = state.create_work(space, "project", "Root", None).await.unwrap();
        (space, project)
    });
    let app = adw::Application::builder()
        .application_id("systems.thoughtfull.Zibaldone.InlineAddTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = Window::new(&app, state.clone());
    present(&window.inner().window.clone().upcast());
    window.open_note(space, project);
    let addition = |placeholder| {
        descendants(&window.inner().work.widget)
            .into_iter()
            .filter_map(|widget| widget.downcast::<gtk::Entry>().ok())
            .find(|entry| entry.placeholder_text().as_deref() == Some(placeholder))
    };
    until(|| work_button(&window, "Add a task").is_some());
    assert!(show_completed_checks(&window.inner().work.filters).is_empty());
    assert!(addition("New task").is_none() && addition("New subproject").is_none());
    assert!(descendants(&window.inner().work.widget).iter().all(|widget| {
        widget
            .downcast_ref::<gtk::Label>()
            .is_none_or(|label| label.text() != "Subprojects" && label.text() != "Tasks")
    }));
    let entry = reveal_work_addition(&window, "Add a task", "New task");
    assert!(runtime.block_on(state.work_tree(space)).unwrap().children(project).is_empty());
    assert!(descendants(&window.inner().work.widget).iter().any(|widget| {
        widget.downcast_ref::<gtk::Label>().is_some_and(|label| label.text() == "Tasks")
    }));
    entry.emit_activate();
    assert!(runtime.block_on(state.work_tree(space)).unwrap().children(project).is_empty());
    entry.set_text("First task");
    entry.emit_activate();
    until(|| task_title(&window, "First task").is_some() && entry.text().is_empty());
    assert_eq!(show_completed_checks(&window.inner().work.filters).len(), 1);
    assert_eq!(entry, addition("New task").unwrap());
    entry.set_text("Second task");
    entry.emit_by_name::<()>("activate", &[]);
    entry.set_text("Keep typing");
    until(|| task_title(&window, "Second task").is_some());
    assert_eq!(entry.text(), "Keep typing");
    entry.set_text("");
    until(|| task_title(&window, "Second task").is_some() && entry.text().is_empty());
    assert!(
        gtk::prelude::RootExt::focus(&window.inner().window)
            .is_some_and(|focus| focus == entry || focus.is_ancestor(&entry))
    );
    entry.set_text("Keep this draft");
    runtime
        .block_on(state.set_work_field(
            space,
            project,
            "due-on",
            Some(Value::Date("2026-12-31".into())),
        ))
        .unwrap();
    window.refresh_work();
    until(|| window.inner().work.tree.borrow().date(project, "due-on").is_some());
    assert_eq!(entry, addition("New task").unwrap());
    assert_eq!(entry.text(), "Keep this draft");
    let project_entry = reveal_work_addition(&window, "Add a subproject", "New subproject");
    let tree = runtime.block_on(state.work_tree(space)).unwrap();
    assert!(
        tree.children(project)
            .into_iter()
            .all(|id| tree.items[&id].note.type_name == zib_core::schema::TASK)
    );
    project_entry.set_text("Subproject *title*");
    project_entry.emit_activate();
    until(|| {
        task_title(&window, "Subproject *title*").is_some() && project_entry.text().is_empty()
    });
    assert_eq!(project_entry, addition("New subproject").unwrap());
    let work = &window.inner().work.widget;
    until(|| {
        project_entry.width() > 0
            && entry.width() > 0
            && project_entry.compute_bounds(work).zip(entry.compute_bounds(work)).is_some_and(
                |(project, task)| {
                    (project.x() - task.x()).abs() < 1.0
                        && (project.width() - task.width()).abs() < 1.0
                },
            )
    });
    assert_eq!(project_entry.height(), entry.height());
    for (title, input) in [("First task", &entry), ("Subproject *title*", &project_entry)] {
        let row = task_row(&window, title).unwrap();
        let grid = row.first_child().and_downcast::<gtk::Grid>().unwrap();
        let heading = grid.child_at(1, 0).unwrap();
        until(|| heading.width() > 0);
        let square = heading.first_child().unwrap().first_child().unwrap();
        let square = square.compute_bounds(work).unwrap();
        let text = input.delegate().and_downcast::<gtk::Text>().unwrap();
        let (cursor, _) = text.compute_cursor_extents(0);
        let cursor = gtk::graphene::Point::new(cursor.x(), cursor.y());
        let text_start = text.compute_point(work, &cursor).unwrap();
        let heading = heading.compute_bounds(work).unwrap();
        let input = input.compute_bounds(work).unwrap();
        assert!((input.x() - heading.x()).abs() < 1.0, "{title}: heading is out of alignment");
        assert!((input.width() - heading.width()).abs() < 1.0, "{title}: widths differ");
        assert!((text_start.x() - square.x()).abs() < 1.0, "{title}: text is out of alignment");
    }
    assert_eq!(window.inner().editor.borrow().as_ref().unwrap().note, project);
    assert!(window.inner().window.visible_dialog().is_none());
    let tree = runtime.block_on(state.work_tree(space)).unwrap();
    assert_eq!(tree.children(project).len(), 3);
    for id in tree.children(project) {
        assert_eq!(tree.items[&id].parent, Some(project));
        assert!(tree.items[&id].explicit_date("due-on").is_none());
    }
    for id in tree.children(project) {
        runtime.block_on(state.delete_note(space, id)).unwrap();
    }
    window.space_changed(space);
    until(|| window.inner().work.tree.borrow().children(project).is_empty());
    assert!(show_completed_checks(&window.inner().work.filters).is_empty());
    assert!(work_button(&window, "Add a task").is_some());
    assert!(work_button(&window, "Add a subproject").is_some());
    assert!(addition("New task").is_none() && addition("New subproject").is_none());
    for (action, kind) in [("win.new-project", "project"), ("win.new-task", "task")] {
        WidgetExt::activate_action(&window.inner().window, action, None).unwrap();
        if kind == "project" {
            until(|| window.inner().window.visible_dialog().is_some());
            let dialog =
                window.inner().window.visible_dialog().and_downcast::<adw::AlertDialog>().unwrap();
            let name = descendants(&dialog)
                .into_iter()
                .find_map(|widget| widget.downcast::<gtk::Entry>().ok())
                .unwrap();
            name.set_text("New project");
            let create = descendants(&dialog)
                .into_iter()
                .filter_map(|widget| widget.downcast::<gtk::Button>().ok())
                .find(|button| button.label().as_deref() == Some("Create project"))
                .unwrap();
            create.emit_clicked();
        }
        until(|| {
            window.inner().editor.borrow().as_ref().is_some_and(|e| e.type_name == kind)
                && window.inner().widget.text().is_some_and(|text| {
                    if kind == "project" {
                        text.starts_with("# New project")
                    } else {
                        text.is_empty()
                    }
                })
                && window.inner().widget.is_focus()
        });
        assert!(window.inner().window.visible_dialog().is_none());
    }
    window.inner().window.destroy();
}

#[test]
fn work_rows_align_details_and_offer_project_actions_in_a_context_menu() {
    init_gtk();
    let runtime = crate::app::test_runtime();
    let root = tempfile::tempdir().unwrap();
    let state = runtime.block_on(State::for_test(Dirs::under(root.path()))).unwrap();
    let (space, project, subproject, task, done) = runtime.block_on(async {
        let space = state.spaces().await[0].0;
        let project = state.create_work(space, "project", "Root", None).await.unwrap();
        let subproject = state
            .create_work(
                space,
                "project",
                "# Subproject\n\nKeep these design notes.",
                Some(project),
            )
            .await
            .unwrap();
        let task = state.create_work(space, "task", "Task", Some(project)).await.unwrap();
        let done = state.create_work(space, "task", "Finished", Some(project)).await.unwrap();
        state
            .set_work_field(space, done, "completed-on", Some(Value::Date(zib_core::work::today())))
            .await
            .unwrap();
        state
            .set_work_field(space, project, "scheduled-on", Some(Value::Date("2026-11-01".into())))
            .await
            .unwrap();
        state
            .set_work_field(space, project, "due-on", Some(Value::Date("2026-12-01".into())))
            .await
            .unwrap();
        state
            .set_work_status(space, project, Some("waiting".into()), "Reply".into())
            .await
            .unwrap();
        (space, project, subproject, task, done)
    });
    let app = adw::Application::builder()
        .application_id("systems.thoughtfull.Zibaldone.WorkRowTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = Window::new(&app, state.clone());
    present(&window.inner().window.clone().upcast());
    window.open_note(space, done);
    until(|| task_title(&window, "Finished").is_some());
    assert_eq!(window.inner().editor.borrow().as_ref().unwrap().note, project);
    let entry = task_title(&window, "Task").unwrap();
    let view = entry.parent().unwrap().downcast::<gtk::Stack>().unwrap();
    assert_eq!(view.visible_child_name().as_deref(), Some("label"));
    assert!(!entry.is_mapped());
    let finished = task_title(&window, "Finished")
        .unwrap()
        .parent()
        .unwrap()
        .downcast::<gtk::Stack>()
        .unwrap();
    let button = finished.child_by_name("label").unwrap().downcast::<gtk::Button>().unwrap();
    assert!(!button.child().unwrap().has_css_class("dim-label"));
    assert!(task_row(&window, "Finished").unwrap().has_css_class("dim-label"));
    let row = task_row(&window, "Task").unwrap();
    let grid = row.first_child().unwrap().downcast::<gtk::Grid>().unwrap();
    let details = grid.child_at(1, 1).unwrap().last_child().unwrap();
    until(|| grid.width() > 0 && details.height() > 0);
    let title = view.compute_bounds(&grid).unwrap();
    let title_text = work_title_button(&window, "Task").child().unwrap();
    let title_text = title_text.compute_bounds(&grid).unwrap();
    let details = details.compute_bounds(&grid).unwrap();
    let expander = grid.child_at(0, 0).unwrap().compute_bounds(&grid).unwrap();
    assert!((title_text.x() - details.x()).abs() < 1.0);
    assert!(details.y() >= title.y() + title.height());
    assert!((expander.center().y() - title.center().y()).abs() < 1.0);
    assert!((f64::from(title.x() + title.width()) - f64::from(grid.width())).abs() < 1.0);
    let popup = work_popup(&row, "Work status");
    assert_eq!(menu_labels(&popup), ["Inherited", "Someday", "Maybe", "Waiting…", "Clear"]);
    popup.popdown();
    until(|| !popup.is_mapped());
    let popup = work_popup(&row, "Scheduled date");
    let date =
        descendants(&popup).into_iter().find_map(|w| w.downcast::<gtk::Entry>().ok()).unwrap();
    date.set_text("2026-11-03");
    date.emit_by_name::<()>("activate", &[]);
    until(|| {
        window
            .inner()
            .work
            .tree
            .borrow()
            .date(task, "scheduled-on")
            .is_some_and(|date| date.source == task)
    });
    let project_row = task_row(&window, "Subproject").unwrap();
    let project_menu = work_context_menu(&project_row);
    assert_eq!(window.inner().editor.borrow().as_ref().unwrap().note, project);
    let labels = menu_labels(&project_menu);
    assert_eq!(
        labels,
        [
            "Inherited",
            "Someday",
            "Maybe",
            "Waiting…",
            "Clear",
            "Move…",
            "Rename…",
            "Archive",
            "Delete project…"
        ]
    );
    assert!(menu_item(&project_menu, "Maybe").unwrap().activate());
    until(|| {
        let status = window.inner().work.tree.borrow().status(subproject);
        status.is_some_and(|status| status.value == "maybe")
    });
    let project_row = task_row(&window, "Subproject").unwrap();
    until(|| project_row.is_mapped() && project_row.width() > 0);
    assert!(work_title_button(&window, "Subproject").grab_focus());
    let controllers = project_row.observe_controllers();
    let keys = (0..controllers.n_items())
        .find_map(|i| controllers.item(i).and_downcast::<gtk::EventControllerKey>())
        .unwrap();
    assert!(keys.emit_by_name::<bool>(
        "key-pressed",
        &[&gdk::Key::F10, &0u32, &gdk::ModifierType::SHIFT_MASK],
    ));
    let project_menu = project_row.last_child().and_downcast::<gtk::Popover>().unwrap();
    until(|| project_menu.is_mapped());
    assert!(menu_item(&project_menu, "Rename…").unwrap().activate());
    let project_entry = task_title(&window, "Subproject").unwrap();
    until(|| {
        gtk::prelude::RootExt::focus(&window.inner().window)
            .is_some_and(|focus| focus.is_ancestor(&project_entry))
    });
    project_entry.set_text("Renamed project");
    project_entry.emit_by_name::<()>("activate", &[]);
    until(|| window.inner().work.tree.borrow().items[&subproject].title == "Renamed project");
    until(|| {
        project_entry
            .parent()
            .unwrap()
            .downcast::<gtk::Stack>()
            .unwrap()
            .visible_child_name()
            .as_deref()
            == Some("label")
    });
    assert!(
        runtime
            .block_on(state.note(space, subproject))
            .unwrap()
            .body
            .ends_with("Keep these design notes.")
    );
    click_work_title(&work_title_button(&window, "Renamed project"), 1);
    until(|| window.inner().editor.borrow().as_ref().is_some_and(|e| e.note == subproject));
    window.close_editor();
    runtime.block_on(state.finish());
    window.inner().window.destroy();
}

fn check_work_column_alignment(window: &Window, row: &gtk::Widget) {
    let grid = row.first_child().unwrap().downcast::<gtk::Grid>().unwrap();
    let expander = grid.child_at(0, 0).unwrap();
    let arrow = expander.first_child().unwrap();
    let heading = grid.child_at(1, 0).unwrap();
    let check = heading.first_child().unwrap();
    let title = heading.last_child().unwrap().downcast::<gtk::Stack>().unwrap();
    let button = title.visible_child().unwrap();
    let title = button.first_child().unwrap();
    let indicator = check.first_child().unwrap();
    let work = &window.inner().work.widget;
    let filter = show_completed_checks(&window.inner().work.filters).pop().unwrap();
    let filter_label = filter.last_child().unwrap();
    let geometry = |button: &gtk::Widget, label: &gtk::Widget| {
        let indicator = button.first_child().unwrap().compute_bounds(work).unwrap();
        let bounds = label.compute_bounds(work).unwrap();
        let label = label.downcast_ref::<gtk::Label>().unwrap();
        let (x, y) = label.layout_offsets();
        let gap = f64::from(bounds.x() - indicator.x() - indicator.width()) + f64::from(x);
        let rise = f64::from(bounds.y() - indicator.center().y())
            + f64::from(y)
            + f64::from(label.layout().baseline()) / f64::from(gtk::pango::SCALE);
        (gap, rise)
    };
    let settings = gtk::Settings::default().unwrap();
    for font in ["Adwaita Sans 11", "Adwaita Sans 16", "Adwaita Sans 11"] {
        settings.set_gtk_font_name(Some(font));
        present(&window.inner().window.clone().upcast());
        let (_, rise) = geometry(&check, &title);
        let (filter_gap, filter_rise) = geometry(filter.upcast_ref(), &filter_label);
        let heading_bounds = heading.compute_bounds(work).unwrap();
        let button_bounds = button.compute_bounds(work).unwrap();
        let title_bounds = title.compute_bounds(work).unwrap();
        let check_bounds = check.compute_bounds(work).unwrap();
        let square = indicator.compute_bounds(work).unwrap();
        let expand_bounds = expander.compute_bounds(work).unwrap();
        let arrow_bounds = arrow.compute_bounds(work).unwrap();
        let right = |rect: gtk::graphene::Rect| rect.x() + rect.width();
        let column_padding = (filter_gap - 2.0).max(3.0);
        let midpoint = (right(arrow_bounds) + square.x()) / 2.0;
        assert!((heading_bounds.x() - midpoint).abs() <= 0.5);
        assert!((heading_bounds.x() - right(expand_bounds)).abs() <= 0.5);
        assert!((right(check_bounds) - button_bounds.x()).abs() <= 0.5);
        assert!((right(heading_bounds) - right(button_bounds)).abs() <= 0.5);
        let expander_padding = f64::from(right(expand_bounds) - right(arrow_bounds));
        let checkbox_padding = f64::from(right(check_bounds) - right(square));
        let title_padding = f64::from(title_bounds.x() - button_bounds.x());
        assert!((expander_padding - column_padding).abs() <= 0.5, "expander padding at {font}");
        assert!((checkbox_padding + title_padding - column_padding).abs() <= 0.5);
        assert!((checkbox_padding - title_padding).abs() <= 1.0);
        assert!(f64::from(arrow_bounds.y() - expand_bounds.y()) < column_padding);
        assert!((rise - filter_rise).abs() <= 0.5, "rise at {font}: {rise} vs. {filter_rise}");
    }
}

#[test]
fn results_show_type_details_breadcrumbs_and_all_passages_and_edit_the_correct_space() {
    init_gtk();
    let runtime = crate::app::test_runtime();
    let root = tempfile::tempdir().unwrap();
    let state = runtime.block_on(State::for_test(Dirs::under(root.path()))).unwrap();
    let (space, project, task, note, other, elsewhere) = runtime.block_on(async {
        let space = state.spaces().await[0].0;
        let project = state.create_work(space, "project", "Root project", None).await.unwrap();
        let body =
            format!("# Task\n\nneedle first passage {} needle last passage", "gap ".repeat(40));
        let task = state.create_work(space, "task", &body, Some(project)).await.unwrap();
        let note = state.create_note(space, "# Ordinary note\n\nneedle in a note").await.unwrap();
        state
            .set_work_status(space, project, Some("waiting".into()), "Reply".into())
            .await
            .unwrap();
        state
            .set_work_field(space, project, "scheduled-on", Some(Value::Date("2026-11-01".into())))
            .await
            .unwrap();
        state
            .set_work_field(space, project, "due-on", Some(Value::Date("2026-12-01".into())))
            .await
            .unwrap();
        let other = state.create_space("Other space").await.unwrap();
        let elsewhere = state
            .create_work(other, "task", "# Elsewhere\n\nneedle elsewhere", None)
            .await
            .unwrap();
        state.set_work_status(other, elsewhere, Some("maybe".into()), String::new()).await.unwrap();
        for (field, value) in [("due-on", "2026-11-27"), ("scheduled-on", "2026-11-19")] {
            state
                .set_work_field(other, elsewhere, field, Some(Value::Date(value.into())))
                .await
                .unwrap();
        }
        (space, project, task, note, other, elsewhere)
    });
    let app = adw::Application::builder()
        .application_id("systems.thoughtfull.Zibaldone.ResultLayoutTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = Window::new(&app, state.clone());
    present(&window.inner().window.clone().upcast());
    window.open_note(space, project);
    until(|| task_title(&window, "Task").is_some());
    window.inner().sidebar_split.set_show_sidebar(true);
    window.inner().search.buffer().set_text("needle");
    until(|| window.inner().rows.borrow().len() == 3);
    let result = |id| {
        let index = window.inner().rows.borrow().iter().position(|(_, note)| *note == id).unwrap();
        window.inner().list.row_at_index(i32::try_from(index).unwrap()).unwrap()
    };
    let row = result(task);
    let content = row.child().unwrap();
    let heading = content.first_child().unwrap();
    let pill = heading.last_child().unwrap().downcast::<gtk::Label>().unwrap();
    assert_eq!(pill.text(), "task");
    assert!(pill.has_css_class("zib-type-pill"));
    assert_eq!(
        result(note)
            .child()
            .unwrap()
            .first_child()
            .unwrap()
            .last_child()
            .unwrap()
            .downcast::<gtk::Label>()
            .unwrap()
            .text(),
        "note"
    );
    let details = heading.next_sibling().unwrap();
    assert!(descendants(&details).iter().any(|widget| {
        widget
            .downcast_ref::<gtk::Label>()
            .is_some_and(|label| label.text() == "Waiting for: Reply")
    }));
    let path = details.next_sibling().unwrap();
    assert!(path.has_css_class("zib-result-path"));
    assert!(path.clone().downcast::<gtk::Label>().unwrap().text().contains("Root project"));
    let snippets: Vec<_> =
        descendants(&row).into_iter().filter(|w| w.has_css_class("zib-result-snippet")).collect();
    assert_eq!(snippets.len(), 2);
    until(|| row.width() > 0 && path.height() > 0);
    for snippet in snippets {
        let position = snippet.compute_bounds(&row).unwrap();
        let breadcrumb = path.compute_bounds(&row).unwrap();
        assert!(position.x() > breadcrumb.x());
        assert!(position.y() >= breadcrumb.y() + breadcrumb.height());
    }
    let controls =
        result(elsewhere).child().unwrap().first_child().unwrap().next_sibling().unwrap();
    // Force the due date to wrap; its width must not widen the status on the first line.
    let status = controls.first_child().unwrap();
    let scheduled = status.next_sibling().unwrap();
    let due = scheduled.next_sibling().unwrap();
    let width = status.measure(gtk::Orientation::Horizontal, -1).1
        + scheduled.measure(gtk::Orientation::Horizontal, -1).1
        + 4;
    let measured = controls.measure(gtk::Orientation::Vertical, width).1;
    controls.allocate(width, measured, -1, None);
    let status = status.compute_bounds(&controls).unwrap();
    let scheduled = scheduled.compute_bounds(&controls).unwrap();
    let due = due.compute_bounds(&controls).unwrap();
    assert!((scheduled.x() - status.x() - status.width() - 4.0).abs() <= 1.0);
    assert!(due.y() > status.y());
    let popup = work_popup(&result(elsewhere), "Work status");
    assert!(menu_item(&popup, "Clear").is_none());
    assert!(menu_item(&popup, "Inherited").unwrap().activate());
    until(|| runtime.block_on(state.work_tree(other)).unwrap().status(elsewhere).is_none());
    until(|| !popup.is_mapped());
    assert_eq!(
        runtime.block_on(state.work_tree(space)).unwrap().status(task).unwrap().value,
        "waiting"
    );
    assert_eq!(window.inner().editor.borrow().as_ref().unwrap().note, project);
    window.close_editor();
    runtime.block_on(state.finish());
    window.inner().window.destroy();
}

#[test]
fn search_sidebar_resizes_collapses_and_restores_machine_layout() {
    use zib_core::store::SidebarLayout;

    init_gtk();
    let runtime = crate::app::test_runtime();
    let root = tempfile::tempdir().unwrap();
    let dirs = Dirs::under(root.path());
    let state = runtime.block_on(State::for_test(dirs.clone())).unwrap();
    let app = adw::Application::builder()
        .application_id("systems.thoughtfull.Zibaldone.SearchPaneTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = Window::new(&app, state.clone());
    present(&window.inner().window.clone().upcast());
    let flush = |window: &Window| {
        let done = Rc::new(Cell::new(false));
        let (w, finished) = (window.clone(), done.clone());
        glib::spawn_future_local(async move {
            w.finish_search_pane().await;
            finished.set(true);
        });
        until(|| done.get());
    };
    flush(&window);
    let pane = &window.inner().sidebar_split;
    assert!(!pane.shows_sidebar());
    pane.set_show_sidebar(true);
    let sidebar = pane.widget.start_child().unwrap();
    let content = pane.widget.end_child().unwrap();
    let sidebar_min = sidebar.measure(gtk::Orientation::Horizontal, -1).0;
    pane.widget.set_position(101);
    until(|| pane.widget.position() >= sidebar_min);
    assert!(pane.shows_sidebar());
    assert!(sidebar.compute_bounds(&pane.widget).unwrap().x() >= 0.0);
    let content_min = content.measure(gtk::Orientation::Horizontal, -1).0;
    pane.widget.set_position(i32::MAX);
    until(|| {
        pane.widget.position() <= pane.widget.max_position() && content.width() >= content_min
    });
    let bounds = content.compute_bounds(&pane.widget).unwrap();
    assert!(f64::from(bounds.x() + bounds.width()) <= f64::from(pane.widget.width()));
    window.inner().search.buffer().set_text("garden AND @type=note");
    pane.widget.set_position(460);
    flush(&window);
    assert_eq!(
        runtime.block_on(state.search_sidebar()),
        Some(SidebarLayout { visible: true, width: 460 })
    );
    pane.widget.set_position(140);
    pane.widget.set_position(90);
    assert!(!pane.shows_sidebar());
    flush(&window);
    assert_eq!(
        runtime.block_on(state.search_sidebar()),
        Some(SidebarLayout { visible: false, width: 460 })
    );
    pane.set_show_sidebar(true);
    assert_eq!(pane.widget.position(), 460);
    assert_eq!(window.search_definition().query, "garden AND @type=note");
    pane.widget.set_position(480);
    window.inner().window.close();
    flush(&window);
    assert_eq!(runtime.block_on(state.search_sidebar()).unwrap().width, 480);
    pane.set_show_sidebar(false);
    flush(&window);
    window.inner().window.destroy();
    let reopened = runtime.block_on(State::for_test(dirs)).unwrap();
    let next = Window::new(&app, reopened);
    flush(&next);
    assert!(!next.inner().sidebar_split.shows_sidebar());
    next.toggle_search();
    assert_eq!(next.inner().sidebar_split.widget.position(), 480);
    flush(&next);
    next.inner().window.destroy();
    let pending = Window::new(&app, next.inner().state.clone());
    assert!(!pending.inner().sidebar_split.shows_sidebar());
    pending.toggle_search();
    flush(&pending);
    assert!(pending.inner().sidebar_split.shows_sidebar());
    assert_eq!(pending.inner().sidebar_split.widget.position(), 480);
    flush(&pending);
    pending.inner().window.destroy();
}

#[test]
fn task_rows_and_results_share_completion_and_inherited_due_emphasis() {
    init_gtk();
    let runtime = crate::app::test_runtime();
    let root = tempfile::tempdir().unwrap();
    let state = runtime.block_on(State::for_test(Dirs::under(root.path()))).unwrap();
    let (space, project, open, overdue, completed, soon) = runtime.block_on(async {
        let space = state.spaces().await[0].0;
        let project = state.create_work(space, "project", "Project", None).await.unwrap();
        let open = state.create_work(space, "task", "Open", Some(project)).await.unwrap();
        let overdue = state.create_work(space, "task", "Overdue", Some(project)).await.unwrap();
        let completed = state.create_work(space, "task", "Completed", Some(project)).await.unwrap();
        let soon = state.create_work(space, "task", "Soon", Some(project)).await.unwrap();
        for field in ["due-on", "scheduled-on"] {
            state
                .set_work_field(space, project, field, Some(Value::Date(zib_core::work::today())))
                .await
                .unwrap();
        }
        state.set_work_status(space, project, Some("maybe".into()), String::new()).await.unwrap();
        state
            .set_work_field(space, open, "due-on", Some(Value::Date("9999-12-31".into())))
            .await
            .unwrap();
        for note in [overdue, completed] {
            state
                .set_work_field(space, note, "due-on", Some(Value::Date("0001-01-01".into())))
                .await
                .unwrap();
        }
        state
            .set_work_field(
                space,
                completed,
                "completed-on",
                Some(Value::Date(zib_core::work::today())),
            )
            .await
            .unwrap();
        (space, project, open, overdue, completed, soon)
    });
    let app = adw::Application::builder()
        .application_id("systems.thoughtfull.Zibaldone.ResultEmphasisTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = Window::new(&app, state.clone());
    present(&window.inner().window.clone().upcast());
    window.inner().sidebar_split.set_show_sidebar(true);
    window.inner().search.buffer().set_text("@type=task");
    window.open_note(space, completed);
    until(|| window.inner().rows.borrow().len() == 4 && task_row(&window, "Completed").is_some());
    let row = |note| {
        let index = window.inner().rows.borrow().iter().position(|(_, id)| *id == note).unwrap();
        window.inner().list.row_at_index(i32::try_from(index).unwrap()).unwrap()
    };
    let bold = |widget: &gtk::Widget| {
        widget.pango_context().font_description().unwrap().weight() == gtk::pango::Weight::Bold
    };
    let provider = gtk::CssProvider::new();
    provider.load_from_string("label.zib-test-accent { color: var(--accent-bg-color); }");
    gtk::style_context_add_provider_for_display(
        &gtk::gdk::Display::default().unwrap(),
        &provider,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
    let mut accent = None;
    for (id, title, class) in [
        (completed, "Completed", "dim-label"),
        (open, "Open", ""),
        (overdue, "Overdue", "zib-work-overdue"),
        (soon, "Soon", "zib-work-warning"),
    ] {
        let work = task_row(&window, title).unwrap();
        let result = row(id);
        for candidate in ["dim-label", "zib-work-overdue", "zib-work-warning"] {
            assert_eq!(work.has_css_class(candidate), candidate == class, "{title}");
            assert_eq!(result.has_css_class(candidate), candidate == class, "{title}");
        }
        let grid = work.first_child().unwrap().downcast::<gtk::Grid>().unwrap();
        let heading = grid.child_at(1, 0).unwrap();
        let view = heading.last_child().unwrap().downcast::<gtk::Stack>().unwrap();
        let button = view.visible_child().unwrap().downcast::<gtk::Button>().unwrap();
        let title = button.child().unwrap();
        let details = grid.child_at(1, 1).unwrap().last_child().unwrap();
        until(|| details.height() > 0);
        assert_eq!(title.color(), work.color(), "title must share the row emphasis");
        let urgent = matches!(class, "zib-work-overdue" | "zib-work-warning");
        assert_eq!(bold(&title), urgent, "urgent task titles must be bold");
        let result_title = result.child().unwrap().first_child().unwrap().first_child().unwrap();
        assert_eq!(bold(&result_title), urgent, "search results must share the same weight");
        for control in std::iter::successors(details.first_child(), WidgetExt::next_sibling) {
            let content = control.downcast::<gtk::MenuButton>().unwrap().child().unwrap();
            let label =
                descendants(&content).into_iter().find(|widget| widget.is::<gtk::Label>()).unwrap();
            assert_eq!(label.color(), title.color(), "title and metadata must share emphasis");
            assert!(!bold(&label), "task details must keep normal weight");
        }
        assert!(!title.has_css_class("dim-label"), "don't dim completed titles twice");
        for parent in [work, result.upcast()] {
            let color = picker_accent(&parent);
            assert_eq!(*accent.get_or_insert(color), color, "menu accents must ignore urgency");
        }
    }
    let manager = adw::StyleManager::default();
    let original = manager.color_scheme();
    // Switch back to light to check updates in both directions without rebuilding the rows.
    for (scheme, color) in [
        (adw::ColorScheme::ForceLight, "#d6a400"),
        (adw::ColorScheme::ForceDark, "#ffc300"),
        (adw::ColorScheme::ForceLight, "#d6a400"),
    ] {
        manager.set_color_scheme(scheme);
        let expected = gtk::gdk::RGBA::parse(color).unwrap();
        until(|| {
            row(soon).color() == expected && task_row(&window, "Soon").unwrap().color() == expected
        });
    }
    manager.set_color_scheme(original);
    runtime.block_on(state.set_work_field(space, completed, "completed-on", None)).unwrap();
    window.space_changed(space);
    until(|| {
        !row(completed).has_css_class("dim-label")
            && task_row(&window, "Completed")
                .is_some_and(|task| task.has_css_class("zib-work-overdue"))
    });
    assert!(row(completed).has_css_class("zib-work-overdue"));
    runtime.block_on(state.set_work_field(space, project, "due-on", None)).unwrap();
    window.space_changed(space);
    until(|| !row(soon).has_css_class("zib-work-warning"));
    until(|| task_row(&window, "Soon").is_some_and(|task| !task.has_css_class("zib-work-warning")));
    window.close_editor();
    runtime.block_on(state.finish());
    window.inner().window.destroy();
}

#[test]
fn remote_title_changes_preserve_dirty_inline_drafts() {
    init_gtk();
    let runtime = crate::app::test_runtime();
    let root = tempfile::tempdir().unwrap();
    let state = runtime.block_on(State::for_test(Dirs::under(root.path()))).unwrap();
    let (space, project, task) = runtime.block_on(async {
        let space = state.spaces().await[0].0;
        let project = state.create_work(space, "project", "Project", None).await.unwrap();
        let task = state.create_work(space, "task", "Task", Some(project)).await.unwrap();
        (space, project, task)
    });
    let app = adw::Application::builder()
        .application_id("systems.thoughtfull.Zibaldone.TitleSyncTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = Window::new(&app, state.clone());
    window.open_note(space, task);
    until(|| task_title(&window, "Task").is_some());
    let entry = edit_title(&window, "Task");
    entry.set_text("My draft");
    runtime.block_on(async {
        let document = state.node.spaces().lock().await.get(&space).cloned().unwrap();
        let mut document = document.lock().await;
        let mut remote =
            zib_core::Space::open(&document.snapshot().unwrap(), Id::generate()).unwrap();
        remote.set_body(task, "Remote title\n\nRemote notes").unwrap();
        remote.commit();
        document.import_checked(&remote.snapshot().unwrap()).unwrap();
    });
    window.live_event(space, project, LiveEvent::Changed { machine: Id::generate() });
    until(|| window.inner().work.tree.borrow().items[&task].title == "Remote title");
    assert_eq!(entry.text(), "My draft");
    entry.emit_by_name::<()>("activate", &[]);
    until(|| entry.has_css_class("error"));
    assert_eq!(
        runtime.block_on(state.work_tree(space)).unwrap().items[&task].note.body,
        "Remote title\n\nRemote notes"
    );
    let keys = entry.observe_controllers();
    let keys = (0..keys.n_items())
        .filter_map(|i| keys.item(i)?.downcast::<gtk::EventControllerKey>().ok())
        .next()
        .unwrap();
    keys.emit_by_name::<bool>(
        "key-pressed",
        &[&gdk::Key::Escape, &0u32, &gdk::ModifierType::empty()],
    );
    assert_eq!(entry.text(), "Remote title");
    window.close_editor();
    runtime.block_on(state.finish());
    window.inner().window.destroy();
}

#[track_caller]
fn work_context_menu(row: &gtk::Widget) -> gtk::Popover {
    until(|| row.is_mapped() && row.width() > 0 && row.height() > 0);
    assert!(!descendants(row).iter().any(|widget| {
        widget
            .downcast_ref::<gtk::MenuButton>()
            .is_some_and(|button| button.icon_name().as_deref() == Some("view-more-symbolic"))
    }));
    let controllers = row.observe_controllers();
    let clicks = (0..controllers.n_items())
        .filter_map(|i| controllers.item(i).and_downcast::<gtk::GestureClick>())
        .find(|click| click.button() == gdk::BUTTON_SECONDARY)
        .unwrap();
    clicks.emit_by_name::<()>("pressed", &[&1i32, &36.0_f64, &12.0_f64]);
    let popup = row.last_child().and_downcast::<gtk::Popover>().unwrap();
    until(|| popup.is_mapped());
    assert_eq!(popup.pointing_to(), (true, gdk::Rectangle::new(36, 12, 1, 1)));
    popup
}

#[track_caller]
fn work_popup(parent: &impl IsA<gtk::Widget>, tooltip: &str) -> gtk::Popover {
    let mut button = None;
    // A second refresh can replace a row before its first allocation. Follow the mapped control.
    until(|| {
        button = descendants(parent)
            .into_iter()
            .filter_map(|widget| widget.downcast::<gtk::MenuButton>().ok())
            .find(|button| {
                button.tooltip_text().is_some_and(|text| text.starts_with(tooltip))
                    && button.is_mapped()
                    && button.width() > 0
                    && button.height() > 0
            });
        button.is_some()
    });
    let button = button.unwrap();
    button.popup();
    let popup = button.popover().unwrap();
    until(|| popup.is_mapped());
    popup
}

fn picker_row_metrics(popup: &gtk::Popover) -> (i32, f32, f32) {
    let mut row = None;
    until(|| {
        row = descendants(popup)
            .into_iter()
            .filter_map(|widget| widget.downcast::<gtk::ListBoxRow>().ok())
            .find(|row| row.is_mapped() && row.width() > 0 && row.height() > 0);
        row.is_some()
    });
    let row = row.unwrap();
    let label = row.child().unwrap();
    let bounds = label.compute_bounds(&row).unwrap();
    (row.measure(gtk::Orientation::Vertical, row.width()).1, bounds.x(), bounds.y())
}

fn picker_accent(parent: &gtk::Widget) -> gtk::gdk::RGBA {
    let popup = work_popup(parent, "Scheduled date");
    let entry = descendants(&popup)
        .into_iter()
        .find_map(|widget| widget.downcast::<gtk::Entry>().ok())
        .unwrap();
    let probe = gtk::Label::new(Some("Accent"));
    probe.add_css_class("zib-test-accent");
    entry.parent().unwrap().downcast::<gtk::Box>().unwrap().append(&probe);
    until(|| probe.is_mapped());
    let color = probe.color();
    popup.popdown();
    until(|| !popup.is_mapped());
    color
}

fn click_calendar(calendar: &gtk::Calendar, target: &gtk::Widget) {
    until(|| target.width() > 0 && target.height() > 0);
    let bounds = target.compute_bounds(calendar).unwrap();
    let x = f64::from(bounds.x() + bounds.width() / 2.0);
    let y = f64::from(bounds.y() + bounds.height() / 2.0);
    let model = calendar.observe_controllers();
    let gestures: Vec<_> = (0..model.n_items())
        .filter_map(|i| model.item(i)?.downcast::<gtk::GestureClick>().ok())
        .collect();
    // Dispatch capture before GTK's native selection handler, as a real pointer event does.
    for phase in [gtk::PropagationPhase::Capture, gtk::PropagationPhase::Bubble] {
        for gesture in gestures.iter().filter(|gesture| gesture.propagation_phase() == phase) {
            gesture.emit_by_name::<()>("pressed", &[&1i32, &x, &y]);
        }
    }
    for gesture in &gestures {
        gesture.emit_by_name::<()>("released", &[&1i32, &x, &y]);
    }
}

fn menu_item(popup: &gtk::Popover, label: &str) -> Option<gtk::Widget> {
    descendants(popup).into_iter().find(|widget| {
        widget.accessible_role() == gtk::AccessibleRole::MenuItem
            && widget.is_mapped()
            && descendants(widget).iter().any(|child| {
                child.downcast_ref::<gtk::Label>().is_some_and(|text| text.text() == label)
            })
    })
}

fn has_action_label(menu: &gtk::MenuButton, label: &str) -> bool {
    fn contains(model: &gio::MenuModel, label: &str) -> bool {
        (0..model.n_items()).any(|i| {
            model.item_attribute_value(i, "label", None).is_some_and(|v| v.str() == Some(label))
                || ["section", "submenu"]
                    .into_iter()
                    .filter_map(|key| model.item_link(i, key))
                    .any(|nested| contains(&nested, label))
        })
    }

    menu.menu_model().is_some_and(|model| contains(&model, label))
}

fn menu_labels(popup: &gtk::Popover) -> Vec<String> {
    let model = popup.downcast_ref::<gtk::PopoverMenu>().unwrap().menu_model().unwrap();
    (0..model.n_items())
        .map(|i| model.item_attribute_value(i, "label", None).unwrap().str().unwrap().to_owned())
        .collect()
}

fn subproject_row(window: &Window, title: &str) -> Option<gtk::Widget> {
    task_row(window, title)
}

#[test]
fn work_expanders_close_when_completed_children_are_hidden() {
    init_gtk();
    let runtime = crate::app::test_runtime();
    let root = tempfile::tempdir().unwrap();
    let state = runtime.block_on(State::for_test(Dirs::under(root.path()))).unwrap();
    let branches = [("project", "Subproject", "Completed project"), ("task", "Task", "Done task")];
    let (space, project) = runtime.block_on(async {
        let space = state.spaces().await[0].0;
        let project = state.create_work(space, "project", "Root", None).await.unwrap();
        for (kind, parent, child) in branches {
            let parent = state.create_work(space, kind, parent, Some(project)).await.unwrap();
            let child = state.create_work(space, kind, child, Some(parent)).await.unwrap();
            let date = Value::Date(zib_core::work::today());
            state.set_work_field(space, child, "completed-on", Some(date)).await.unwrap();
        }
        (space, project)
    });
    let app = adw::Application::builder()
        .application_id("systems.thoughtfull.Zibaldone.FilteredExpanderTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = Window::new(&app, state);
    present(&window.inner().window.clone().upcast());
    window.open_note(space, project);
    until(|| branches.iter().all(|(_, parent, _)| task_row(&window, parent).is_some()));

    let inner = window.inner();
    let filter = || show_completed_checks(&inner.work.filters).pop().unwrap();
    let heading = inner.work.widget.first_child().and_downcast::<gtk::Label>().unwrap();
    assert_eq!(heading.text(), "Subprojects");
    let checkbox = filter();
    until(|| heading.width() > 0 && checkbox.width() > 0);
    let content = inner.widget.parent().unwrap();
    let heading = heading.compute_bounds(&content).unwrap();
    let checkbox = checkbox.compute_bounds(&content).unwrap();
    assert!((heading.x() + heading.width() - checkbox.x() - checkbox.width()).abs() < 1.0);
    assert!(heading.y() >= checkbox.bottom_left().y());

    let expander = |title| {
        task_row(&window, title)
            .unwrap()
            .first_child()
            .and_downcast::<gtk::Grid>()
            .unwrap()
            .child_at(0, 0)
            .and_downcast::<gtk::Button>()
            .unwrap()
    };
    let closed_and_disabled = || {
        branches.iter().all(|(_, parent, child)| {
            let button = expander(parent);
            !button.is_sensitive()
                && button.icon_name().as_deref() == Some("pan-end-symbolic")
                && task_row(&window, child).is_none()
        })
    };
    assert!(closed_and_disabled());

    filter().set_active(true);
    until(|| branches.iter().all(|(_, parent, _)| expander(parent).is_sensitive()));
    for (_, parent, child) in branches {
        expander(parent).emit_clicked();
        until(|| task_row(&window, child).is_some());
    }
    filter().set_active(false);
    until(closed_and_disabled);
    window.inner().window.destroy();
}

#[test]
fn subproject_titles_reorder_nest_expand_and_complete() {
    init_gtk();
    let runtime = crate::app::test_runtime();
    let root = tempfile::tempdir().unwrap();
    let state = runtime.block_on(State::for_test(Dirs::under(root.path()))).unwrap();
    let (space, project, a, b, c, task, child) = runtime.block_on(async {
        let space = state.spaces().await[0].0;
        let project = state.create_work(space, "project", "Root", None).await.unwrap();
        let a = state.create_work(space, "project", "Alpha", Some(project)).await.unwrap();
        let task = state.create_work(space, "task", "Task", Some(project)).await.unwrap();
        let b = state.create_work(space, "project", "Beta", Some(project)).await.unwrap();
        let c = state.create_work(space, "project", "Charlie", Some(project)).await.unwrap();
        let child = state.create_work(space, "task", "Subtask", Some(c)).await.unwrap();
        (space, project, a, b, c, task, child)
    });
    let app = adw::Application::builder()
        .application_id("systems.thoughtfull.Zibaldone.ProjectDragTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = Window::new(&app, state.clone());
    present(&window.inner().window.clone().upcast());
    window.open_note(space, project);
    until(|| subproject_row(&window, "Charlie").is_some());
    let projects = || {
        let tree = window.inner().work.tree.borrow();
        tree.children(project)
            .into_iter()
            .filter(|id| tree.items[id].note.type_name == "project")
            .collect::<Vec<_>>()
    };
    let drop_on = |source, target, fraction| {
        drop_work_row(
            &subproject_row(&window, source).unwrap(),
            &subproject_row(&window, target).unwrap(),
            fraction,
        )
    };
    assert!(drop_on("Charlie", "Alpha", 0.1));
    until(|| projects() == [c, a, b]);
    assert!(drop_on("Charlie", "Beta", 0.9));
    until(|| projects() == [a, b, c]);
    assert!(!drop_on("Alpha", "Alpha", 0.5));
    let task_widget = task_row(&window, "Task").unwrap();
    let project_row = subproject_row(&window, "Alpha").unwrap();
    assert!(!drop_work_row(&task_widget, &project_row, 0.4));
    assert!(!drop_work_row(&project_row, &task_widget, 0.4));
    let tree = runtime.block_on(state.work_tree(space)).unwrap();
    assert_eq!(tree.children(c), [child]);
    for id in [a, b, c, task] {
        assert_eq!(tree.items[&id].parent, Some(project));
    }
    assert!(drop_on("Charlie", "Alpha", 0.5));
    until(|| window.inner().work.tree.borrow().children(a) == [c]);
    assert!(subproject_row(&window, "Charlie").is_some());
    assert!(!drop_on("Alpha", "Charlie", 0.5));
    let controls = |title, column| {
        task_row(&window, title)
            .unwrap()
            .first_child()
            .unwrap()
            .downcast::<gtk::Grid>()
            .unwrap()
            .child_at(column, 0)
            .unwrap()
    };
    let expander = || controls("Alpha", 0).downcast::<gtk::Button>().unwrap();
    let compact = || {
        let button = expander();
        button
            .compute_bounds(&window.inner().work.widget)
            .is_some_and(|bounds| bounds.height() > 0.0 && bounds.width() > bounds.height())
    };
    until(compact);
    expander().emit_clicked();
    until(|| subproject_row(&window, "Charlie").is_none());
    until(compact);
    expander().emit_clicked();
    until(|| subproject_row(&window, "Charlie").is_some());
    let complete =
        controls("Charlie", 1).first_child().unwrap().downcast::<gtk::CheckButton>().unwrap();
    complete.set_active(true);
    until(|| subproject_row(&window, "Charlie").is_none());
    let tree = runtime.block_on(state.work_tree(space)).unwrap();
    assert!(tree.items[&c].completed());
    assert!(!tree.items[&child].completed());
    assert_eq!(tree.children(c), [child]);
    let completed =
        state.search_shown(&[space], "@type=project AND @completed-on?", Sort::Title, 20).unwrap();
    assert_eq!(completed.iter().map(|(_, hit)| hit.id).collect::<Vec<_>>(), [c]);
    let task_check =
        controls("Task", 1).first_child().unwrap().downcast::<gtk::CheckButton>().unwrap();
    task_check.set_active(true);
    until(|| task_row(&window, "Task").is_none());
    assert!(show_completed_checks(&window.inner().work.widget).is_empty());
    let filters = show_completed_checks(&window.inner().work.filters);
    assert_eq!(filters.len(), 1);
    filters[0].set_active(true);
    until(|| subproject_row(&window, "Charlie").is_some() && task_row(&window, "Task").is_some());
    assert!(drop_on("Charlie", "Beta", 0.1));
    until(|| projects() == [a, c, b]);
    assert_eq!(window.inner().editor.borrow().as_ref().unwrap().note, project);
    work_title_button(&window, "Beta").emit_clicked();
    until(|| window.inner().editor.borrow().as_ref().is_some_and(|e| e.note == b));
    window.inner().window.destroy();
}

fn drop_work_row(source_row: &gtk::Widget, target_row: &gtk::Widget, fraction: f64) -> bool {
    let source = descendants(source_row)
        .iter()
        .find_map(|widget| {
            let controllers = widget.observe_controllers();
            (0..controllers.n_items())
                .find_map(|i| controllers.item(i)?.downcast::<gtk::DragSource>().ok())
        })
        .unwrap();
    let controllers = target_row.observe_controllers();
    let target = (0..controllers.n_items())
        .find_map(|i| controllers.item(i)?.downcast::<gtk::DropTarget>().ok())
        .unwrap();
    let content = source
        .emit_by_name::<Option<gdk::ContentProvider>>("prepare", &[&0.0_f64, &0.0_f64])
        .unwrap();
    let value = glib::BoxedValue(content.value(target.types()[0]).unwrap());
    let y = f64::from(target_row.height().max(1)) * fraction;
    target.emit_by_name::<bool>("drop", &[&value, &0.0_f64, &y])
}

#[test]
fn task_drag_targets_reorder_nest_and_reject_descendant_drops() {
    init_gtk();
    let runtime = crate::app::test_runtime();
    let root = tempfile::tempdir().unwrap();
    let state = runtime.block_on(State::for_test(Dirs::under(root.path()))).unwrap();
    let (space, project, a, b, c, child) = runtime.block_on(async {
        let space = state.spaces().await[0].0;
        let project = state.create_work(space, "project", "Project", None).await.unwrap();
        let a = state.create_work(space, "task", "Alpha", Some(project)).await.unwrap();
        let b = state.create_work(space, "task", "Beta", Some(project)).await.unwrap();
        let c = state.create_work(space, "task", "Charlie", Some(project)).await.unwrap();
        let child = state.create_work(space, "task", "Subtask", Some(a)).await.unwrap();
        (space, project, a, b, c, child)
    });
    let app = adw::Application::builder()
        .application_id("systems.thoughtfull.Zibaldone.TaskDragTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = Window::new(&app, state.clone());
    present(&window.inner().window.clone().upcast());
    window.open_note(space, project);
    until(|| task_title(&window, "Charlie").is_some());

    let drop_on = |source: &str, destination: &str, fraction: f64| {
        let row = task_row(&window, source).unwrap();
        let target = task_row(&window, destination).unwrap();
        drop_work_row(&row, &target, fraction)
    };

    assert!(drop_on("Charlie", "Alpha", 0.0));
    until(|| window.inner().work.tree.borrow().children(project) == [c, a, b]);
    assert!(drop_on("Beta", "Alpha", 0.5));
    until(|| window.inner().work.tree.borrow().items[&b].parent == Some(a));
    until(|| task_title(&window, "Subtask").is_some());
    assert_eq!(window.inner().work.tree.borrow().children(a), [child, b]);
    assert!(!drop_on("Alpha", "Beta", 0.5));
    assert!(!drop_on("Alpha", "Alpha", 0.0));
    assert!(drop_on("Beta", "Charlie", 1.0));
    until(|| window.inner().work.tree.borrow().children(project) == [c, b, a]);
    let tree = runtime.block_on(state.work_tree(space)).unwrap();
    assert_eq!(tree.children(project), [c, b, a]);
    assert_eq!(tree.children(a), [child]);
    assert_eq!(tree.items[&b].note.body, "Beta");
    window.inner().window.destroy();
}

#[test]
fn task_titles_are_compact_preserve_notes_and_flush_pending_edits() {
    init_gtk();
    let runtime = crate::app::test_runtime();
    let root = tempfile::tempdir().unwrap();
    let dirs = Dirs::under(root.path());
    let state = runtime.block_on(State::for_test(dirs.clone())).unwrap();
    let (space, project, task) = runtime.block_on(async {
        let space = state.spaces().await[0].0;
        let project = state.create_work(space, "project", "Project design", None).await.unwrap();
        let task = state
            .create_work(space, "task", "# Task\n\nKeep these notes.\n", Some(project))
            .await
            .unwrap();
        (space, project, task)
    });
    let app = adw::Application::builder()
        .application_id("systems.thoughtfull.Zibaldone.CompactTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = Window::new(&app, state.clone());
    present(&window.inner().window.clone().upcast());
    window.open_note(space, task);
    until(|| task_title(&window, "Task").is_some());
    let row = task_row(&window, "Task").unwrap();
    assert!(row.measure(gtk::Orientation::Vertical, 700).1 <= 64);
    assert_eq!(window.inner().editor.borrow().as_ref().unwrap().note, project);
    assert!(!descendants(&window.inner().work.widget).iter().any(|w| w.is::<EditorWidget>()));
    let entry = edit_title(&window, "Task");
    entry.grab_focus_without_selecting();
    entry.set_text("Updated task");
    entry.emit_by_name::<()>("activate", &[]);
    entry.set_text("Latest task");
    entry.set_position(3);
    let flushed = Rc::new(Cell::new(None));
    let (w, result) = (window.clone(), flushed.clone());
    glib::spawn_future_local(async move {
        result.set(Some(w.finish_task_titles().await));
    });
    until(|| flushed.get().is_some());
    assert_eq!(flushed.get(), Some(true));
    until(|| task_title(&window, "Latest task").is_some());
    assert!(gtk::prelude::RootExt::focus(&window.inner().window).unwrap().is_ancestor(&entry));
    assert_eq!(entry.position(), 3);
    assert_eq!(
        runtime.block_on(state.work_tree(space)).unwrap().items[&task].note.body,
        "# Latest task\n\nKeep these notes.\n"
    );
    window.inner().search.buffer().set_text(zib_core::work::WORK_QUERY);
    until(|| window.inner().rows.borrow().iter().any(|(_, id)| *id == task));
    let latest_check = || {
        descendants(&window.inner().work.widget)
            .into_iter()
            .filter_map(|w| w.downcast::<gtk::CheckButton>().ok())
            .find(|c| c.tooltip_text().as_deref() == Some("Complete Latest task"))
    };
    until(|| latest_check().is_some());
    let check = latest_check().unwrap();
    check.set_active(true);
    until(|| !window.inner().rows.borrow().iter().any(|(_, id)| *id == task));
    assert_eq!(
        runtime.block_on(state.work_tree(space)).unwrap().items[&task]
            .explicit_date("completed-on"),
        Some(zib_core::work::today())
    );
    assert!(task_title(&window, "Latest task").is_some());
    window.close_editor();
    runtime.block_on(state.finish());
    window.inner().window.destroy();
    let reopened = runtime.block_on(State::for_test(dirs)).unwrap();
    assert_eq!(
        runtime.block_on(reopened.work_tree(space)).unwrap().items[&task].title,
        "Latest task"
    );
    runtime.block_on(reopened.finish());
}

#[test]
fn show_completed_is_saved_per_work_note_and_restored_after_restart() {
    init_gtk();
    let runtime = crate::app::test_runtime();
    let root = tempfile::tempdir().unwrap();
    let dirs = Dirs::under(root.path());
    let state = runtime.block_on(State::for_test(dirs.clone())).unwrap();
    let (space, project, subproject, standalone) = runtime.block_on(async {
        let space = state.spaces().await[0].0;
        let project = state.create_work(space, "project", "First project", None).await.unwrap();
        let subproject =
            state.create_work(space, "project", "Second project", Some(project)).await.unwrap();
        let standalone = state.create_work(space, "task", "Standalone", None).await.unwrap();
        for (parent, suffix) in [(project, "A"), (subproject, "B"), (standalone, "C")] {
            state
                .create_work(space, "task", &format!("Active {suffix}"), Some(parent))
                .await
                .unwrap();
            let done = state
                .create_work(space, "task", &format!("Done {suffix}"), Some(parent))
                .await
                .unwrap();
            state
                .set_work_field(
                    space,
                    done,
                    "completed-on",
                    Some(Value::Date(zib_core::work::today())),
                )
                .await
                .unwrap();
        }
        (space, project, subproject, standalone)
    });
    let before = [project, subproject, standalone]
        .map(|note| runtime.block_on(state.note(space, note)).unwrap());
    let app = adw::Application::builder()
        .application_id("systems.thoughtfull.Zibaldone.CompletedPreferenceTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = Window::new(&app, state.clone());
    present(&window.inner().window.clone().upcast());
    let check =
        |window: &Window| show_completed_checks(&window.inner().work.filters).pop().unwrap();
    let open = |window: &Window, note, suffix| {
        window.open_note(space, note);
        until(|| task_title(window, &format!("Active {suffix}")).is_some());
    };
    open(&window, project, "A");
    assert!(
        descendants(&window.inner().work.header)
            .iter()
            .all(|widget| { widget.tooltip_text().as_deref() != Some("Project actions") })
    );
    assert!(!check(&window).is_active());
    assert!(task_title(&window, "Done A").is_none());
    check(&window).set_active(true);
    until(|| task_title(&window, "Done A").is_some());
    assert!(runtime.block_on(state.show_completed(space, project)).unwrap());
    open(&window, subproject, "B");
    assert!(!check(&window).is_active(), "subprojects don't inherit this preference");
    assert!(task_title(&window, "Done B").is_none());
    check(&window).set_active(true);
    until(|| task_title(&window, "Done B").is_some());
    check(&window).set_active(false);
    until(|| task_title(&window, "Done B").is_none());
    assert!(!runtime.block_on(state.show_completed(space, subproject)).unwrap());
    runtime.block_on(state.set_show_completed(space, subproject, true)).unwrap();
    window.space_changed(space);
    until(|| check(&window).is_active() && task_title(&window, "Done B").is_some());
    runtime.block_on(state.set_show_completed(space, subproject, false)).unwrap();
    window.space_changed(space);
    until(|| !check(&window).is_active() && task_title(&window, "Done B").is_none());
    open(&window, project, "A");
    assert!(check(&window).is_active());
    assert!(task_title(&window, "Done A").is_some());
    open(&window, standalone, "C");
    assert!(!check(&window).is_active());
    let inner = window.inner();
    assert!(inner.editor_scroll.is_visible());
    assert!(inner.work.widget.is_ancestor(&inner.editor_scroll));
    assert!(descendants(&inner.work.widget).iter().any(|widget| {
        widget.downcast_ref::<gtk::Label>().is_some_and(|label| label.text() == "Subtasks")
    }));
    assert!(!descendants(&inner.work.widget).iter().any(|widget| {
        widget.downcast_ref::<gtk::Label>().is_some_and(|label| label.text() == "Subprojects")
    }));
    check(&window).set_active(true);
    // Navigation mustn't redirect a pending setting write into the newly opened note.
    open(&window, subproject, "B");
    until(|| runtime.block_on(state.show_completed(space, standalone)).unwrap());
    assert!(!check(&window).is_active());
    for note in &before {
        assert_eq!(runtime.block_on(state.note(space, note.id)).unwrap(), *note);
    }
    open(&window, standalone, "C");
    let header = &window.inner().work.header;
    for name in ["Due date", "Move…", "Scheduled date", "Work status"] {
        assert!(descendants(header).iter().any(|widget| {
            widget.tooltip_text().is_some_and(|tooltip| tooltip.starts_with(name))
        }));
    }
    assert!(
        descendants(header)
            .iter()
            .all(|widget| { widget.tooltip_text().as_deref() != Some("Task actions") })
    );
    let dates = work_ribbon(header);
    assert!(dates.has_css_class("zib-work-fields"));
    for name in ["Scheduled date", "Due date"] {
        assert!(descendants(&dates).iter().any(|widget| {
            widget.has_css_class("zib-work-date")
                && widget.tooltip_text().is_some_and(|tooltip| tooltip.starts_with(name))
        }));
    }
    let complete = dates.first_child().and_downcast::<gtk::CheckButton>().unwrap();
    assert!(complete.label().is_none());
    complete.set_active(true);
    until(|| window.inner().work.tree.borrow().items[&standalone].completed());
    window.close_editor();
    runtime.block_on(state.finish());
    window.inner().window.destroy();
    let reopened = runtime.block_on(State::for_test(dirs)).unwrap();
    let next = Window::new(&app, reopened.clone());
    present(&next.inner().window.clone().upcast());
    for (note, suffix, visible) in
        [(project, "A", true), (subproject, "B", false), (standalone, "C", true)]
    {
        open(&next, note, suffix);
        assert_eq!(check(&next).is_active(), visible);
        assert_eq!(task_title(&next, &format!("Done {suffix}")).is_some(), visible);
    }
    next.close_editor();
    runtime.block_on(reopened.finish());
    next.inner().window.destroy();
}

#[test]
fn task_dates_show_only_effective_values_and_add_from_the_actions_menu() {
    init_gtk();
    let runtime = crate::app::test_runtime();
    let root = tempfile::tempdir().unwrap();
    let state = runtime.block_on(State::for_test(Dirs::under(root.path()))).unwrap();
    let (space, project, task) = runtime.block_on(async {
        let space = state.spaces().await[0].0;
        let project = state.create_work(space, "project", "Project", None).await.unwrap();
        let task = state.create_work(space, "task", "Task", Some(project)).await.unwrap();
        (space, project, task)
    });
    let app = adw::Application::builder()
        .application_id("systems.thoughtfull.Zibaldone.OptionalTaskDatesTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = Window::new(&app, state.clone());
    present(&window.inner().window.clone().upcast());
    window.open_note(space, project);
    until(|| task_title(&window, "Task").is_some());
    let row = || task_row(&window, "Task").unwrap();
    let shows = |prefix: &str| {
        descendants(&row()).iter().any(|widget| {
            widget.downcast_ref::<gtk::MenuButton>().is_some_and(|button| {
                button.tooltip_text().is_some_and(|text| text.starts_with(prefix))
            })
        })
    };
    let button = |popup: &gtk::Popover, label: &str| {
        descendants(popup)
            .into_iter()
            .filter_map(|widget| widget.downcast::<gtk::Button>().ok())
            .find(|button| button.label().as_deref() == Some(label))
    };
    assert!(!shows("Due date") && !shows("Scheduled date"));
    // Exercise each date independently so neither leaves an empty control behind.
    for (action, prefix, field, date) in [
        ("Add schedule date", "Scheduled date", "scheduled-on", "2026-11-20"),
        ("Add due date", "Due date", "due-on", "2026-11-30"),
    ] {
        let popup = work_context_menu(&row());
        assert!(menu_item(&popup, action).unwrap().activate());
        let entry = descendants(&popup)
            .into_iter()
            .find_map(|widget| widget.downcast::<gtk::Entry>().ok())
            .unwrap();
        until(|| {
            gtk::prelude::RootExt::focus(&window.inner().window)
                .is_some_and(|focus| focus == entry || focus.is_ancestor(&entry))
        });
        entry.set_text(date);
        entry.emit_by_name::<()>("activate", &[]);
        until(|| shows(prefix));
        assert_eq!(window.inner().work.tree.borrow().date(task, field).unwrap().value, date);
        let popup = work_context_menu(&row());
        assert!(menu_item(&popup, action).is_none());
        popup.popdown();
        until(|| !popup.is_mapped());
        let popup = work_popup(&row(), prefix);
        button(&popup, "Inherited").unwrap().emit_clicked();
        until(|| !shows(prefix));
        assert!(window.inner().work.tree.borrow().date(task, field).is_none());
        let popup = work_context_menu(&row());
        assert!(menu_item(&popup, action).is_some());
        popup.popdown();
        until(|| !popup.is_mapped());
    }
    for (field, date) in [("due-on", "2026-12-10"), ("scheduled-on", "2026-12-01")] {
        runtime
            .block_on(state.set_work_field(space, project, field, Some(Value::Date(date.into()))))
            .unwrap();
    }
    window.space_changed(space);
    until(|| shows("Due date") && shows("Scheduled date"));
    let popup = work_context_menu(&row());
    assert!(menu_item(&popup, "Add due date").is_none());
    assert!(menu_item(&popup, "Add schedule date").is_none());
    popup.popdown();
    until(|| !popup.is_mapped());
    let popup = work_popup(&row(), "Due date");
    assert!(!button(&popup, "Inherited").unwrap().is_sensitive());
    let entry = descendants(&popup)
        .into_iter()
        .find_map(|widget| widget.downcast::<gtk::Entry>().ok())
        .unwrap();
    entry.set_text("2026-12-12");
    entry.emit_by_name::<()>("activate", &[]);
    until(|| window.inner().work.tree.borrow().date(task, "due-on").unwrap().source == task);
    let popup = work_popup(&row(), "Due date");
    button(&popup, "Inherited").unwrap().emit_clicked();
    until(|| window.inner().work.tree.borrow().date(task, "due-on").unwrap().source == project);
    assert!(shows("Due date"));
    runtime.block_on(state.set_work_field(space, project, "due-on", None)).unwrap();
    window.space_changed(space);
    until(|| !shows("Due date"));
    assert!(shows("Scheduled date"));
    window.inner().window.destroy();
}

#[test]
fn calendar_popovers_sync_typed_dates_selection_and_clear_to_inherit() {
    init_gtk();
    let runtime = crate::app::test_runtime();
    let root = tempfile::tempdir().unwrap();
    let state = runtime.block_on(State::for_test(Dirs::under(root.path()))).unwrap();
    let (space, project, task) = runtime.block_on(async {
        let space = state.spaces().await[0].0;
        let project = state.create_work(space, "project", "Project", None).await.unwrap();
        let task = state.create_work(space, "task", "Task", Some(project)).await.unwrap();
        state
            .set_work_field(space, project, "due-on", Some(Value::Date("2026-11-30".into())))
            .await
            .unwrap();
        (space, project, task)
    });
    let app = adw::Application::builder()
        .application_id("systems.thoughtfull.Zibaldone.CalendarTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = Window::new(&app, state.clone());
    present(&window.inner().window.clone().upcast());
    window.open_note(space, task);
    until(|| task_title(&window, "Task").is_some());
    let popup = work_popup(&window.inner().work.widget, "Due date");
    let widgets = descendants(&popup);
    let entry = widgets.iter().find_map(|w| w.clone().downcast::<gtk::Entry>().ok()).unwrap();
    let calendar = widgets.iter().find_map(|w| w.clone().downcast::<gtk::Calendar>().ok()).unwrap();
    assert!(!widgets.iter().any(|widget| {
        widget
            .downcast_ref::<gtk::Button>()
            .is_some_and(|button| button.label().as_deref() == Some("Apply"))
    }));
    let inherited = widgets
        .iter()
        .find_map(|widget| {
            widget
                .downcast_ref::<gtk::Button>()
                .filter(|button| button.label().as_deref() == Some("Inherited"))
        })
        .unwrap();
    assert_eq!(entry.parent(), inherited.parent());
    until(|| entry.width() > 0 && inherited.width() > 0);
    let row = entry.parent().unwrap();
    let input_bounds = entry.compute_bounds(&row).unwrap();
    let button_bounds = inherited.compute_bounds(&row).unwrap();
    assert!(button_bounds.x() >= input_bounds.x() + input_bounds.width());
    assert!(!widgets.iter().any(|widget| {
        widget.downcast_ref::<gtk::Label>().is_some_and(|label| label.text().contains("Clearing"))
    }));
    entry.set_text("2026-02-30");
    window.space_changed(space);
    assert!(popup.is_visible());
    assert_eq!(entry.text(), "2026-02-30");
    entry.emit_activate();
    assert!(popup.is_visible());
    assert!(entry.has_css_class("error"));
    assert_eq!(window.inner().work.tree.borrow().date(task, "due-on").unwrap().source, project);
    entry.set_text("2026-12-02");
    assert!(!entry.has_css_class("error"));
    assert_eq!(calendar.date().format("%Y-%m-%d").unwrap(), "2026-12-02");
    assert!(popup.is_visible(), "typing must not submit the date");
    let day = descendants(&calendar)
        .into_iter()
        .find(|widget| {
            widget.has_css_class("day-number")
                && !widget.has_css_class("other-month")
                && widget.downcast_ref::<gtk::Label>().is_some_and(|label| label.text() == "3")
        })
        .unwrap();
    click_calendar(&calendar, &day);
    until(|| !popup.is_mapped());
    until(|| {
        window
            .inner()
            .work
            .tree
            .borrow()
            .date(task, "due-on")
            .is_some_and(|d| d.source == task && d.value == "2026-12-03")
    });
    let popup = work_popup(&window.inner().work.widget, "Due date");
    let clear = descendants(&popup)
        .into_iter()
        .filter_map(|w| w.downcast::<gtk::Button>().ok())
        .find(|b| b.label().as_deref() == Some("Inherited"))
        .unwrap();
    clear.emit_clicked();
    until(|| {
        window.inner().work.tree.borrow().date(task, "due-on").is_some_and(|d| d.source == project)
    });
    let popup = work_popup(&window.inner().work.header, "Scheduled date");
    let calendar = descendants(&popup)
        .into_iter()
        .find_map(|widget| widget.downcast::<gtk::Calendar>().ok())
        .unwrap();
    let today = calendar.date().format("%Y-%m-%d").unwrap().to_string();
    let selected = descendants(&calendar)
        .into_iter()
        .find(|widget| widget.has_css_class("day-number") && widget.has_css_class("today"))
        .unwrap();
    click_calendar(&calendar, &selected);
    until(|| !popup.is_mapped());
    until(|| {
        window
            .inner()
            .work
            .tree
            .borrow()
            .date(project, "scheduled-on")
            .is_some_and(|date| date.value == today)
    });
    let popup = work_popup(&window.inner().work.header, "Scheduled date");
    let entry =
        descendants(&popup).into_iter().find_map(|w| w.downcast::<gtk::Entry>().ok()).unwrap();
    entry.set_text("2026-11-20");
    entry.emit_by_name::<()>("activate", &[]);
    until(|| {
        window
            .inner()
            .work
            .tree
            .borrow()
            .date(task, "scheduled-on")
            .is_some_and(|d| d.source == project && d.value == "2026-11-20")
    });
    window.close_editor();
    runtime.block_on(state.finish());
    window.inner().window.destroy();
}

#[test]
fn work_status_menus_override_inherit_and_complete_previous_waiting_values() {
    init_gtk();
    let runtime = crate::app::test_runtime();
    let root = tempfile::tempdir().unwrap();
    let dirs = Dirs::under(root.path());
    let state = runtime.block_on(State::for_test(dirs.clone())).unwrap();
    let (space, project, task, subtask) = runtime.block_on(async {
        let space = state.spaces().await[0].0;
        let project = state.create_work(space, "project", "Project", None).await.unwrap();
        let task = state.create_work(space, "task", "Task", Some(project)).await.unwrap();
        let subtask = state.create_work(space, "task", "Subtask", Some(task)).await.unwrap();
        let other = state.create_space("Other").await.unwrap();
        let old = state.create_work(other, "task", "Old", None).await.unwrap();
        state
            .set_work_status(other, old, Some("waiting".into()), "Alex reply".into())
            .await
            .unwrap();
        state.delete_note(other, old).await.unwrap();
        (space, project, task, subtask)
    });
    let app = adw::Application::builder()
        .application_id("systems.thoughtfull.Zibaldone.WorkStatusTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = Window::new(&app, state.clone());
    present(&window.inner().window.clone().upcast());
    window.open_note(space, subtask);
    until(|| task_title(&window, "Subtask").is_some());
    window.inner().search.buffer().set_text(zib_core::work::WORK_QUERY);
    until(|| window.inner().rows.borrow().iter().any(|(_, id)| *id == task));
    let task_status = || {
        let row = task_row(&window, "Task").unwrap();
        let popup = work_context_menu(&row);
        assert!(menu_item(&popup, "Set status…").is_none());
        until(|| menu_item(&popup, "Waiting…").is_some());
        popup
    };
    for label in ["Maybe", "Someday"] {
        let popup = task_status();
        assert!(menu_item(&popup, "Clear").is_none());
        assert!(menu_item(&popup, "None").is_none());
        assert!(menu_item(&popup, label).unwrap().activate());
        until(|| {
            window
                .inner()
                .work
                .tree
                .borrow()
                .status(task)
                .is_some_and(|status| status.label() == label)
        });
        until(|| !window.inner().rows.borrow().iter().any(|(_, id)| [subtask, task].contains(id)));
        let popup = task_status();
        assert!(menu_item(&popup, label).is_none());
        assert!(menu_item(&popup, "Inherited").unwrap().activate());
        until(|| window.inner().work.tree.borrow().resolved_status(task).is_none());
    }
    let popup = task_status();
    assert!(menu_item(&popup, "Someday").unwrap().activate());
    until(|| window.inner().work.tree.borrow().status(task).is_some());
    let inherited = work_popup(&task_row(&window, "Subtask").unwrap(), "Work status");
    for label in ["Inherited", "Maybe", "Clear", "Someday", "Waiting…"] {
        assert!(menu_item(&inherited, label).is_some());
    }
    assert!(menu_item(&inherited, "Clear").unwrap().activate());
    until(|| window.inner().work.tree.borrow().status(subtask).is_none());
    until(|| window.inner().rows.borrow().iter().any(|(_, id)| *id == subtask));
    assert!(!descendants(&task_row(&window, "Subtask").unwrap()).iter().any(|widget| {
        widget.tooltip_text().is_some_and(|text| text.starts_with("Work status"))
    }));
    let index = window.inner().rows.borrow().iter().position(|(_, id)| *id == subtask).unwrap();
    let result = window.inner().list.row_at_index(i32::try_from(index).unwrap()).unwrap();
    assert!(!descendants(&result).iter().any(|widget| {
        widget.tooltip_text().is_some_and(|text| text.starts_with("Work status"))
            || widget.downcast_ref::<gtk::Label>().is_some_and(|label| label.text() == "None")
    }));
    let popup = work_context_menu(&task_row(&window, "Subtask").unwrap());
    assert!(menu_item(&popup, "Clear").is_none());
    assert!(menu_item(&popup, "Inherited").unwrap().activate());
    until(|| window.inner().work.tree.borrow().status(subtask).is_some());
    let popup = task_status();
    assert!(menu_item(&popup, "Someday").is_none());
    assert!(menu_item(&popup, "Inherited").unwrap().activate());
    until(|| window.inner().work.tree.borrow().resolved_status(task).is_none());
    let popup = work_popup(&window.inner().work.header, "Work status");
    assert!(menu_item(&popup, "Waiting...").unwrap().activate());
    until(|| !popup.is_mapped());
    let entry = descendants(&window.inner().work.header)
        .into_iter()
        .find_map(|widget| widget.downcast::<gtk::Entry>().ok())
        .unwrap();
    let dropdown = entry.prev_sibling().and_downcast::<gtk::MenuButton>().unwrap();
    assert!(dropdown.must_always_show_arrow());
    assert_eq!(dropdown.child().and_downcast::<gtk::Label>().unwrap().text(), "Waiting for:");
    until(|| {
        entry.is_mapped()
            && gtk::prelude::RootExt::focus(&window.inner().window)
                .is_some_and(|focus| focus == entry || focus.is_ancestor(&entry))
    });
    until(|| {
        window
            .inner()
            .work
            .tree
            .borrow()
            .status(project)
            .is_some_and(|status| status.value == "waiting" && status.waiting_for.is_none())
    });
    entry.set_text("aLe");
    let control = entry.parent().unwrap();
    window.refresh_work();
    until(|| entry.parent().is_some_and(|parent| parent != control));
    assert_eq!(entry.text(), "aLe");
    assert!(
        gtk::prelude::RootExt::focus(&window.inner().window)
            .is_some_and(|focus| focus == entry || focus.is_ancestor(&entry))
    );
    present(&window.inner().window.clone().upcast());
    let tree = runtime.block_on(state.work_tree(space)).unwrap();
    assert!(tree.status(project).unwrap().waiting_for.is_none());
    let controllers = entry.observe_controllers();
    let keys = (0..controllers.n_items())
        .find_map(|i| controllers.item(i)?.downcast::<gtk::EventControllerKey>().ok())
        .unwrap();
    until(|| {
        keys.emit_by_name::<bool>(
            "key-pressed",
            &[&gdk::Key::Tab, &0u32, &gdk::ModifierType::empty()],
        )
    });
    assert_eq!(entry.text(), "Alex reply");
    entry.emit_by_name::<()>("activate", &[]);
    until(|| {
        window.inner().work.tree.borrow().status(task).is_some_and(|status| {
            status.source == project && status.waiting_for.as_deref() == Some("Alex reply")
        })
    });
    let status = window.inner().work.tree.borrow().status(subtask).unwrap();
    assert_eq!(status.waiting_for.as_deref(), Some("Alex reply"));
    entry.set_text("Final reply");
    assert!(window.inner().widget.grab_focus());
    until(|| {
        window.inner().work.tree.borrow().status(subtask).is_some_and(|status| {
            status.source == project && status.waiting_for.as_deref() == Some("Final reply")
        })
    });
    let popup = task_status();
    assert!(menu_item(&popup, "Maybe").unwrap().activate());
    until(|| {
        window.inner().work.tree.borrow().status(task).is_some_and(|status| status.value == "maybe")
    });
    assert_eq!(window.inner().work.tree.borrow().status(subtask).unwrap().waiting_for, None);
    assert!(entry.grab_focus_without_selecting());
    entry.set_text("Discarded reason");
    let popup = work_popup(&window.inner().work.header, "Work status");
    assert!(menu_item(&popup, "Clear").is_none());
    assert!(menu_item(&popup, "Inherited").unwrap().activate());
    until(|| window.inner().work.tree.borrow().status(project).is_none());
    assert_eq!(window.inner().work.tree.borrow().status(task).unwrap().value, "maybe");
    let popup = task_status();
    assert!(menu_item(&popup, "Inherited").unwrap().activate());
    until(|| window.inner().rows.borrow().iter().any(|(_, id)| *id == task));
    let popup = task_status();
    assert!(menu_item(&popup, "Waiting…").unwrap().activate());
    let entry = descendants(&popup)
        .into_iter()
        .find_map(|widget| widget.downcast::<gtk::Entry>().ok())
        .unwrap();
    entry.set_text("New reason");
    entry.emit_by_name::<()>("activate", &[]);
    until(|| {
        window
            .inner()
            .work
            .tree
            .borrow()
            .status(task)
            .is_some_and(|status| status.waiting_for.as_deref() == Some("New reason"))
    });
    let popup = task_status();
    assert!(menu_item(&popup, "Waiting…").unwrap().activate());
    let entry = descendants(&popup)
        .into_iter()
        .find_map(|widget| widget.downcast::<gtk::Entry>().ok())
        .unwrap();
    assert_eq!(entry.text(), "New reason");
    let back = menu_item(&popup, "Waiting…").unwrap();
    assert!(back.grab_focus());
    until(|| {
        gtk::prelude::RootExt::focus(&window.inner().window)
            .is_some_and(|focus| focus == entry || focus.is_ancestor(&entry))
    });
    entry.set_text("aLe");
    let list = descendants(&popup)
        .into_iter()
        .find_map(|widget| widget.downcast::<gtk::ListBox>().ok())
        .unwrap();
    until(|| list.row_at_index(0).is_some_and(|row| row.is_mapped()));
    let selected = list.row_at_index(0).unwrap();
    assert_eq!(selected.child().and_downcast::<gtk::Label>().unwrap().text(), "Alex reply");
    assert!(list.activates_on_single_click());
    list.emit_by_name::<()>("row-activated", &[&selected]);
    until(|| {
        window
            .inner()
            .work
            .tree
            .borrow()
            .status(task)
            .is_some_and(|status| status.waiting_for.as_deref() == Some("Alex reply"))
    });
    until(|| !popup.is_mapped());
    runtime
        .block_on(state.set_work_status(space, project, Some("none".into()), String::new()))
        .unwrap();
    window.space_changed(space);
    until(|| {
        window.inner().editor.borrow().as_ref().unwrap().fields.iter().any(|(name, value)| {
            name == "status" && matches!(value, Value::Choice(status) if status == "none")
        })
    });
    until(|| {
        window
            .inner()
            .work
            .tree
            .borrow()
            .resolved_status(project)
            .is_some_and(|status| status.value == "none")
    });
    let metadata = open_properties(&window);
    assert!(!descendants(&metadata).iter().any(|widget| {
        widget
            .downcast_ref::<gtk::Label>()
            .is_some_and(|label| matches!(label.text().as_str(), "none" | "None" | "status"))
    }));
    metadata.close();
    until(|| !metadata.is_mapped());
    let popup = task_status();
    assert!(menu_item(&popup, "Clear").is_none());
    popup.popdown();
    until(|| !popup.is_mapped());
    window.close_editor();
    runtime.block_on(state.finish());
    window.inner().window.destroy();
    let reopened = runtime.block_on(State::for_test(dirs)).unwrap();
    assert_eq!(
        runtime.block_on(reopened.waiting_values()),
        ["Alex reply", "Final reply", "New reason"]
    );
    assert_eq!(
        runtime.block_on(reopened.work_tree(space)).unwrap().status(subtask).unwrap().value,
        "waiting"
    );
    runtime.block_on(reopened.finish());
}

#[test]
fn task_actions_choose_parent_without_an_inline_parent_selector() {
    init_gtk();
    let runtime = crate::app::test_runtime();
    let root = tempfile::tempdir().unwrap();
    let state = runtime.block_on(State::for_test(Dirs::under(root.path()))).unwrap();
    let (space, project, other, task, child) = runtime.block_on(async {
        let space = state.spaces().await[0].0;
        let project = state.create_work(space, "project", "Current", None).await.unwrap();
        let other = state.create_work(space, "project", "Destination", None).await.unwrap();
        let task = state.create_work(space, "task", "Task", Some(project)).await.unwrap();
        let child = state.create_work(space, "task", "Subtask", Some(task)).await.unwrap();
        state
            .set_work_status(space, other, Some("waiting".into()), "Awaiting reply".into())
            .await
            .unwrap();
        (space, project, other, task, child)
    });
    let app = adw::Application::builder()
        .application_id("systems.thoughtfull.Zibaldone.TaskParentMenuTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = Window::new(&app, state.clone());
    present(&window.inner().window.clone().upcast());
    window.open_note(space, project);
    until(|| task_title(&window, "Task").is_some());
    let mut parent_metrics = None;
    for query in ["", "Destination"] {
        let popup = work_popup(&window.inner().work.header, "Move…");
        let search = descendants(&popup)
            .into_iter()
            .find_map(|widget| widget.downcast::<gtk::SearchEntry>().ok())
            .unwrap();
        parent_metrics.get_or_insert_with(|| picker_row_metrics(&popup));
        search.grab_focus();
        search.set_text(query);
        // SearchEntry consumes Escape and emits stop-search instead of passing it to the popup.
        search.emit_stop_search();
        until(|| !popup.is_mapped());
        assert_eq!(window.inner().work.popovers.get(), 0);
        assert_eq!(runtime.block_on(state.work_tree(space)).unwrap().items[&project].parent, None);
    }
    let row = task_row(&window, "Task").unwrap();
    assert!(
        !descendants(&row).iter().any(|widget| {
            widget.tooltip_text().is_some_and(|text| text.starts_with("Move…"))
        })
    );
    let popup = work_context_menu(&row);
    assert!(popup.is::<gtk::PopoverMenu>());
    assert!(menu_item(&popup, "Add subtask").is_none());
    assert_eq!(
        menu_labels(&popup),
        [
            "Add schedule date",
            "Add due date",
            "Add recurrence…",
            "Someday",
            "Maybe",
            "Waiting…",
            "Move…",
            "Rename…",
            "Archive",
            "Delete task…"
        ]
    );
    until(|| menu_item(&popup, "Waiting…").is_some());
    assert!(menu_item(&popup, "Waiting…").unwrap().activate());
    until(|| {
        descendants(&popup).iter().any(|widget| widget.is::<gtk::Entry>() && widget.is_mapped())
    });
    assert_eq!(picker_row_metrics(&popup), parent_metrics.unwrap());
    assert!(!descendants(&popup).iter().any(|widget| {
        widget
            .downcast_ref::<gtk::Button>()
            .is_some_and(|button| button.label().as_deref() == Some("Apply"))
    }));
    assert!(menu_item(&popup, "Waiting…").unwrap().activate());

    let choose = || {
        until(|| menu_item(&popup, "Move…").is_some());
        assert!(menu_item(&popup, "Move…").unwrap().activate());
        let back = menu_item(&popup, "Move…").unwrap();
        // Start with the native navigation row focused, before the opening frame settles.
        assert!(back.grab_focus());
    };
    choose();
    let search = descendants(&popup)
        .into_iter()
        .find_map(|widget| widget.downcast::<gtk::SearchEntry>().ok())
        .unwrap();
    let focused = || {
        gtk::prelude::RootExt::focus(&window.inner().window)
            .is_some_and(|focus| focus == search || focus.is_ancestor(&search))
    };
    until(focused);
    assert_eq!(picker_row_metrics(&popup), parent_metrics.unwrap());
    search.set_text("draft");
    assert!(menu_item(&popup, "Move…").unwrap().activate());
    until(|| !search.is_mapped());
    choose();
    until(focused);
    assert_eq!(search.text(), "draft");
    popup.popdown();
    until(|| !popup.is_mapped());
    let reopened = work_context_menu(&row);
    assert_eq!(reopened, popup);
    assert!(!search.is_mapped());
    choose();
    until(focused);
    let widgets = descendants(&popup);
    let search =
        widgets.iter().find_map(|widget| widget.downcast_ref::<gtk::SearchEntry>()).unwrap();
    search.set_text("dest");
    let list = widgets
        .iter()
        .find_map(|widget| widget.downcast_ref::<gtk::ListBox>().filter(|list| list.is_mapped()))
        .unwrap();
    until(|| !list.row_at_index(0).unwrap().is_visible());
    let destination = list.row_at_index(1).unwrap();
    assert!(destination.is_visible());
    list.emit_by_name::<()>("row-activated", &[&destination]);
    until(|| window.inner().editor.borrow().as_ref().is_some_and(|editor| editor.note == other));
    until(|| task_title(&window, "Task").is_some());
    let tree = runtime.block_on(state.work_tree(space)).unwrap();
    assert_eq!(tree.items[&task].parent, Some(other));
    assert_eq!(tree.items[&child].parent, Some(task));
    assert!(window.inner().window.visible_dialog().is_none());
    window.inner().window.destroy();
}

#[test]
fn deleting_work_cascades_from_task_menu_and_project_header_and_persists() {
    init_gtk();
    let runtime = crate::app::test_runtime();
    let root = tempfile::tempdir().unwrap();
    let dirs = Dirs::under(root.path());
    let state = runtime.block_on(State::for_test(dirs.clone())).unwrap();
    let (space, project, child, task, subtask, completed, nested_task, standalone) = runtime
        .block_on(async {
            let space = state.spaces().await[0].0;
            let project = state.create_work(space, "project", "Root", None).await.unwrap();
            let child =
                state.create_work(space, "project", "Subproject", Some(project)).await.unwrap();
            let task = state.create_work(space, "task", "Task", Some(project)).await.unwrap();
            let subtask = state.create_work(space, "task", "Subtask", Some(task)).await.unwrap();
            let completed =
                state.create_work(space, "task", "Completed", Some(task)).await.unwrap();
            state
                .set_work_field(
                    space,
                    completed,
                    "completed-on",
                    Some(Value::Date(zib_core::work::today())),
                )
                .await
                .unwrap();
            let nested_task =
                state.create_work(space, "task", "Nested task", Some(child)).await.unwrap();
            let standalone = state.create_work(space, "task", "Standalone", None).await.unwrap();
            (space, project, child, task, subtask, completed, nested_task, standalone)
        });
    let app = adw::Application::builder()
        .application_id("systems.thoughtfull.Zibaldone.WorkDeletionTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = Window::new(&app, state.clone());
    present(&window.inner().window.clone().upcast());
    window.open_note(space, subtask);
    until(|| task_title(&window, "Subtask").is_some());
    let draft = edit_title(&window, "Subtask");
    draft.set_text("Unsaved subtask draft");
    assert!(task_title(&window, "Completed").is_none());
    let ask = || {
        let row = task_row(&window, "Task").unwrap();
        let popup = work_context_menu(&row);
        assert!(menu_item(&popup, "Delete task…").unwrap().activate());
    };
    let respond = |heading, detail: &str, response| {
        until(|| window.inner().window.visible_dialog().is_some());
        let dialog =
            window.inner().window.visible_dialog().unwrap().downcast::<adw::AlertDialog>().unwrap();
        assert_eq!(dialog.heading().as_deref(), Some(heading));
        assert!(dialog.body().contains(detail));
        dialog.emit_by_name::<()>("response", &[&response]);
        dialog.close();
        until(|| window.inner().window.visible_dialog().is_none());
    };
    ask();
    respond("Delete this task?", "all subtasks", "cancel");
    for id in [completed, subtask, task] {
        assert!(runtime.block_on(state.note(space, id)).is_ok());
    }
    // An invalid draft cannot autosave; deleting its ancestor must discard it too.
    draft.set_text("");
    ask();
    respond("Delete this task?", "all subtasks", "delete");
    until(|| task_title(&window, "Task").is_none());
    for id in [completed, subtask, task] {
        assert!(runtime.block_on(state.note(space, id)).is_err());
        assert!(
            state.search_shown(&[space], &format!("@id={id}"), Sort::Title, 20).unwrap().is_empty()
        );
    }
    assert_eq!(window.inner().editor.borrow().as_ref().unwrap().note, project);
    let flushed = Rc::new(Cell::new(None));
    let (w, result) = (window.clone(), flushed.clone());
    glib::spawn_future_local(async move {
        result.set(Some(w.finish_task_titles().await));
    });
    until(|| flushed.get().is_some());
    assert_eq!(flushed.get(), Some(true));
    window.open_note(space, child);
    until(|| window.inner().editor.borrow().as_ref().is_some_and(|e| e.note == child));
    window.open_note(space, project);
    until(|| window.inner().editor.borrow().as_ref().is_some_and(|e| e.note == project));
    window.delete_note();
    respond("Delete this project?", "all subprojects and tasks", "delete");
    until(|| window.inner().editor.borrow().is_none());
    for history in [&window.inner().back, &window.inner().forward] {
        assert!(!history.borrow().iter().any(|entry| {
            matches!(entry, Location::Note(_, id) if [child, project].contains(id))
        }));
    }
    assert_eq!(
        state
            .search_shown(&[space], "@type=task", Sort::Title, 20)
            .unwrap()
            .into_iter()
            .map(|(_, hit)| hit.id)
            .collect::<Vec<_>>(),
        [standalone]
    );
    let reopened = runtime.block_on(State::for_test(dirs)).unwrap();
    for id in [child, completed, nested_task, project, subtask, task] {
        assert!(runtime.block_on(reopened.note(space, id)).is_err());
    }
    assert!(runtime.block_on(reopened.note(space, standalone)).is_ok());
    window.inner().window.destroy();
    runtime.block_on(reopened.finish());
    runtime.block_on(state.finish());
}

#[test]
fn parent_popup_filters_projects_and_excludes_cycles_and_tasks() {
    init_gtk();
    let runtime = crate::app::test_runtime();
    let root = tempfile::tempdir().unwrap();
    let state = runtime.block_on(State::for_test(Dirs::under(root.path()))).unwrap();
    let (space, project, beta) = runtime.block_on(async {
        let space = state.spaces().await[0].0;
        let project = state.create_work(space, "project", "Current", None).await.unwrap();
        state.create_work(space, "project", "Subproject", Some(project)).await.unwrap();
        state.create_work(space, "task", "Not a project", Some(project)).await.unwrap();
        state.create_work(space, "project", "Alpha", None).await.unwrap();
        let beta = state.create_work(space, "project", "Beta", None).await.unwrap();
        (space, project, beta)
    });
    let app = adw::Application::builder()
        .application_id("systems.thoughtfull.Zibaldone.ParentTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = Window::new(&app, state.clone());
    present(&window.inner().window.clone().upcast());
    window.open_note(space, project);
    until(|| window.inner().work.header.is_visible());
    let empty_parent = descendants(&window.inner().work.header)
        .into_iter()
        .filter_map(|widget| widget.downcast::<gtk::Button>().ok())
        .find(|button| button.label().as_deref() == Some("No parent"))
        .unwrap();
    assert!(empty_parent.has_css_class("zib-work-field-control"));
    assert!(!empty_parent.is_sensitive());
    let popup = work_popup(&window.inner().work.header, "Move…");
    let widgets = descendants(&popup);
    let search =
        widgets.iter().find_map(|w| w.clone().downcast::<gtk::SearchEntry>().ok()).unwrap();
    let list = widgets.iter().find_map(|w| w.clone().downcast::<gtk::ListBox>().ok()).unwrap();
    assert!(list.row_at_index(2).is_none());
    search.set_text("BE");
    until(|| !list.row_at_index(0).unwrap().is_visible());
    assert!(list.row_at_index(1).unwrap().is_visible());
    list.emit_by_name::<()>("row-activated", &[&list.row_at_index(1).unwrap()]);
    until(|| {
        runtime.block_on(state.work_tree(space)).unwrap().items[&project].parent == Some(beta)
    });
    window.close_editor();
    runtime.block_on(state.finish());
    window.inner().window.destroy();
}

fn undo(widget: &EditorWidget) {
    editor_keys(widget).emit_by_name::<bool>(
        "key-pressed",
        &[&gdk::Key::z, &0u32, &gdk::ModifierType::CONTROL_MASK],
    );
}

#[test]
fn last_note_restores_after_close_and_restart_and_explicit_navigation_takes_precedence() {
    init_gtk();
    let runtime = crate::app::test_runtime();
    let root = tempfile::tempdir().unwrap();
    let dirs = Dirs::under(root.path());
    let state = runtime.block_on(State::for_test(dirs.clone())).unwrap();
    let (space, first, second) = runtime.block_on(async {
        let space = state.spaces().await[0].0;
        let first = state.create_note(space, "First note").await.unwrap();
        let second = state.create_note(space, "Second note").await.unwrap();
        (space, first, second)
    });
    let app = adw::Application::builder()
        .application_id("systems.thoughtfull.Zibaldone.RestoreTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = Window::new(&app, state.clone());
    window.open_note(space, first);
    until(|| runtime.block_on(state.last_note()) == Some((space, first)));
    window.close_editor();
    window.restore_last_note();
    until(|| window.inner().widget.text().as_deref() == Some("First note"));
    window.close_editor();
    window.restore_last_note();
    window.open_uri(&format!("zib:note/{second}"));
    until(|| runtime.block_on(state.last_note()) == Some((space, second)));
    assert_eq!(window.inner().widget.text().as_deref(), Some("Second note"));
    window.close_editor();
    runtime.block_on(state.finish());
    window.inner().window.destroy();

    let reopened = runtime.block_on(State::for_test(dirs)).unwrap();
    let window = Window::new(&app, reopened.clone());
    window.restore_last_note();
    until(|| window.inner().widget.text().as_deref() == Some("Second note"));
    window.close_editor();
    runtime.block_on(reopened.delete_note(space, second)).unwrap();
    assert_eq!(runtime.block_on(reopened.last_note()), None);
    runtime.block_on(reopened.finish());
    window.inner().window.destroy();
}

#[test]
fn chat_draft_undo_is_independent_and_transcripts_are_editable_notes() {
    init_gtk();
    let runtime = crate::app::test_runtime();
    let root = tempfile::tempdir().unwrap();
    let dirs = Dirs::under(root.path());
    let state = runtime.block_on(State::for_test(dirs.clone())).unwrap();
    let (space, note) = runtime.block_on(async {
        let space = state.spaces().await[0].0;
        (space, state.create_note(space, "Original note").await.unwrap())
    });
    let app = adw::Application::builder()
        .application_id("systems.thoughtfull.Zibaldone.ChatTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = Window::new(&app, state.clone());
    window.open_note(space, note);
    let chat = &window.inner().chat;
    let draft = chat.composer();
    until(|| {
        window.inner().widget.text().as_deref() == Some("Original note") && draft.is_sensitive()
    });
    input(&window.inner().widget).emit_by_name::<()>("commit", &[&"Note edit "]);
    input(draft).emit_by_name::<()>("commit", &[&"**Chat draft**"]);
    assert_eq!(state.agent.snapshot().draft, "**Chat draft**");
    undo(draft);
    assert_eq!(draft.text().as_deref(), Some(""));
    assert_eq!(window.inner().widget.text().as_deref(), Some("Note edit Original note"));
    input(draft).emit_by_name::<()>("commit", &[&"Archive this discussion"]);
    // Agent-created notes use excluded origins even while the main editor has an undo manager.
    let creation = zib_core::agent::Creation { id: Id::generate(), space: Some(space) };
    runtime
        .block_on(zib_core::agent::Host::create_note(
            &*state,
            creation.clone(),
            "note".into(),
            "Agent-created note".into(),
        ))
        .unwrap();
    runtime
        .block_on(zib_core::agent::Host::write_note(
            &*state,
            note,
            "Note edit Original note".into(),
            "Note edit Original note\n\nAgent addition".into(),
        ))
        .unwrap();
    undo(&window.inner().widget);
    assert_eq!(window.inner().widget.text().as_deref(), Some("Original note\n\nAgent addition"));
    assert_eq!(draft.text().as_deref(), Some("Archive this discussion"));
    assert!(runtime.block_on(state.note(space, creation.id)).is_ok());
    runtime.block_on(state.agent.archive(&*state, space)).unwrap();
    let transcript = runtime
        .block_on(state.notes(space))
        .unwrap()
        .into_iter()
        .find(|note| note.type_name == "agent-transcript")
        .unwrap();
    window.open_note(space, transcript.id);
    until(|| {
        window.inner().widget.text().is_some_and(|text| text.contains("Archive this discussion"))
    });
    input(&window.inner().widget).emit_by_name::<()>("commit", &[&"Editable "]);
    assert!(
        runtime.block_on(state.note(space, transcript.id)).unwrap().body.starts_with("Editable ")
    );
    // The instance saves the latest draft even when its debounce timer hasn't fired.
    state.agent.edit_draft("Unsent at shutdown".into());
    runtime.block_on(state.finish());
    let reopened = runtime.block_on(State::for_test(dirs)).unwrap();
    assert_eq!(reopened.agent.snapshot().draft, "Unsent at shutdown");
    runtime.block_on(reopened.finish());
    window.inner().window.destroy();
}

#[test]
fn default_editor_edits_the_shared_body_and_keeps_it_through_navigation_and_close() {
    init_gtk();
    let runtime = crate::app::test_runtime();
    let root = std::env::temp_dir().join(format!("zib-window-{}", Id::generate()));
    let dirs = Dirs::under(&root);
    let state = runtime.block_on(State::for_test(dirs.clone())).unwrap();
    let (space, first, second, target) = runtime.block_on(async {
        let space = state.spaces().await[0].0;
        let first = state.create_note(space, "prefix\n[[").await.unwrap();
        let second = state.create_note(space, "another note").await.unwrap();
        let target = state.create_note(space, "Linked title").await.unwrap();
        (space, first, second, target)
    });
    let app = adw::Application::builder()
        .application_id("systems.thoughtfull.Zibaldone.WindowTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = Window::new(&app, state.clone());
    window.open_note(space, first);
    let widget = &window.inner().widget;
    until(|| widget.text().as_deref() == Some("prefix\n[["));
    assert!(widget.ancestor(adw::ApplicationWindow::static_type()).is_some());
    input(widget).emit_by_name::<()>("commit", &[&"Typed "]);
    assert_eq!(widget.text().as_deref(), Some("Typed prefix\n[["));
    assert_eq!(window.inner().window.title().as_deref(), Some("Typed prefix"));
    let text = widget.text().unwrap();
    widget.insert_link(text.len() - 2..text.len(), "[[", target);
    let expected = format!("Typed prefix\n[[{target}]]");
    // The body changes before the metadata timer, and displayed titles never enter it.
    assert_eq!(runtime.block_on(state.note(space, first)).unwrap().body, expected);
    let peer = Id::generate();
    window.live_event(space, first, LiveEvent::Started { machine: peer });
    assert_eq!(window.inner().workspace.editor_status.text(), "Editing live");
    window.live_event(space, first, LiveEvent::Ended { machine: peer });
    assert_eq!(window.inner().workspace.editor_status.text(), "Auto-save on");
    window.open_note(space, second);
    until(|| widget.text().as_deref() == Some("another note"));
    window.go(true);
    until(|| widget.text().as_deref() == Some(expected.as_str()));
    // An immediate note switch reports the old note, without copying a view buffer over its body.
    input(widget).emit_by_name::<()>("commit", &[&"Again "]);
    let expected = format!("Again {expected}");
    window.open_note(space, second);
    until(|| widget.text().as_deref() == Some("another note"));
    window.close_editor();
    assert_eq!(widget.text(), None);
    // Closing a note reports pending edits to the search index too.
    until(|| state.search("Again", 20).iter().any(|(s, hit)| *s == space && hit.id == first));
    runtime.block_on(state.finish());
    let reopened = runtime.block_on(State::for_test(dirs)).unwrap();
    assert_eq!(runtime.block_on(reopened.note(space, first)).unwrap().body, expected);
    runtime.block_on(reopened.finish());
    window.inner().window.destroy();
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn archived_notes_keep_the_editor_and_appear_last_in_pickers() {
    init_gtk();
    let runtime = crate::app::test_runtime();
    let root = tempfile::tempdir().unwrap();
    let state = runtime.block_on(State::for_test(Dirs::under(root.path()))).unwrap();
    let (space, archived, other, active) = runtime.block_on(async {
        let space = state.spaces().await[0].0;
        let archived = state.create_note(space, "# Garden\n\nOld planting plans").await.unwrap();
        let other = state.create_space("Other").await.unwrap();
        let active = state.create_note(other, "# Garden notes").await.unwrap();
        (space, archived, other, active)
    });
    let app = adw::Application::builder().flags(gio::ApplicationFlags::NON_UNIQUE).build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = Window::new(&app, state.clone());
    let inner = window.inner();
    present(inner.window.upcast_ref());
    window.open_note(space, archived);
    let has_label = |label| has_action_label(&inner.workspace.note_menu, label);
    until(|| inner.archive.is_enabled() && inner.rows.borrow().contains(&(space, archived)));
    let font = |widget: &gtk::Widget| widget.pango_context().font_description().unwrap();
    let active_font = inner.widget.body_font().unwrap();
    let active_color = inner.widget.color();
    inner.archive.activate(None);
    until(|| has_label("Restore") && !inner.rows.borrow().contains(&(space, archived)));
    assert_eq!(inner.widget.body_font(), Some(active_font.clone()));
    assert_eq!(inner.widget.color(), active_color);
    assert_eq!(inner.widget.text().as_deref(), Some("# Garden\n\nOld planting plans"));

    inner.search.buffer().set_text("@archived=any AND garden");
    until(|| *inner.rows.borrow() == [(other, active), (space, archived)]);
    let row = inner.list.row_at_index(1).unwrap();
    let labels = descendants(&row);
    let active_labels = descendants(&inner.list.row_at_index(0).unwrap());
    for class in ["zib-work-title-text", "zib-result-snippet"] {
        let matching = |label: &&gtk::Widget| label.has_css_class(class);
        let active = active_labels.iter().find(matching).unwrap();
        let archived = labels.iter().find(matching).unwrap();
        let mut expected = font(active);
        if class == "zib-work-title-text" {
            expected.set_style(gtk::pango::Style::Italic);
            assert!(archived.color().alpha() < active.color().alpha());
        } else {
            assert_eq!(archived.color(), active.color());
        }
        assert_eq!(font(archived), expected);
    }

    window.open_quick_search();
    let widgets = descendants(&inner.quick_search);
    let entry =
        widgets.iter().find_map(|widget| widget.downcast_ref::<gtk::SearchEntry>()).unwrap();
    let list = widgets.iter().find_map(|widget| widget.downcast_ref::<gtk::ListBox>()).unwrap();
    entry.set_text("Garden");
    until(|| list.row_at_index(1).is_some_and(|row| row.has_css_class("zib-archived")));
    let active_row = list.row_at_index(0).unwrap();
    let archived_row = list.row_at_index(1).unwrap();
    assert_archived_picker_title(&active_row, &archived_row);
    inner.quick_search.popdown();

    assert_eq!(state.search("Garden", 1)[0].1.id, active);
    window.open_note(other, active);
    until(|| has_label("Archive") && inner.archive.is_enabled());
    let picks = glib::MainContext::default().block_on(window.link_candidates("Garden".into()));
    assert!(picks.iter().any(|pick| matches!(pick, LinkPick::Note(note)
        if note.hit.id == archived && note.hit.archived)));
    window.open_note(space, archived);
    until(|| has_label("Restore"));
    inner.archive.activate(None);
    until(|| has_label("Archive") && inner.archive.is_enabled());
    assert_eq!(inner.widget.body_font(), Some(active_font));
    assert_eq!(inner.widget.color(), active_color);
    inner.search.buffer().set_text("");
    until(|| inner.rows.borrow().contains(&(space, archived)));
    window.close_editor();
    runtime.block_on(state.finish());
    inner.window.destroy();
}

#[test]
fn quick_search_opens_the_result_selected_with_the_arrow_keys() {
    init_gtk();
    let runtime = crate::app::test_runtime();
    let root = tempfile::tempdir().unwrap();
    let state = runtime.block_on(State::for_test(Dirs::under(root.path()))).unwrap();
    let (space, exact, longer) = runtime.block_on(async {
        let space = state.spaces().await[0].0;
        let exact = state.create_note(space, "# Garden").await.unwrap();
        let longer =
            state.create_note(space, &format!("# Garden plans\n\nSee [[{exact}]]")).await.unwrap();
        state.create_note(space, "# Groceries\n\nGarden supplies").await.unwrap();
        add_recurring_picker_task(&state, space).await;
        (space, exact, longer)
    });
    let app = adw::Application::builder()
        .application_id("systems.thoughtfull.Zibaldone.QuickSearchTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = Window::new(&app, state.clone());
    present(window.inner().window.upcast_ref());
    window.open_note(space, exact);
    until(|| !window.shown_spaces().is_empty() && window.current_space_id() == Some(space));

    assert!(window.inner().widget.grab_focus());
    let controllers = window.inner().window.observe_controllers();
    let shortcuts = (0..controllers.n_items())
        .filter_map(|i| controllers.item(i)?.downcast::<gtk::EventControllerKey>().ok())
        .find(|keys| keys.propagation_phase() == gtk::PropagationPhase::Capture)
        .unwrap();
    assert!(shortcuts.emit_by_name::<bool>(
        "key-pressed",
        &[&gdk::Key::o, &0u32, &gdk::ModifierType::CONTROL_MASK],
    ));
    let popup = &window.inner().quick_search;
    assert_eq!(popup.parent().as_ref(), Some(window.inner().workspace.search_button.upcast_ref()));
    let widgets = descendants(popup);
    let entry =
        widgets.iter().find_map(|widget| widget.downcast_ref::<gtk::SearchEntry>()).unwrap();
    let list = widgets.iter().find_map(|widget| widget.downcast_ref::<gtk::ListBox>()).unwrap();
    until(|| list.row_at_index(2).is_some());
    let focus = gtk::prelude::RootExt::focus(&window.inner().window).unwrap();
    assert!(focus.is_ancestor(entry) || &focus == entry.upcast_ref::<gtk::Widget>());
    entry.set_text("Recurring review");
    until(|| picker_has_recurring_task(list));
    entry.set_text("Garden");
    until(|| list.row_at_index(1).is_some());
    assert!(list.row_at_index(2).is_none());
    assert_eq!(list.selected_row().unwrap().index(), 0);
    assert_eq!(picker_badges(&list.selected_row().unwrap()), (Some("note".into()), false));

    let controllers = entry.observe_controllers();
    let arrows = (0..controllers.n_items())
        .filter_map(|i| controllers.item(i)?.downcast::<gtk::EventControllerKey>().ok())
        .find(|keys| keys.propagation_phase() == gtk::PropagationPhase::Capture)
        .unwrap();
    assert!(arrows.emit_by_name::<bool>(
        "key-pressed",
        &[&gdk::Key::Down, &0u32, &gdk::ModifierType::empty()],
    ));
    assert_eq!(list.selected_row().unwrap().index(), 1);
    entry.emit_by_name::<()>("activate", &[]);
    until(|| window.inner().editor.borrow().as_ref().is_some_and(|editor| editor.note == longer));
    until(|| !popup.is_mapped());

    let editor = &window.inner().widget;
    assert!(editor.grab_focus());
    let keys = editor_keys(editor);
    assert!(keys.emit_by_name::<bool>(
        "key-pressed",
        &[&gdk::Key::End, &0u32, &gdk::ModifierType::CONTROL_MASK],
    ));
    assert!(keys.emit_by_name::<bool>(
        "key-pressed",
        &[&gdk::Key::Left, &0u32, &gdk::ModifierType::empty()],
    ));
    assert!(shortcuts.emit_by_name::<bool>(
        "key-pressed",
        &[&gdk::Key::o, &0u32, &gdk::ModifierType::CONTROL_MASK],
    ));
    until(|| window.inner().editor.borrow().as_ref().is_some_and(|editor| editor.note == exact));
    assert!(!popup.is_mapped());
    window.go(true);
    until(|| window.inner().editor.borrow().as_ref().is_some_and(|editor| editor.note == longer));

    window.go(true);
    until(|| window.inner().editor.borrow().as_ref().is_some_and(|editor| editor.note == exact));
    window.close_editor();
    runtime.block_on(state.finish());
    window.inner().window.destroy();
}

async fn add_recurring_picker_task(state: &State, space: Id) {
    use zib_core::recurrence::{Mode, Rule};

    let task = state.create_work(space, "task", "Recurring review", None).await.unwrap();
    let rule = Rule {
        due: None,
        mode: Mode::Keep,
        pattern: "FREQ=DAILY;COUNT=1".into(),
        scheduled: Some(0),
        start: zib_core::recurrence::today(),
    };
    let replacement = state.recurrence_replacement(space, task, Some(rule.clone())).await.unwrap();
    state.set_recurrence(space, task, Some(rule), replacement).await.unwrap();
}

fn picker_badges(row: &gtk::ListBoxRow) -> (Option<String>, bool) {
    let widgets = descendants(row);
    let pill = widgets.iter().find_map(|widget| {
        widget
            .has_css_class("zib-type-pill")
            .then(|| widget.downcast_ref::<gtk::Label>().unwrap().text().to_string())
    });
    let recurring = widgets.iter().any(|widget| {
        widget.downcast_ref::<gtk::Image>().is_some_and(|image| {
            image.icon_name().as_deref() == Some("media-playlist-repeat-symbolic")
        })
    });
    (pill, recurring)
}

fn picker_has_recurring_task(list: &gtk::ListBox) -> bool {
    (0..)
        .map_while(|index| list.row_at_index(index))
        .any(|row| picker_badges(&row) == (Some("task".into()), true))
}

fn picker_label(row: &gtk::ListBoxRow, class: &str) -> gtk::Widget {
    descendants(row)
        .into_iter()
        .find(|label| label.is::<gtk::Label>() && label.has_css_class(class))
        .unwrap()
}

fn assert_archived_picker_title(active: &gtk::ListBoxRow, archived: &gtk::ListBoxRow) {
    let active = picker_label(active, "title");
    let archived = picker_label(archived, "title");
    let style = |label: &gtk::Widget| label.pango_context().font_description().unwrap().style();
    assert_eq!(style(&active), gtk::pango::Style::Normal);
    assert_eq!(style(&archived), gtk::pango::Style::Italic);
    assert!(archived.color().alpha() < active.color().alpha());
}

#[test]
fn link_picker_creates_a_note_from_the_search_and_links_to_it() {
    init_gtk();
    let runtime = crate::app::test_runtime();
    let root = tempfile::tempdir().unwrap();
    let state = runtime.block_on(State::for_test(Dirs::under(root.path()))).unwrap();
    let (space, source) = runtime.block_on(async {
        let space = state.spaces().await[0].0;
        state.create_note(space, "Existing topic").await.unwrap();
        let archived = state.create_note(space, "Existing topic archive").await.unwrap();
        state.set_note_archived(space, archived, true).await.unwrap();
        add_recurring_picker_task(&state, space).await;
        (space, state.create_note(space, "See [[").await.unwrap())
    });
    let app = adw::Application::builder()
        .application_id("systems.thoughtfull.Zibaldone.LinkPickerTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = Window::new(&app, state.clone());
    present(window.inner().window.upcast_ref());
    window.open_note(space, source);
    let widget = &window.inner().widget;
    until(|| {
        window.current_space_id() == Some(space) && widget.text().as_deref() == Some("See [[")
    });
    window.open_link_picker(widget, 4..6);
    let popover = widget.last_child().unwrap().downcast::<gtk::Popover>().unwrap();
    let content = popover.child().unwrap();
    let search = content.first_child().unwrap().downcast::<gtk::SearchEntry>().unwrap();
    let scroll = content.last_child().unwrap().downcast::<gtk::ScrolledWindow>().unwrap();
    let viewport = scroll.child().unwrap().downcast::<gtk::Viewport>().unwrap();
    let list = viewport.child().unwrap().downcast::<gtk::ListBox>().unwrap();

    search.set_text("Recurring review");
    until(|| picker_has_recurring_task(&list));
    search.set_text("Existing topic");
    until(|| list.row_at_index(2).is_some());
    assert_eq!(list.selected_row().unwrap().index(), 1);
    assert_eq!(picker_badges(&list.selected_row().unwrap()), (Some("note".into()), false));
    let active_row = list.row_at_index(1).unwrap();
    let archive_row = list.row_at_index(2).unwrap();
    assert_archived_picker_title(&active_row, &archive_row);
    let subtitle = picker_label(&archive_row, "subtitle").pango_context();
    assert_eq!(subtitle.font_description().unwrap().style(), gtk::pango::Style::Normal);
    search.set_text("  New topic & details  ");
    until(|| list.selected_row().is_some_and(|row| row.index() == 0));
    search.emit_by_name::<()>("activate", &[]);
    until(|| widget.text().is_some_and(|text| text.ends_with("]]")));

    let created = runtime
        .block_on(state.notes(space))
        .unwrap()
        .into_iter()
        .find(|note| note.plain == "New topic & details")
        .expect("the note created by the link picker");
    assert_eq!(
        runtime.block_on(state.note(space, created.id)).unwrap().body,
        "# New topic & details"
    );
    assert_eq!(widget.text().unwrap(), format!("See [[{}]]", created.id));
    window.close_editor();
    runtime.block_on(state.finish());
    window.inner().window.destroy();
}

#[test]
fn space_dictionary_menu_opens_the_note_created_by_adding_a_word() {
    init_gtk();
    let runtime = crate::app::test_runtime();
    let root = tempfile::tempdir().unwrap();
    let dirs = Dirs::under(root.path());
    let state = runtime.block_on(State::for_test(dirs.clone())).unwrap();
    let (space, note) = runtime.block_on(async {
        let space = state.spaces().await[0].0;
        (space, state.create_note(space, "Original note").await.unwrap())
    });
    let app = adw::Application::builder()
        .application_id("systems.thoughtfull.Zibaldone.DictionaryTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = Window::new(&app, state.clone());
    window.open_note(space, note);
    let widget = &window.inner().widget;
    until(|| widget.text().as_deref() == Some("Original note"));
    window.spelling_dictionary(Some("Quxley".into()));
    until(|| !state.search("quxley", 20).is_empty());
    assert_eq!(widget.text().as_deref(), Some("Original note"));
    WidgetExt::activate_action(&window.inner().window, "win.edit-space-dictionary", None).unwrap();
    until(|| widget.text().as_deref() == Some("# Spelling Dictionary\n\nQuxley"));
    let dictionary = window.inner().editor.borrow().as_ref().unwrap().note;
    input(widget).emit_by_name::<()>("commit", &[&"Edited "]);
    assert_eq!(widget.text().as_deref(), Some("Edited # Spelling Dictionary\n\nQuxley"));
    window.close_editor();
    until(|| state.search("edited", 20).iter().any(|(_, hit)| hit.id == dictionary));
    runtime.block_on(state.finish());
    window.inner().window.destroy();

    let reopened = runtime.block_on(State::for_test(dirs)).unwrap();
    assert_eq!(runtime.block_on(reopened.spelling_dictionary(space, None)).unwrap(), dictionary);
    assert_eq!(
        runtime.block_on(reopened.note(space, dictionary)).unwrap().body,
        "Edited # Spelling Dictionary\n\nQuxley"
    );
    runtime.block_on(reopened.finish());
}

fn open_properties(window: &Window) -> adw::Dialog {
    gtk::prelude::WidgetExt::activate_action(&window.inner().window, "win.note-properties", None)
        .unwrap();
    until(|| window.inner().note_properties.borrow().as_ref().is_some_and(|d| d.is_mapped()));
    window.inner().note_properties.borrow().as_ref().unwrap().clone()
}

fn detail_values(details: &adw::Dialog) -> Vec<(String, gtk::Label)> {
    let page = details.child().and_downcast::<adw::ToolbarView>().unwrap();
    let scroll = page.content().and_downcast::<gtk::ScrolledWindow>().unwrap();
    let viewport = scroll.child().unwrap().downcast::<gtk::Viewport>().unwrap();
    let rows = viewport.child().unwrap().downcast::<gtk::Grid>().unwrap();
    (0..)
        .map_while(|row| {
            let key = rows.child_at(0, row)?.downcast::<gtk::Label>().unwrap();
            let value = rows.child_at(1, row).unwrap().downcast::<gtk::Label>().unwrap();
            Some((key.text().to_string(), value))
        })
        .collect()
}

#[test]
fn note_properties_shows_the_note_id_and_fields_in_a_dialog() {
    use zib_core::space::FileHash;
    use zib_core::web_clip::{Clip, Part};

    init_gtk();
    let runtime = crate::app::test_runtime();
    let root = tempfile::tempdir().unwrap();
    let state = runtime.block_on(State::for_test(Dirs::under(root.path()))).unwrap();
    let url = "https://example.org/article?a=1&b=2";
    let bytes = b"file contents";
    let (space, article, file, other) = runtime.block_on(async {
        let space = state.spaces().await[0].0;
        let article = Id::generate();
        let clip = Clip {
            space,
            note: article,
            title: "Article title".into(),
            url: url.into(),
            captured_at: 1_700_000_000_000,
            published_on: Some("2023-02-28".into()),
            authors: vec!["Test Author".into()],
            body: vec![Part::Markdown("Article body".into())],
        };
        state.import_web_clip(clip, Vec::new()).await.unwrap();
        let file = state
            .add_bytes(
                space,
                bytes.to_vec(),
                "Example file".into(),
                "application/octet-stream".into(),
            )
            .await
            .unwrap();
        (space, article, file, state.create_note(space, "Other note").await.unwrap())
    });
    let app = adw::Application::builder()
        .application_id("systems.thoughtfull.Zibaldone.ArticleTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = Window::new(&app, state.clone());
    window.open_note(space, article);
    until(|| window.inner().widget.text().as_deref() == Some("# Article title\n\nArticle body"));

    present(window.inner().window.upcast_ref());
    let menu = &window.inner().workspace.note_menu;
    menu.popup();
    let popover = menu.popover().unwrap();
    until(|| popover.is_mapped());
    assert!(has_action_label(menu, "Print with linked notes…"));
    assert!(!has_action_label(menu, "Import files…"));
    assert!(has_action_label(&window.inner().workspace.space_button, "Import files…"));
    assert!(!has_action_label(menu, "Open file externally"));
    assert!(menu_item(&popover, "Note properties").unwrap().activate());
    until(|| window.inner().note_properties.borrow().is_some() && !popover.is_mapped());
    let details = window.inner().note_properties.borrow().as_ref().unwrap().clone();
    assert_eq!(details.title(), "Note properties");
    let values = detail_values(&details);
    assert_eq!(
        values.iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>(),
        ["authors", "captured-at", "created-at", "id", "published-on", "updated-at", "url"],
    );
    assert_eq!(values[0].1.text(), "Test Author");
    assert!(!values[1].1.text().is_empty());
    assert!(!values[2].1.text().is_empty());
    assert_eq!(values[3].1.text(), article.to_string());
    assert_eq!(values[4].1.text(), "2023-02-28");
    assert!(!values[5].1.text().is_empty());
    let source = &values[6].1;
    assert_eq!(source.text(), url);
    assert!(source.label().starts_with("<a href=\"https://example.org/article?a=1&amp;b=2\">"));
    assert_eq!(source.xalign().to_bits(), values[0].1.xalign().to_bits());

    assert!(values.iter().all(|(_, label)| label.selection_bounds().is_none()));
    let authors = &values[0].1;
    assert!(authors.grab_focus());
    authors.select_region(0, 4);
    assert_eq!(authors.selection_bounds(), Some((0, 4)));
    details.close();
    until(|| !details.is_mapped());
    let details = open_properties(&window);
    assert!(detail_values(&details).iter().all(|(_, label)| label.selection_bounds().is_none()));

    window.open_note(space, file);
    until(|| window.inner().widget.text().is_some_and(|body| body.starts_with("Example file")));
    until(|| window.inner().note_properties.borrow().is_none());
    assert!(has_action_label(menu, "Open file externally"));
    assert!(descendants(&window.inner().workspace.views).iter().all(|widget| {
        widget.tooltip_text().is_none_or(|text| !text.starts_with("Open the file"))
    }));
    let details = open_properties(&window);
    let values = detail_values(&details);
    assert_eq!(values.len(), 3);
    assert_eq!(values[0].0, "created-at");
    assert_eq!(values[1].0, "id");
    assert_eq!(values[1].1.text(), file.to_string());
    assert_eq!(values[2].0, "updated-at");
    let (stored, mut fields, _) = runtime.block_on(state.note_with_fields(space, file)).unwrap();
    assert_eq!(
        stored.fields["file"].as_string().unwrap().as_str(),
        FileHash::of(bytes).to_string()
    );
    for name in ["text", "thumbnail"] {
        fields.push((name.into(), Value::File(FileHash::of(bytes))));
    }
    window.update_note_properties(fields);
    assert_eq!(
        detail_values(&details).iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>(),
        ["created-at", "id", "updated-at"]
    );

    window.open_note(space, other);
    until(|| window.inner().widget.text().as_deref() == Some("Other note"));
    until(|| window.inner().note_properties.borrow().is_none());
    let details = open_properties(&window);
    let values = detail_values(&details);
    assert_eq!(values.len(), 3);
    assert_eq!(values[1].0, "id");
    assert_eq!(values[1].1.text(), other.to_string());
    assert!(values[1].1.is_selectable());
    let metadata = runtime.block_on(state.note(space, other)).unwrap().meta;
    assert_eq!(values[0].1.text(), field_text(&Value::Timestamp(metadata.created_at)));
    assert_eq!(values[2].1.text(), field_text(&Value::Timestamp(metadata.updated_at)));
    details.close();
    until(|| !details.is_mapped());
    let search = &window.inner().search;
    window.open_search(false);
    for name in ["created-at", "updated-at"] {
        search.buffer().set_text(&format!("@{}", &name[..3]));
        search.buffer().place_cursor(&search.buffer().end_iter());
        until(|| {
            descendants(search).iter().any(|widget| {
                widget.downcast_ref::<gtk::Label>().is_some_and(|label| label.text() == name)
            })
        });
    }
    search.buffer().set_text("@created-at? @updated-at?");
    until(|| window.inner().rows.borrow().len() == 3);
    window.inner().widget.grab_focus();
    input(&window.inner().widget).emit_by_name::<()>("commit", &[&"Changed "]);
    window.report_body_edited();
    until(|| {
        window.inner().editor.borrow().as_ref().is_some_and(|editor| {
            editor.fields.iter().any(|(name, value)| {
                name == "updated-at"
                    && matches!(value, Value::Timestamp(time) if *time > metadata.updated_at)
            })
        })
    });
    window.close_editor();
    runtime.block_on(state.finish());
    window.inner().window.destroy();
}

#[test]
fn sidebar_search_sorts_matches_and_shows_invalid_values() {
    init_gtk();
    let runtime = crate::app::test_runtime();
    let root = tempfile::tempdir().unwrap();
    let state = runtime.block_on(State::for_test(Dirs::under(root.path()))).unwrap();
    let (space, alpha, zulu) = runtime.block_on(async {
        let space = state.spaces().await[0].0;
        let alpha = state.create_note(space, "Alpha gardening").await.unwrap();
        let zulu = state.create_note(space, "Zulu gardening").await.unwrap();
        (space, alpha, zulu)
    });
    let app = adw::Application::builder()
        .application_id("systems.thoughtfull.Zibaldone.SearchTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = Window::new(&app, state.clone());
    let inner = window.inner();
    gtk::prelude::WidgetExt::activate_action(
        &inner.window,
        "win.sort-notes",
        Some(&"title".to_variant()),
    )
    .unwrap();
    inner.search.buffer().set_text("gardening @type=note @published-on!?");
    until(|| *inner.rows.borrow() == [(space, alpha), (space, zulu)]);
    inner.search.buffer().set_text("@published-on>=2025-02-30");
    until(|| {
        inner.list.row_at_index(0).and_downcast::<adw::ActionRow>().is_some_and(|row| {
            row.title() == "Couldn't search"
                && row.subtitle().is_some_and(|text| text.contains("2025-02-30"))
        })
    });
    assert!(inner.rows.borrow().is_empty());
    inner.search.buffer().set_text("gardening @type=note @published-on>=2025-01-01");
    until(|| inner.list.row_at_index(0).is_none());
    runtime.block_on(state.finish());
    inner.window.destroy();
}

#[test]
fn saved_sidebar_keeps_drafts_saves_copies_and_restores_after_restart() {
    use zib_core::search::saved::Definition;

    init_gtk();
    let runtime = crate::app::test_runtime();
    let root = tempfile::tempdir().unwrap();
    let dirs = Dirs::under(root.path());
    let state = runtime.block_on(State::for_test(dirs.clone())).unwrap();
    let (space, note) = runtime.block_on(async {
        let space = state.spaces().await[0].0;
        let note = state.create_note(space, "Garden planning").await.unwrap();
        state
            .save_search(
                space,
                None,
                "Garden".into(),
                Definition { query: "garden\n@type=note".into(), ..Definition::default() },
            )
            .await
            .unwrap();
        (space, note)
    });
    let app = adw::Application::builder()
        .application_id("systems.thoughtfull.Zibaldone.SavedSearchTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = Window::new(&app, state.clone());
    let inner = window.inner();
    until(|| inner.search_sidebar.picker.model().is_some_and(|model| model.n_items() == 2));
    inner.search_sidebar.picker.set_selected(1);
    until(|| window.search_definition().query == "garden\n@type=note");
    assert!(!inner.search_sidebar.save.is_sensitive());
    window.open_note(space, note);
    until(|| inner.widget.text().as_deref() == Some("Garden planning"));
    inner.search.buffer().set_text("garden AND NOT @type=article");
    until(|| inner.search_sidebar.save.is_sensitive());
    inner.search_sidebar.picker.set_selected(0);
    inner.search_sidebar.picker.set_selected(1);
    assert_eq!(window.search_definition().query, "garden AND NOT @type=article");
    until(|| inner.search_sidebar.save.is_sensitive());
    inner.search_sidebar.save.emit_clicked();
    until(|| {
        runtime.block_on(state.saved_searches())[0].search.definition.query
            == "garden AND NOT @type=article"
    });
    until(|| !inner.search_sidebar.save.is_sensitive());
    let entries = runtime.block_on(state.saved_searches());
    assert_eq!(entries[0].search.definition.query, "garden AND NOT @type=article");
    assert_eq!(inner.widget.text().as_deref(), Some("Garden planning"));

    // A copy changes only the new entry, and an empty query restores the full note list.
    inner.search.buffer().set_text("");
    until(|| inner.search_sidebar.copy.is_sensitive());
    inner.search_sidebar.copy.emit_clicked();
    let dialog = inner.window.visible_dialog().unwrap().downcast::<adw::AlertDialog>().unwrap();
    let name =
        dialog.extra_child().unwrap().first_child().unwrap().downcast::<gtk::Entry>().unwrap();
    name.set_text("Everything");
    dialog.emit_by_name::<()>("response", &[&"save"]);
    dialog.close();
    until(|| runtime.block_on(state.saved_searches()).len() == 2);
    until(|| inner.search_sidebar.picker.model().is_some_and(|model| model.n_items() == 3));
    assert_eq!(
        runtime.block_on(state.saved_searches())[1].search.definition.query,
        "garden AND NOT @type=article"
    );
    inner.search_sidebar.picker.set_selected(2);
    inner.search.buffer().set_text("garden planning");
    until(|| inner.window.visible_dialog().is_none());
    present(inner.window.upcast_ref());
    window.open_search(false);
    until(|| inner.search_sidebar.delete.is_mapped());
    inner.search_sidebar.delete.emit_clicked();
    until(|| inner.window.visible_dialog().is_some());
    let confirm = inner.window.visible_dialog().and_downcast::<adw::AlertDialog>().unwrap();
    assert_eq!(confirm.heading().as_deref(), Some("Delete saved search?"));
    confirm.emit_by_name::<()>("response", &[&"delete"]);
    confirm.close();
    until(|| {
        inner.search_sidebar.picker.model().is_some_and(|model| model.n_items() == 2)
            && inner.search_sidebar.picker.selected() == 0
            && !inner.search_sidebar.delete.get_visible()
    });
    assert_eq!(window.search_definition().query, "garden planning");

    inner.sidebar_split.set_show_sidebar(true);
    gtk::prelude::WidgetExt::activate_action(&inner.window, "win.toggle-search", None).unwrap();
    assert!(!inner.sidebar_split.shows_sidebar());
    assert_eq!(inner.widget.text().as_deref(), Some("Garden planning"));
    window.close_editor();
    runtime.block_on(state.finish());
    inner.window.destroy();

    let reopened = runtime.block_on(State::for_test(dirs)).unwrap();
    let saved = runtime.block_on(reopened.saved_searches());
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].search.name, "Everything");
    assert!(saved[0].search.definition.query.is_empty());
    runtime.block_on(reopened.finish());
}

fn check_recurrence_calendar_dismissal(dialog: &adw::AlertDialog, ending: &gtk::DropDown) {
    let calendar = |picker: &gtk::Popover| picker.child().and_downcast::<gtk::Calendar>().unwrap();
    let start = work_popup(dialog, "Choose start date");
    let first = calendar(&start);
    let selected = descendants(&first)
        .into_iter()
        .find(|widget| widget.has_css_class("day-number") && widget.has_css_class("today"))
        .unwrap();
    click_calendar(&first, &selected);
    until(|| !start.is_mapped());
    assert!(dialog.is_visible());

    ending.set_selected(1);
    let end_input = descendants(dialog)
        .into_iter()
        .find(|widget| widget.tooltip_text().as_deref() == Some("Choose end date"))
        .and_then(|button| button.prev_sibling())
        .and_downcast::<gtk::Entry>()
        .unwrap();
    end_input.set_text("2026-12-02");
    let end = work_popup(dialog, "Choose end date");
    let last = calendar(&end);
    let later = descendants(&last)
        .into_iter()
        .find(|widget| {
            widget.has_css_class("day-number")
                && !widget.has_css_class("other-month")
                && widget.downcast_ref::<gtk::Label>().is_some_and(|label| label.text() == "3")
        })
        .unwrap();
    click_calendar(&last, &later);
    until(|| !end.is_mapped());
    assert_eq!(end_input.text(), "2026-12-03");
    assert!(dialog.is_visible());
}

fn check_recurrence_response_layout(dialog: &adw::AlertDialog) {
    let widgets = descendants(dialog);
    let mode = widgets
        .iter()
        .filter_map(|widget| widget.downcast_ref::<gtk::DropDown>())
        .find(|choice| {
            choice
                .model()
                .and_downcast::<gtk::StringList>()
                .is_some_and(|model| model.string(0).as_deref() == Some("Keep every occurrence"))
        })
        .unwrap();
    let buttons = ["Cancel", "Save", "End recurrence"].map(|label| {
        widgets
            .iter()
            .filter_map(|widget| widget.downcast_ref::<gtk::Button>())
            .find(|button| button.label().as_deref() == Some(label))
            .unwrap()
    });
    let clock = dialog.frame_clock().unwrap();
    let painted = Rc::new(Cell::new(false));
    let handler = clock.connect_after_paint({
        let painted = painted.clone();
        move |_| painted.set(true)
    });
    for choice in 0..3 {
        painted.set(false);
        mode.set_selected(choice);
        dialog.queue_draw();
        until(|| painted.get());
        let [cancel, save, end] = buttons.map(|button| button.compute_bounds(dialog).unwrap());
        assert_eq!(cancel.y(), save.y());
        assert_eq!(save.y(), end.y());
        assert!(cancel.x() < save.x() && save.x() < end.x());
    }
    clock.disconnect(handler);
}

fn check_recurrence_end_preview(window: &Window, dialog: &adw::AlertDialog, date: &str) {
    let host = &window.inner().window;
    let visible_heading = |heading: &str| {
        host.visible_dialog()
            .and_downcast::<adw::AlertDialog>()
            .is_some_and(|dialog| dialog.heading().as_deref() == Some(heading))
    };
    dialog.emit_by_name::<()>("response", &[&"end"]);
    dialog.close();
    until(|| visible_heading("End recurrence?"));
    let preview = host.visible_dialog().unwrap().downcast::<adw::AlertDialog>().unwrap();
    assert!(preview.body().contains("One open occurrence"));
    assert!(descendants(&preview).iter().any(|child| {
        child.downcast_ref::<gtk::Label>().is_some_and(|label| label.text() == date)
    }));
    preview.emit_by_name::<()>("response", &[&"back"]);
    preview.close();
    until(|| visible_heading("Edit recurrence"));
}

fn check_occurrence_comment_focus(window: &Window) {
    let header = &window.inner().work.header;
    let check = || {
        descendants(header)
            .into_iter()
            .find(|widget| widget.is_mapped() && widget.is::<gtk::CheckButton>())
    };
    until(|| check().is_some());
    let buttons: Vec<_> =
        std::iter::successors(check().unwrap().next_sibling(), |child| child.next_sibling())
            .map(|child| child.downcast::<gtk::Button>().unwrap().label().unwrap())
            .collect();
    assert_eq!(buttons, ["Complete with note…", "Skip", "Skip with note…"]);
    for label in ["Complete with note…", "Skip with note…"] {
        let find = || {
            descendants(&window.inner().work.header)
                .into_iter()
                .filter_map(|widget| widget.downcast::<gtk::Button>().ok())
                .find(|button| button.is_mapped() && button.label().as_deref() == Some(label))
        };
        until(|| find().is_some());
        find().unwrap().emit_clicked();
        let host = &window.inner().window;
        until(|| host.visible_dialog().is_some());
        let dialog = host.visible_dialog().unwrap().downcast::<adw::AlertDialog>().unwrap();
        assert_eq!(dialog.heading().as_deref(), label.strip_suffix('…'));
        let view = descendants(&dialog)
            .into_iter()
            .find_map(|child| child.downcast::<gtk::TextView>().ok())
            .unwrap();
        until(|| view.is_focus());
        assert!(view.is_editable());
        dialog.emit_by_name::<()>("response", &[&"cancel"]);
        dialog.close();
        until(|| host.visible_dialog().is_none());
    }
}

#[test]
fn repeating_task_expands_and_opens_occurrence_history() {
    init_gtk();
    let runtime = crate::app::test_runtime();
    let root = tempfile::tempdir().unwrap();
    let state = runtime.block_on(State::for_test(Dirs::under(root.path()))).unwrap();
    let (space, project, task, subtask) = runtime.block_on(async {
        let space = state.spaces().await[0].0;
        let project = state.create_work(space, "project", "Project", None).await.unwrap();
        let task = state.create_work(space, "task", "# Review", Some(project)).await.unwrap();
        state.create_work(space, "task", "Later task", Some(project)).await.unwrap();
        let subtask = state.create_work(space, "task", "Actual subtask", Some(task)).await.unwrap();
        (space, project, task, subtask)
    });
    let app = adw::Application::builder()
        .application_id("systems.thoughtfull.Zibaldone.RecurrenceTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = Window::new(&app, state.clone());
    present(&window.inner().window.clone().upcast());
    let select_result = |id| {
        window.inner().search.buffer().set_text(&format!("@id={id}"));
        until(|| window.inner().rows.borrow().as_slice() == [(space, id)]);
        let results = &window.inner().list;
        results.emit_by_name::<()>("row-activated", &[&results.row_at_index(0).unwrap()]);
    };
    select_result(task);
    until(|| task_row(&window, "Review").is_some());
    assert_eq!(window.inner().editor.borrow().as_ref().unwrap().note, project);
    click_work_title(&work_title_button(&window, "Review"), 1);
    let drawer = &window.inner().work.drawer;
    until(|| drawer.revealer.is_child_revealed());
    descendants(&drawer.revealer)
        .into_iter()
        .find_map(|child| {
            child
                .downcast::<gtk::Button>()
                .ok()
                .filter(|button| button.tooltip_text().as_deref() == Some("Open task note"))
        })
        .unwrap()
        .emit_clicked();
    let widget = &window.inner().widget;
    until(|| widget.text().as_deref() == Some("# Review") && widget.is_focus());
    assert_eq!(window.inner().editor.borrow().as_ref().unwrap().note, task);
    editor_keys(widget).emit_by_name::<bool>(
        "key-pressed",
        &[&gdk::Key::End, &0u32, &gdk::ModifierType::CONTROL_MASK],
    );
    input(widget).emit_by_name::<()>("commit", &[&"\n\n- [x] Check the logs"]);
    let template = "# Review\n\n- [x] Check the logs";
    assert_eq!(runtime.block_on(state.note(space, task)).unwrap().body, template);
    let parent = || {
        descendants(&window.inner().work.header)
            .into_iter()
            .filter_map(|widget| widget.downcast::<gtk::Button>().ok())
            .find(|button| button.tooltip_text().as_deref() == Some("Open parent · Project"))
    };
    until(|| parent().is_some());
    assert!(window.inner().editor_scroll.is_visible());
    let ribbon = work_ribbon(&window.inner().work.header);
    assert!(ribbon.first_child().is_some_and(|w| w.is::<gtk::CheckButton>()));
    let add = descendants(&window.inner().work.header)
        .into_iter()
        .filter_map(|widget| widget.downcast::<gtk::Button>().ok())
        .find(|button| button.label().as_deref() == Some("Add recurrence…"))
        .unwrap();
    add.emit_clicked();
    until(|| window.inner().window.visible_dialog().is_some());
    let dialog =
        window.inner().window.visible_dialog().unwrap().downcast::<adw::AlertDialog>().unwrap();
    assert_eq!(dialog.heading().as_deref(), Some("Add recurrence"));
    let ending = descendants(&dialog)
        .into_iter()
        .filter_map(|widget| widget.downcast::<gtk::DropDown>().ok())
        .find(|choice| {
            choice
                .model()
                .and_downcast::<gtk::StringList>()
                .is_some_and(|model| model.string(0).as_deref() == Some("Never"))
        })
        .unwrap();
    check_recurrence_calendar_dismissal(&dialog, &ending);
    ending.set_selected(2);
    let set_number = |label, value| {
        let spin = descendants(&dialog)
            .into_iter()
            .filter_map(|widget| widget.downcast::<gtk::SpinButton>().ok())
            .find(|spin| spin.tooltip_text().as_deref() == Some(label))
            .unwrap();
        spin.set_value(value);
    };
    set_number("Repeat interval", 2.0);
    set_number("Number of occurrences", 3.0);
    for name in ["Mon", "Wed"] {
        let find_day = || {
            descendants(&dialog)
                .into_iter()
                .filter_map(|widget| widget.downcast::<gtk::ToggleButton>().ok())
                .find(|day| day.is_mapped() && day.label().as_deref() == Some(name))
        };
        until(|| find_day().is_some());
        find_day().unwrap().set_active(true);
    }
    dialog.emit_by_name::<()>("response", &[&"save"]);
    dialog.close();
    until(|| window.inner().work.tree.borrow().series.contains(&task));
    let tree = runtime.block_on(state.work_tree(space)).unwrap();
    let current = tree.current_occurrences[&task];
    assert_eq!(tree.children(task), [subtask]);
    let rule = runtime.block_on(state.recurrence_rule(space, task)).unwrap().unwrap();
    assert_eq!(rule.pattern, "FREQ=WEEKLY;INTERVAL=2;BYDAY=MO,WE;COUNT=3;WKST=SU");
    parent().unwrap().emit_clicked();
    until(|| task_row(&window, "Review").is_some());
    assert_eq!(window.inner().editor.borrow().as_ref().unwrap().note, project);

    let add_task = || {
        descendants(&window.inner().work.widget)
            .into_iter()
            .filter_map(|widget| widget.downcast::<gtk::Entry>().ok())
            .find(|entry| {
                gtk::prelude::WidgetExt::is_visible(entry)
                    && entry.placeholder_text().as_deref() == Some("New task")
            })
    };
    let toggle_series = || {
        // The series is the only expandable row. Its occurrence can have the same title.
        let toggle = descendants(&window.inner().work.widget)
            .into_iter()
            .filter_map(|widget| widget.downcast::<gtk::Button>().ok())
            .find(|button| button.has_css_class("zib-task-expander") && button.is_sensitive())
            .unwrap();
        toggle.emit_clicked();
    };
    let assert_no_occurrence_rows = || {
        let titles: Vec<_> = descendants(&window.inner().work.widget)
            .into_iter()
            .filter_map(|widget| widget.downcast::<gtk::Entry>().ok())
            .filter(|entry| entry.has_css_class("zib-work-title-entry") && entry.text() == "Review")
            .collect();
        assert_eq!(titles.len(), 1);
    };
    add_task().unwrap().set_text("Draft task");
    toggle_series();
    until(|| task_row(&window, "Actual subtask").is_some());
    check_work_column_alignment(&window, &task_row(&window, "Actual subtask").unwrap());
    assert_no_occurrence_rows();
    assert!(task_row(&window, "Later task").is_some_and(|row| row.is_visible()));
    assert_eq!(add_task().unwrap().text(), "Draft task");
    toggle_series();
    until(|| task_row(&window, "Actual subtask").is_none());
    assert_no_occurrence_rows();
    assert_eq!(add_task().unwrap().text(), "Draft task");

    let row = task_row(&window, "Review").unwrap();
    assert!(
        descendants(&row)
            .iter()
            .any(|widget| { widget.tooltip_text().as_deref() == Some("Recurring task") })
    );
    assert!(descendants(&row).iter().all(|widget| {
        widget.tooltip_text().is_none_or(|text| {
            text != "Occurrence history" && !text.starts_with("Open current occurrence")
        })
    }));
    until(|| {
        let inner = window.inner();
        inner.rows.borrow().as_slice() == [(space, task)]
            && inner.list.row_at_index(0).is_some_and(|row| {
                descendants(&row)
                    .iter()
                    .any(|widget| widget.tooltip_text().as_deref() == Some("Recurring task"))
            })
    });
    select_result(task);
    until(|| widget.text().as_deref() == Some(template));
    assert_eq!(window.inner().editor.borrow().as_ref().unwrap().note, task);
    until(|| parent().is_some());
    assert!(window.inner().editor_scroll.is_visible());
    let checkboxes: Vec<_> = descendants(&window.inner().work.header)
        .into_iter()
        .filter_map(|widget| widget.downcast::<gtk::CheckButton>().ok())
        .collect();
    assert!(checkboxes.is_empty());
    assert_eq!(show_completed_checks(&window.inner().work.filters).len(), 1);
    let summary = descendants(&window.inner().work.header)
        .into_iter()
        .find_map(|child| {
            child
                .downcast::<gtk::Label>()
                .ok()
                .filter(|label| label.text() == "Every 2 weeks on Mon, Wed for 3 occurrences")
        })
        .unwrap();
    assert!(!summary.has_css_class("caption"));
    assert!(descendants(&window.inner().work.header).iter().all(|widget| {
        widget.tooltip_text().is_none_or(|text| !text.starts_with("Open current occurrence"))
    }));
    let sidebar = &window.inner().work.widget;
    let heading = sidebar.first_child().unwrap().downcast::<gtk::Label>().unwrap();
    assert_eq!(heading.text(), "Occurrence history");
    until(|| summary.height() > 0 && heading.height() > 0);
    let editor = &window.inner().widget;
    let content = editor.parent().unwrap();
    let editor_end = editor.compute_bounds(&content).unwrap().bottom_left().y();
    assert!(heading.compute_bounds(&content).unwrap().y() >= editor_end);
    summary.parent().and_downcast::<gtk::Button>().unwrap().emit_clicked();
    let host = &window.inner().window;
    until(|| host.visible_dialog().is_some());
    let dialog = host.visible_dialog().unwrap().downcast::<adw::AlertDialog>().unwrap();
    assert!(!dialog.has_response("apply-template"));
    check_recurrence_response_layout(&dialog);
    let date = tree.occurrences[&current].day.to_string();
    check_recurrence_end_preview(&window, &dialog, &date);
    assert_eq!(runtime.block_on(state.recurrence_rule(space, task)).unwrap(), Some(rule));
    let dialog = host.visible_dialog().unwrap().downcast::<adw::AlertDialog>().unwrap();
    dialog.emit_by_name::<()>("response", &[&"cancel"]);
    dialog.close();
    until(|| host.visible_dialog().is_none());
    let list = heading.next_sibling().unwrap().downcast::<gtk::ListBox>().unwrap();
    let current_row = descendants(&list)
        .into_iter()
        .filter_map(|child| child.downcast::<adw::ActionRow>().ok())
        .find(|row| row.title().starts_with(&date))
        .unwrap();
    adw::prelude::ActionRowExt::activate(&current_row);
    until(|| window.inner().editor.borrow().as_ref().is_some_and(|editor| editor.note == current));
    let body = runtime.block_on(state.note(space, current)).unwrap().body;
    assert_eq!(body, "# Review\n\n- [ ] Check the logs");
    check_occurrence_comment_focus(&window);
    let status = descendants(&window.inner().work.header)
        .into_iter()
        .filter_map(|child| child.downcast::<gtk::MenuButton>().ok())
        .find(|button| button.tooltip_text().as_deref() == Some("Work status · No status"))
        .unwrap();
    assert!(status.is_mapped() && status.has_css_class("zib-work-field-control"));
    assert!(!status.is_sensitive());
    assert_eq!(status.child().and_downcast::<gtk::Label>().unwrap().text(), "No status");
    let entry = reveal_work_addition(&window, "Add a subtask", "New subtask");
    assert!(runtime.block_on(state.work_tree(space)).unwrap().children(current).is_empty());
    entry.set_text("Occurrence subtask");
    entry.emit_activate();
    until(|| task_row(&window, "Occurrence subtask").is_some());
    let occurrence_subtask = window.inner().work.tree.borrow().children(current)[0];
    let series = descendants(&window.inner().work.header)
        .into_iter()
        .filter_map(|child| child.downcast::<gtk::Button>().ok())
        .find(|button| button.tooltip_text().as_deref() == Some("Open parent · Review"))
        .unwrap();
    series.emit_clicked();
    until(|| task_row(&window, "Actual subtask").is_some());
    assert_eq!(window.inner().editor.borrow().as_ref().unwrap().note, task);
    assert!(task_row(&window, "Occurrence subtask").is_none());
    select_result(current);
    until(|| task_row(&window, "Occurrence subtask").is_some());
    assert_eq!(window.inner().editor.borrow().as_ref().unwrap().note, current);
    select_result(task);
    until(|| {
        window.inner().editor.borrow().as_ref().is_some_and(|editor| editor.note == task)
            && task_row(&window, "Actual subtask").is_some()
    });
    select_result(occurrence_subtask);
    until(|| task_row(&window, "Occurrence subtask").is_some());
    assert_eq!(window.inner().editor.borrow().as_ref().unwrap().note, current);
    window.inner().window.close();
}
