//! The clipboard fragment that carries a Markdown selection and the pictures it embeds.

mod html;

use std::collections::{BTreeSet, HashMap};
use std::ops::Range;

use serde::{Deserialize, Serialize};

use crate::body;
use crate::editing::{self, Span, Style};
use crate::{Error, Id, Result};

pub use html::{HtmlRefs, html};

pub const MIME: &str = "application/vnd.zibaldone.fragment+cbor";
pub const MAX_BYTES: usize = 128 * 1024 * 1024;

/// The exact selection stays available as plain text. Rich targets also get the formatting
/// delimiters outside the selection when an edge falls in the middle of a formatted span.
pub fn formatted_selection(body: &str, range: Range<usize>) -> String {
    let selected = &body[range.clone()];
    if selected.is_empty() || range == (0..body.len()) {
        return selected.to_owned();
    }
    let mut before = Vec::new();
    let mut after = Vec::new();
    for Span { style, syntax, .. } in editing::spans(body) {
        if !matches!(
            style,
            Style::Code
                | Style::Emphasis
                | Style::Heading(_)
                | Style::Highlight
                | Style::Strikethrough
                | Style::Strong
                | Style::Underline
        ) {
            continue;
        }
        let [open, close] = syntax.as_slice() else {
            continue;
        };
        if range.start < close.start && range.end > open.end {
            if open.start < range.start && open.end <= range.start {
                before.push(open.clone());
            }
            if close.end > range.end && close.start >= range.end {
                after.push(close.clone());
            }
        }
    }
    let mut markdown = String::new();
    before.sort_unstable_by_key(|r| r.start);
    after.sort_unstable_by_key(|r| r.start);
    for prefix in before {
        markdown.push_str(&body[prefix]);
    }
    markdown.push_str(selected);
    for suffix in after {
        markdown.push_str(&body[suffix]);
    }
    markdown
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Fragment {
    pub markdown: String,
    pub images: Vec<Picture>,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Picture {
    pub note: Id,
    pub title: String,
    pub media_type: String,
    #[serde(with = "serde_bytes")]
    pub bytes: Vec<u8>,
}

impl Fragment {
    pub fn encode(&self) -> Result<Vec<u8>> {
        let mut bytes = Vec::new();
        ciborium::into_writer(self, &mut bytes)
            .map_err(|error| Error::Protocol(error.to_string()))?;
        check_size(bytes.len())?;
        Ok(bytes)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self> {
        check_size(bytes.len())?;
        let mut reader = bytes;
        let fragment: Self = ciborium::from_reader(&mut reader)
            .map_err(|error| Error::Protocol(error.to_string()))?;
        let embeds = image_targets(&fragment.markdown);
        let mut seen = BTreeSet::new();
        if !reader.is_empty()
            || fragment.images.iter().any(|image| {
                image.bytes.is_empty()
                    || !image.media_type.starts_with("image/")
                    || !embeds.contains(&image.note)
                    || !seen.insert(image.note)
            })
        {
            return Err(Error::Protocol("Invalid clipboard images".into()));
        }
        Ok(fragment)
    }
}

/// An identifier appears at most once in the fragment's attachments, in identifier order.
pub fn image_targets(markdown: &str) -> BTreeSet<Id> {
    body::wikilinks(markdown)
        .into_iter()
        .filter(|link| link.embed)
        .map(|link| link.target)
        .collect()
}

/// Changes the identifier in each imported image's embed, retaining its caption and fragment.
pub fn replace_image_targets(markdown: &mut String, replacements: &HashMap<Id, Id>) {
    for link in body::wikilinks(markdown).into_iter().rev().filter(|link| link.embed) {
        let Some(replacement) = replacements.get(&link.target).filter(|&&id| id != link.target)
        else {
            continue;
        };
        let start = link.range.start + 3;
        let inner = &markdown[start..link.range.end - 2];
        let target = inner.split(['#', '|']).next().expect("the embed has a target").trim();
        let offset = inner.len() - inner.trim_start().len();
        markdown
            .replace_range(start + offset..start + offset + target.len(), &replacement.to_string());
    }
}

fn check_size(size: usize) -> Result<()> {
    if size > MAX_BYTES {
        Err(Error::Protocol("Clipboard fragment exceeds 128 MiB".into()))
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_formatting_when_copy_starts_and_ends_inside_spans() {
        let markdown = "An **important** detail with ==a highlight here==.";
        let start = markdown.find("portant").unwrap();
        let end = markdown.find(" here").unwrap();
        let selection = formatted_selection(markdown, start..end);
        assert_eq!(selection, "**portant** detail with ==a highlight==");
        let html = html(&selection, &HtmlRefs::default());
        assert!(html.contains("<strong>portant</strong>"));
        assert!(html.contains("background-color:#fff2cc\">a highlight</span>"));
    }

    #[test]
    fn rewrites_only_complete_image_embeds_and_preserves_their_labels() {
        let source = Id::generate();
        let new = Id::generate();
        let embed = format!("![[ {source}#detail|a \\| b ]]");
        let link = format!("[[{source}]]");
        let original = format!("{embed} {link} `{embed}` {embed}");
        let fragment = Fragment {
            markdown: original.clone(),
            images: vec![Picture {
                note: source,
                title: "A picture".into(),
                media_type: "image/png".into(),
                bytes: vec![0, 255, 2],
            }],
        };
        let fragment = Fragment::decode(&fragment.encode().unwrap()).unwrap();
        let mut markdown = fragment.markdown;
        replace_image_targets(&mut markdown, &HashMap::from([(source, new)]));
        let new_embed = format!("![[ {new}#detail|a \\| b ]]");
        assert_eq!(markdown, format!("{new_embed} {link} `{embed}` {new_embed}"));
        assert_eq!(fragment.images[0].bytes, vec![0, 255, 2]);
    }
}
