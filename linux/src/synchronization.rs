//! The synchronization page in Settings, with each machine's spaces and sharing controls.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::Arc;

use adw::prelude::*;
use gtk::glib;
use zib_core::Id;

use crate::app::core;
use crate::state::State;
use crate::state::synchronization::{Share, SyncMachine};
use crate::window::Window;

pub(crate) fn page(
    dialog: &adw::PreferencesDialog,
    window: &Window,
    state: Arc<State>,
) -> adw::PreferencesPage {
    let page = adw::PreferencesPage::builder()
        .icon_name("emblem-synchronizing-symbolic")
        .name("synchronization")
        .title("Synchronization")
        .build();
    let add = gtk::Button::builder().label("Add machine…").valign(gtk::Align::Center).build();
    let group = adw::PreferencesGroup::builder().title("Machines").header_suffix(&add).build();
    let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).build();
    list.add_css_class("boxed-list");
    list.append(&adw::ActionRow::builder().title("Loading machines…").build());
    group.add(&list);
    page.add(&group);

    let view = Rc::new(Machines {
        dialog: dialog.downgrade(),
        list: list.downgrade(),
        refreshing: Cell::default(),
        shown: RefCell::default(),
        state,
    });
    let (window, adding_state) = (window.clone(), view.state.clone());
    add.connect_clicked(move |_| crate::adding::show(&window, adding_state.clone()));
    let mapped = view.clone();
    page.connect_map(move |_| mapped.refresh());
    let page_ref = page.downgrade();
    glib::timeout_add_seconds_local(2, move || {
        let Some(page) = page_ref.upgrade() else {
            return glib::ControlFlow::Break;
        };
        if page.is_mapped() {
            view.refresh();
        }
        glib::ControlFlow::Continue
    });
    page
}

struct Machines {
    dialog: glib::WeakRef<adw::PreferencesDialog>,
    list: glib::WeakRef<gtk::ListBox>,
    refreshing: Cell<bool>,
    shown: RefCell<Option<Vec<SyncMachine>>>,
    state: Arc<State>,
}

impl Machines {
    fn refresh(self: &Rc<Self>) {
        if self.refreshing.replace(true) {
            return;
        }
        let view = self.clone();
        let state = self.state.clone();
        glib::spawn_future_local(async move {
            let machines = core(async move { state.sync_machines().await }).await;
            if let Some(list) = view.list.upgrade() {
                view.fill(&list, machines);
            }
            view.refreshing.set(false);
        });
    }

    fn fill(self: &Rc<Self>, list: &gtk::ListBox, machines: Vec<SyncMachine>) {
        let mut shown = self.shown.borrow_mut();
        if shown.as_ref() == Some(&machines) {
            return;
        }
        let expanded: HashSet<_> = shown
            .iter()
            .flatten()
            .zip(0..)
            .filter(|(_, index)| {
                list.row_at_index(*index)
                    .and_downcast::<adw::ExpanderRow>()
                    .is_some_and(|row| row.is_expanded())
            })
            .map(|(machine, _)| machine.id)
            .collect();
        list.remove_all();
        if machines.is_empty() {
            list.append(&adw::ActionRow::builder().title("No machines added").build());
        }
        for machine in &machines {
            let shared = machine
                .spaces
                .iter()
                .filter(|(_, _, share)| *share == Share::Shared)
                .map(|(_, name, _)| name.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            let row = adw::ExpanderRow::builder()
                .expanded(expanded.contains(&machine.id))
                .subtitle(if shared.is_empty() { "No shared spaces" } else { &shared })
                .title(&machine.name)
                .tooltip_text(machine.key.to_display())
                .use_markup(false)
                .build();
            row.add_prefix(&gtk::Image::from_icon_name("computer-symbolic"));
            for (space, name, share) in &machine.spaces {
                row.add_row(&self.space_row(machine, *space, name, *share));
            }
            let remove = self.remove_button(machine, None);
            let controls = adw::ActionRow::new();
            controls.add_suffix(&remove);
            row.add_row(&controls);
            list.append(&row);
        }
        *shown = Some(machines);
    }

    fn space_row(
        self: &Rc<Self>,
        machine: &SyncMachine,
        space: Id,
        name: &str,
        share: Share,
    ) -> adw::ActionRow {
        let row = adw::ActionRow::builder().title(name).use_markup(false).build();
        match share {
            Share::Available => {
                let button =
                    gtk::Button::builder().label("Share").valign(gtk::Align::Center).build();
                let (view, machine) = (self.clone(), machine.id);
                button.connect_clicked(move |button| view.share(button, space, machine));
                row.add_suffix(&button);
            }
            Share::Removed => row.set_subtitle("Sharing stopped"),
            Share::Shared => {
                row.set_subtitle("Shared");
                row.add_suffix(&self.remove_button(machine, Some((space, name))));
            }
        }
        row
    }

    fn share(self: &Rc<Self>, button: &gtk::Button, space: Id, machine: Id) {
        let (view, button, state) = (self.clone(), button.clone(), self.state.clone());
        button.set_sensitive(false);
        glib::spawn_future_local(async move {
            match core(async move { state.share_space(space, machine).await }).await {
                Ok(true) => view.toast("Space shared"),
                Ok(false) => view.toast("The offer will retry during sync"),
                Err(error) => view.toast(&format!("Couldn't share the space: {error}")),
            }
            view.refresh();
            button.set_sensitive(true);
        });
    }

    fn remove_button(
        self: &Rc<Self>,
        machine: &SyncMachine,
        space: Option<(Id, &str)>,
    ) -> gtk::Button {
        let (action, title, body) = match space {
            Some((_, name)) => (
                "Stop sharing",
                format!("Stop sharing {name}?"),
                format!(
                    "{} will keep its copy. It needs a new machine identity to rejoin.",
                    machine.name
                ),
            ),
            None => (
                "Remove machine",
                format!("Remove {}?", machine.name),
                "This forgets the pairing and stops sharing the spaces held here with this \
                machine. It keeps its copies. Rejoining those spaces requires a new identity."
                    .to_owned(),
            ),
        };
        let button =
            gtk::Button::builder().label(format!("{action}…")).valign(gtk::Align::Center).build();
        let (view, machine, space) = (self.clone(), machine.id, space.map(|(id, _)| id));
        button.connect_clicked(move |button| {
            let (Some(parent), view) = (view.dialog.upgrade(), view.clone()) else {
                return;
            };
            let confirm = adw::AlertDialog::new(Some(&title), Some(&body));
            confirm.add_responses(&[("cancel", "Cancel"), ("remove", action)]);
            confirm.set_close_response("cancel");
            confirm.set_default_response(Some("cancel"));
            confirm.set_response_appearance("remove", adw::ResponseAppearance::Destructive);
            let button = button.clone();
            button.set_sensitive(false);
            glib::spawn_future_local(async move {
                if confirm.choose_future(Some(&parent)).await == "remove" {
                    let state = view.state.clone();
                    match core(async move { state.remove_sync_machine(machine, space).await }).await
                    {
                        Ok(()) => view.toast(if space.is_some() {
                            "Sharing stopped"
                        } else {
                            "Machine removed"
                        }),
                        Err(error) => {
                            view.toast(&format!("Couldn't finish removing access: {error}"));
                        }
                    }
                    view.refresh();
                }
                button.set_sensitive(true);
            });
        });
        button
    }

    fn toast(&self, text: &str) {
        if let Some(dialog) = self.dialog.upgrade() {
            dialog.add_toast(adw::Toast::new(text));
        }
    }
}
