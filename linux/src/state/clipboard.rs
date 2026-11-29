//! Reads original image blobs for copy and prepares them for a paste into another space.

use std::collections::{BTreeSet, HashMap};
use std::io::Write as _;

use tempfile::TempPath;
use tokio::io::AsyncReadExt as _;
use tokio::sync::OwnedMutexGuard;
use zib_core::clipboard::{self, Fragment, Picture};
use zib_core::files;
use zib_core::schema::{self, Value};
use zib_core::space::FileHash;
use zib_core::{Error, Id, Result, Space};

use super::State;

pub(crate) struct PreparedPaste {
    space: Id,
    locked: OwnedMutexGuard<Space>,
    images: Vec<PendingPicture>,
    markdown: String,
}

struct PendingPicture {
    source: Id,
    title: String,
    media_type: String,
    hash: FileHash,
    size: u64,
    file: TempPath,
}

impl State {
    pub(crate) async fn clipboard_images(
        &self,
        embeds: BTreeSet<Id>,
        titles: &HashMap<Id, String>,
    ) -> Vec<Picture> {
        let mut remaining = clipboard::MAX_BYTES;
        let mut images = Vec::new();
        for note in embeds {
            let Some(space) = self.find_note(note).await else {
                continue;
            };
            let Ok(Some((hash, media_type))) = self.note_file(space, note, "image").await else {
                continue;
            };
            if !media_type.starts_with("image/") {
                continue;
            }
            let Ok(path) = self.blob_path(space, hash).await else {
                continue;
            };
            let Ok(file) = tokio::fs::File::open(path).await else {
                continue;
            };
            if file.metadata().await.is_ok_and(|m| m.len() > remaining as u64) {
                continue;
            }
            let mut bytes = Vec::new();
            if file.take(remaining as u64 + 1).read_to_end(&mut bytes).await.is_ok()
                && !bytes.is_empty()
                && bytes.len() <= remaining
            {
                remaining -= bytes.len();
                let title = titles.get(&note).cloned().unwrap_or_else(|| "Pasted image".to_owned());
                images.push(Picture { note, title, media_type, bytes });
            }
        }
        images
    }

    /// Stage the blobs in temporary files. Keep the space locked when returning so the UI can
    /// check the editor's paste target, then import the images and insert their embeds together.
    pub(crate) async fn prepare_clipboard_paste(
        &self,
        space: Id,
        fragment: Fragment,
    ) -> Result<PreparedPaste> {
        let blobs = self.blobs(space);
        let mut images = Vec::new();
        for Picture { note, title, media_type, bytes } in fragment.images {
            let hash = FileHash::of(&bytes);
            if let Some(source) = self.find_note(note).await
                && self.blobs(source).has(hash)
                && self
                    .note_file(source, note, "image")
                    .await
                    .is_ok_and(|file| file.is_some_and(|(found, _)| found == hash))
            {
                continue;
            }
            let size = bytes.len() as u64;
            let blobs = blobs.clone();
            let file = tokio::task::spawn_blocking(move || -> Result<TempPath> {
                let (path, mut file) = blobs.incoming()?;
                let path = TempPath::try_from_path(path).map_err(Error::Stream)?;
                file.write_all(&bytes)
                    .and_then(|()| file.sync_all())
                    .map_err(|error| Error::io(&*path, error))?;
                Ok(path)
            })
            .await
            .map_err(|error| Error::Protocol(error.to_string()))??;
            images.push(PendingPicture { source: note, title, media_type, hash, size, file });
        }
        let locked = self.space(space).await?.lock_owned().await;
        Ok(PreparedPaste { space, locked, images, markdown: fragment.markdown })
    }
}

impl PreparedPaste {
    pub(crate) fn import_images(&mut self, state: &State) -> Result<&str> {
        if self.images.is_empty() {
            return Ok(&self.markdown);
        }
        let mut existing = HashMap::new();
        for id in self.locked.note_ids() {
            let Ok(note) = self.locked.note(id) else {
                continue;
            };
            if note.type_name == schema::IMAGE
                && let Some(Value::File(hash)) = note.field(&self.locked, "image")
            {
                existing.insert(hash, id);
            }
        }
        let blobs = state.blobs(self.space);
        let mut replacements = HashMap::new();
        for image in std::mem::take(&mut self.images) {
            if !blobs.has(image.hash) {
                let path = blobs.path(image.hash);
                image.file.persist(&path).map_err(|error| Error::io(path, error.error))?;
            }
            let target = if let Some(&target) = existing.get(&image.hash) {
                if self
                    .locked
                    .file(image.hash)
                    .is_some_and(|file| !file.holders.contains_key(&self.locked.machine()))
                {
                    self.locked.set_holding(image.hash, true)?;
                    state.changed_here(self.space);
                }
                target
            } else {
                let target = files::add_file_note(
                    &mut self.locked,
                    image.hash,
                    image.size,
                    &image.title,
                    &image.media_type,
                )?;
                existing.insert(image.hash, target);
                state.reindex_note(self.space, &self.locked, target);
                state.changed_here(self.space);
                target
            };
            replacements.insert(image.source, target);
        }
        clipboard::replace_image_targets(&mut self.markdown, &replacements);
        Ok(&self.markdown)
    }
}
