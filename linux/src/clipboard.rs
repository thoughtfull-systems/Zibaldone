//! Publishes the formats a paste target can choose from on the GTK clipboard.

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use adw::prelude::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use gtk::subclass::prelude::ObjectSubclassIsExt;
use gtk::{gdk, glib};
use tokio::sync::OnceCell;
use zib_core::clipboard::{self, Fragment, HtmlRefs, Picture};
use zib_core::{Id, Result};

use crate::app::core;
use crate::state::State;

const HTML: &str = "text/html";

pub(crate) fn copy(
    clipboard: &gdk::Clipboard,
    plain: &str,
    markdown: String,
    state: Option<Arc<State>>,
) -> bool {
    let provider: Provider = glib::Object::new();
    let source = Rc::new(Source { markdown, state, loaded: OnceCell::new() });
    let _ = provider.imp().source.set(source.clone());
    let formats = gdk::ContentProvider::new_union(&[
        provider.upcast(),
        gdk::ContentProvider::for_value(&plain.to_value()),
    ]);
    if clipboard.set_content(Some(&formats)).is_err() {
        return false;
    }
    glib::spawn_future_local(async move {
        source.load().await;
    });
    true
}

pub(crate) async fn read(clipboard: &gdk::Clipboard) -> Option<Fragment> {
    let (stream, _) =
        clipboard.read_future(&[clipboard::MIME], glib::Priority::DEFAULT).await.ok()?;
    let mut data = Vec::new();
    loop {
        let bytes = stream.read_bytes_future(64 * 1024, glib::Priority::DEFAULT).await.ok()?;
        if bytes.is_empty() {
            return Fragment::decode(&data).ok();
        }
        if data.len() + bytes.len() > clipboard::MAX_BYTES {
            return None;
        }
        data.extend_from_slice(&bytes);
    }
}

struct Source {
    markdown: String,
    state: Option<Arc<State>>,
    loaded: OnceCell<Loaded>,
}

struct Loaded {
    fragment: Fragment,
    titles: HashMap<Id, String>,
}

impl Source {
    async fn load(&self) -> &Loaded {
        self.loaded
            .get_or_init(|| async {
                let markdown = self.markdown.clone();
                let (images, titles) = if let Some(state) = &self.state {
                    let state = state.clone();
                    let targets: Vec<_> =
                        zib_core::body::link_targets(&markdown).into_iter().collect();
                    let embeds = clipboard::image_targets(&markdown);
                    core(async move {
                        let titles = state.titles(&targets).await;
                        let images = state.clipboard_images(embeds, &titles).await;
                        (images, titles)
                    })
                    .await
                } else {
                    (Vec::new(), HashMap::new())
                };
                Loaded { fragment: Fragment { markdown, images }, titles }
            })
            .await
    }

    async fn data(&self, mime: &str) -> Result<Vec<u8>> {
        let loaded = self.load().await;
        if mime == clipboard::MIME {
            loaded.fragment.encode()
        } else {
            let images = loaded
                .fragment
                .images
                .iter()
                .filter_map(|image| Some((image.note, data_url(image)?)))
                .collect();
            let refs = HtmlRefs { images, titles: loaded.titles.clone() };
            Ok(clipboard::html(&loaded.fragment.markdown, &refs).into_bytes())
        }
    }
}

fn data_url(image: &Picture) -> Option<String> {
    let bytes = &image.bytes;
    let media = match image::guess_format(bytes) {
        Ok(image::ImageFormat::Gif) => "image/gif",
        Ok(image::ImageFormat::Jpeg) => "image/jpeg",
        Ok(image::ImageFormat::Png) => "image/png",
        Ok(image::ImageFormat::WebP) => "image/webp",
        _ => {
            let texture = gdk::Texture::from_bytes(&glib::Bytes::from(bytes.as_slice())).ok()?;
            return Some(format!(
                "data:image/png;base64,{}",
                STANDARD.encode(texture.save_to_png_bytes())
            ));
        }
    };
    Some(format!("data:{media};base64,{}", STANDARD.encode(bytes)))
}

glib::wrapper! {
    pub struct Provider(ObjectSubclass<imp::Provider>) @extends gdk::ContentProvider;
}

mod imp {
    use std::cell::OnceCell;
    use std::future::Future;
    use std::pin::Pin;
    use std::rc::Rc;

    use gtk::gdk::subclass::prelude::*;
    use gtk::prelude::*;
    use gtk::{gdk, gio, glib};
    use zib_core::clipboard;

    use super::{HTML, Source};

    #[derive(Default)]
    pub struct Provider {
        pub(super) source: OnceCell<Rc<Source>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Provider {
        const NAME: &'static str = "ZibClipboardProvider";
        type Type = super::Provider;
        type ParentType = gdk::ContentProvider;
    }

    impl ObjectImpl for Provider {}

    impl ContentProviderImpl for Provider {
        fn formats(&self) -> gdk::ContentFormats {
            gdk::ContentFormats::new(&[HTML, clipboard::MIME])
        }

        fn storable_formats(&self) -> gdk::ContentFormats {
            self.formats()
        }

        fn write_mime_type_future(
            &self,
            mime_type: &str,
            stream: &gio::OutputStream,
            priority: glib::Priority,
        ) -> Pin<Box<dyn Future<Output = std::result::Result<(), glib::Error>> + 'static>> {
            let mime_type = mime_type.to_owned();
            let source = self.source.get().cloned();
            let stream = stream.clone();
            Box::pin(async move {
                let source = source.expect("clipboard source set before publishing");
                let data = source.data(&mime_type).await.map_err(|error| {
                    glib::Error::new(gio::IOErrorEnum::Failed, &error.to_string())
                })?;
                let (_, _, error) =
                    stream.write_all_future(data, priority).await.map_err(|(_, e)| e)?;
                error.map_or(Ok(()), Err)
            })
        }
    }
}
