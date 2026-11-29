//! The file viewer and editable notes pane shared by image and PDF notes.

use std::rc::Rc;

use adw::prelude::*;
use gtk::{gdk, glib};
use zib_core::Id;
use zib_core::pdf::MEDIA_TYPE;
use zib_core::schema;
use zib_core::space::{FileHash, Note};

use crate::app::core;
use crate::state::State;

use super::{Window, pdf};

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum Source {
    Image { space: Id, note: Id, hash: Option<FileHash> },
    Pdf(pdf::Source),
}

impl Source {
    pub async fn for_note(state: &State, space: Id, note: &Note) -> Option<(Self, bool)> {
        let id = note.id;
        let source = match note.type_name.as_str() {
            schema::IMAGE => {
                let hash = state.note_file(space, id, "image").await.ok()?.map(|(hash, _)| hash);
                Self::Image { space, note: id, hash }
            }
            schema::FILE | schema::PDF => {
                let (hash, media) = state.note_file(space, id, "file").await.ok()??;
                if media != MEDIA_TYPE {
                    return None;
                }
                Self::Pdf(pdf::Source { space, note: id, hash })
            }
            _ => return None,
        };
        let (_, _, setting) = source.notes_setting();
        let visible = state.media_notes_visible(space, id, setting).await.unwrap_or_default();
        Some((source, visible))
    }

    fn notes_setting(self) -> (Id, Id, &'static str) {
        match self {
            Self::Image { space, note, .. } => (space, note, "linux.image-notes-visible"),
            Self::Pdf(pdf::Source { space, note, .. }) => (space, note, "linux.pdf-notes-visible"),
        }
    }
}

impl Window {
    pub(super) fn toggle_media_notes(&self) {
        let inner = self.inner();
        let Some(source) = inner.media_source.get() else {
            return;
        };
        let Ok(writing) = inner.media_notes_write.clone().try_lock_owned() else {
            return;
        };
        let visible = !inner.project_pane.widget.is_visible();
        if visible {
            self.show_media_notes(true);
            inner.widget.grab_focus();
        } else {
            self.remember_media_notes_width();
            self.show_media_notes(false);
            if let Some(reader) = inner.pdf.borrow().as_ref() {
                reader.focus();
            } else if inner.media_image.is_mapped() {
                inner.media_image.grab_focus();
            }
        }
        inner.media_toggle.set_sensitive(false);
        let (space, note, setting) = source.notes_setting();
        let state = inner.state.clone();
        let saved =
            core(async move { state.set_media_notes_visible(space, note, setting, visible).await });
        let window = self.clone();
        glib::spawn_future_local(async move {
            let result = saved.await;
            drop(writing);
            window.inner().media_toggle.set_sensitive(true);
            if let Err(error) = result {
                window.toast(&format!("Couldn't remember whether to show notes: {error}"));
            }
        });
    }

    pub(crate) async fn finish_media_notes(&self) {
        drop(self.inner().media_notes_write.lock().await);
    }

    fn remember_media_notes_width(&self) {
        let inner = self.inner();
        let width = inner.media_split.width();
        if inner.project_pane.widget.is_visible() && width > inner.media_split.position() {
            inner.media_notes_width.set(Some(width - inner.media_split.position()));
        }
    }

    fn show_media_notes(&self, visible: bool) {
        let inner = self.inner();
        inner.project_pane.widget.set_visible(visible);
        inner.media_toggle.set_label(if visible { "Hide notes" } else { "Show notes" });
        if !visible {
            return;
        }
        let window = Rc::downgrade(&self.0);
        inner.media_split.add_tick_callback(move |pane, _| {
            let Some(inner) = window.upgrade() else {
                return glib::ControlFlow::Break;
            };
            if inner.media_source.get().is_none() || !inner.project_pane.widget.is_visible() {
                return glib::ControlFlow::Break;
            }
            let width = pane.width();
            if width == 0 {
                return glib::ControlFlow::Continue;
            }
            let preferred = inner.media_notes_width.get().unwrap_or((width / 3).clamp(280, 440));
            pane.set_position(width - preferred.max(200).min(width / 2));
            glib::ControlFlow::Break
        });
    }

    pub(super) fn set_media_source(&self, view: Option<(Source, bool)>) {
        let inner = self.inner();
        let source = view.map(|(source, _)| source);
        let previous = inner.media_source.replace(source);
        if previous == source {
            return;
        }
        if previous.is_some() && source.is_none() {
            self.remember_media_notes_width();
        }
        self.close_pdf();
        inner.media_image.set_paintable(None::<&gdk::Paintable>);
        inner.media_toggle.set_visible(source.is_some());
        inner.media_pane.set_visible(source.is_some());
        inner.open_file.set_tooltip_text(Some(if source.is_some() {
            "Open externally"
        } else {
            "Open the file"
        }));
        if let Some((source, visible)) = view {
            if previous.is_none() {
                self.show_media_notes(visible);
            }
            match source {
                Source::Image { space, note, hash: Some(hash) } => {
                    self.load_image(space, note, hash);
                }
                Source::Image { hash: None, .. } => self.show_media_status("No image attached"),
                Source::Pdf(source) => self.load_pdf(source),
            }
        } else {
            inner.project_pane.widget.set_visible(true);
            self.show_mode();
        }
    }

    pub(super) fn show_media_status(&self, title: &str) {
        let inner = self.inner();
        inner.media_status.set_title(title);
        inner.media_status.set_description(None);
        inner.media_status.set_child(None::<&gtk::Widget>);
        inner.media_pane.set_visible_child_name("status");
    }

    pub(super) fn show_media_error(
        &self,
        title: &str,
        error: &str,
        retry: impl Fn(&Self) + 'static,
    ) {
        let status = &self.inner().media_status;
        status.set_title(title);
        status.set_description(Some(error));
        let button = gtk::Button::with_label("Retry");
        button.set_halign(gtk::Align::Center);
        let window = Rc::downgrade(&self.0);
        button.connect_clicked(move |_| {
            if let Some(inner) = window.upgrade() {
                retry(&Window(inner));
            }
        });
        status.set_child(Some(&button));
    }

    fn load_image(&self, space: Id, note: Id, hash: FileHash) {
        self.show_media_status("Opening image");
        let inner = self.inner();
        let state = inner.state.clone();
        let session = inner.widget.session();
        let source = Source::Image { space, note, hash: Some(hash) };
        let window = Rc::downgrade(&self.0);
        let texture = core(async move {
            let path = state.blob_path(space, hash).await.map_err(|error| error.to_string())?;
            tokio::task::spawn_blocking(move || {
                gdk::Texture::from_filename(path).map_err(|error| error.to_string())
            })
            .await
            .map_err(|error| error.to_string())?
        });
        glib::spawn_future_local(async move {
            let texture = texture.await;
            let Some(inner) = window.upgrade().filter(|inner| {
                inner.media_source.get() == Some(source) && inner.widget.session() == session
            }) else {
                return;
            };
            match texture {
                Ok(texture) => {
                    inner.media_image.set_paintable(Some(&texture));
                    inner.media_pane.set_visible_child_name("image");
                }
                Err(error) => {
                    Window(inner).show_media_error("Couldn't open the image", &error, move |w| {
                        w.load_image(space, note, hash);
                    });
                }
            }
        });
    }
}
