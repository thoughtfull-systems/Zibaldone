//! Highlights and reading positions anchored to one version of a PDF.

use loro::LoroValue;

use crate::schema::{self, Value};
use crate::space::{FileHash, Note};
use crate::{Error, Id, Result, Space};

const HIGHLIGHT_FRAGMENT: &str = "highlight-";
pub const MEDIA_TYPE: &str = "application/pdf";
const PAGE_UNITS: i32 = 1_000_000;
const READING_POSITION: &str = "linux.pdf-reading-position";

/// The PDF held by a PDF note or an earlier file note.
pub fn file_hash(space: &Space, note: &Note) -> Option<FileHash> {
    if !matches!(note.type_name.as_str(), schema::FILE | schema::PDF) {
        return None;
    }
    let Value::File(hash) = note.field(space, "file")? else { return None };
    (space.file(hash)?.media_type == MEDIA_TYPE).then_some(hash)
}

pub fn highlight_fragment(fragment: &str) -> Option<Id> {
    Id::parse(fragment.strip_prefix(HIGHLIGHT_FRAGMENT)?).ok()
}

pub fn highlight_link(source: Id, highlight: Id, label: &str) -> String {
    let label = crate::body::escape_label(label);
    format!("[[{source}#{HIGHLIGHT_FRAGMENT}{highlight}|{label}]]")
}

pub fn highlight_uri(source: Id, highlight: Id) -> String {
    format!("zib:note/{source}#{HIGHLIGHT_FRAGMENT}{highlight}")
}

/// A page number starting at one and a vertical offset independent of zoom.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ReadingPosition {
    page: u32,
    top: i32,
}

impl ReadingPosition {
    #[allow(clippy::cast_possible_truncation)] // The fraction fits after rounding.
    pub fn new(page: u32, top: f64) -> Option<Self> {
        if page == 0 || !top.is_finite() {
            return None;
        }
        let top = (top.clamp(0.0, 1.0) * f64::from(PAGE_UNITS)).round() as i32;
        Some(Self { page, top })
    }

    pub fn page(self) -> u32 {
        self.page
    }

    pub fn top(self) -> f64 {
        f64::from(self.top) / f64::from(PAGE_UNITS)
    }
}

/// A rectangle in the displayed page, independent of the viewer's zoom.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Rect([i32; 4]);

impl Rect {
    /// Builds a rectangle from fractions of the page width and height, starting at the top left.
    #[allow(clippy::cast_possible_truncation)] // Rounding and clamping fit every edge in i32.
    pub fn from_fractions(edges: [f64; 4]) -> Option<Self> {
        if !edges.iter().all(|edge| edge.is_finite()) {
            return None;
        }
        Self::from_units(
            edges.map(|edge| (edge.clamp(0.0, 1.0) * f64::from(PAGE_UNITS)).round() as i32),
        )
    }

    pub fn fractions(self) -> [f64; 4] {
        self.0.map(|edge| f64::from(edge) / f64::from(PAGE_UNITS))
    }

    fn from_units(edges: [i32; 4]) -> Option<Self> {
        let [left, top, right, bottom] = edges;
        (0 <= left
            && left < right
            && right <= PAGE_UNITS
            && 0 <= top
            && top < bottom
            && bottom <= PAGE_UNITS)
            .then_some(Self(edges))
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Selection {
    pub page: u32,
    pub quote: String,
    pub rectangles: Vec<Rect>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Highlight {
    pub note: Id,
    pub selection: Selection,
}

impl Space {
    pub fn pdf_reading_position(&self, source: Id, hash: FileHash) -> Option<ReadingPosition> {
        let LoroValue::List(value) = self.setting(Some(source), READING_POSITION).ok()?? else {
            return None;
        };
        let [LoroValue::String(file), LoroValue::I64(page), LoroValue::I64(top)] = value.as_slice()
        else {
            return None;
        };
        let page = u32::try_from(*page).ok()?;
        let top = i32::try_from(*top).ok()?;
        (file.as_str() == hash.to_string() && page != 0 && (0..=PAGE_UNITS).contains(&top))
            .then_some(ReadingPosition { page, top })
    }

    /// Records the position if the note still holds the displayed PDF and the position changed.
    pub fn set_pdf_reading_position(
        &mut self,
        source: Id,
        hash: FileHash,
        position: ReadingPosition,
    ) -> Result<bool> {
        let note = match self.note(source) {
            Ok(note) => note,
            Err(Error::NotFound(_)) => return Ok(false),
            Err(error) => return Err(error),
        };
        if file_hash(self, &note) != Some(hash)
            || self.pdf_reading_position(source, hash) == Some(position)
        {
            return Ok(false);
        }
        let value: Vec<LoroValue> = vec![
            hash.to_string().into(),
            i64::from(position.page).into(),
            i64::from(position.top).into(),
        ];
        self.set_setting(Some(source), READING_POSITION, value)?;
        Ok(true)
    }

    /// Creates one highlight note with its anchor, or returns the note for the same selection.
    pub fn add_pdf_highlight(
        &mut self,
        source: Id,
        hash: FileHash,
        selection: Selection,
    ) -> Result<Id> {
        let note = self.note(source)?;
        if file_hash(self, &note) != Some(hash) {
            return Err(Error::Space("the PDF changed since it opened".into()));
        }
        let selection = Selection { quote: selection.quote.trim().to_owned(), ..selection };
        if selection.page == 0 || selection.quote.is_empty() || selection.rectangles.is_empty() {
            return Err(Error::Space("a PDF highlight needs a page and selected text".into()));
        }
        if let Some(highlight) = self
            .pdf_highlights(source, hash)
            .into_iter()
            .find(|highlight| highlight.selection == selection)
        {
            return Ok(highlight.note);
        }
        let page = selection.page;
        let id = Id::generate();
        let link = highlight_link(source, id, &format!("Show in PDF · page {page}"));
        let mut body = String::new();
        for line in selection.quote.lines() {
            let text = line.split_whitespace().collect::<Vec<_>>().join(" ");
            body.push_str("> ");
            body.extend(
                text.chars()
                    .flat_map(|c| c.is_ascii_punctuation().then_some('\\').into_iter().chain([c])),
            );
            body.push('\n');
        }
        body.push('\n');
        body.push_str(&link);
        body.push('\n');
        self.insert_note(
            id,
            schema::PDF_HIGHLIGHT,
            &body,
            &[
                ("file-hash", Value::Text(hash.to_string())),
                ("page", Value::Integer(i64::from(page))),
                ("quote", Value::Text(selection.quote)),
                (
                    "rectangles",
                    Value::List(
                        selection
                            .rectangles
                            .into_iter()
                            .flat_map(|rect| rect.0)
                            .map(|edge| Value::Integer(i64::from(edge)))
                            .collect(),
                    ),
                ),
                ("source-id", Value::Link(source)),
            ],
        )?;
        self.commit();
        Ok(id)
    }

    pub fn pdf_highlights(&self, source: Id, hash: FileHash) -> Vec<Highlight> {
        let mut highlights: Vec<_> = self
            .note_ids()
            .into_iter()
            .filter_map(|id| {
                let map = self.note_map(id).ok()?;
                if map.get("type")?.into_value().ok()?.into_string().ok()?.as_ref()
                    != schema::PDF_HIGHLIGHT
                {
                    return None;
                }
                let note = self.note(id).ok()?;
                if note.field(self, "source-id")? != Value::Link(source) {
                    return None;
                }
                let Value::Text(file_hash) = note.field(self, "file-hash")? else {
                    return None;
                };
                if file_hash.parse::<FileHash>().ok()? != hash {
                    return None;
                }
                let Value::Integer(page) = note.field(self, "page")? else {
                    return None;
                };
                let Value::Text(quote) = note.field(self, "quote")? else {
                    return None;
                };
                let Value::List(edges) = note.field(self, "rectangles")? else {
                    return None;
                };
                let page = u32::try_from(page).ok()?;
                let (rectangles, remainder) = edges.as_chunks::<4>();
                if page == 0
                    || quote.trim().is_empty()
                    || rectangles.is_empty()
                    || !remainder.is_empty()
                {
                    return None;
                }
                let rectangles = rectangles
                    .iter()
                    .map(|edges| match edges {
                        [
                            Value::Integer(l),
                            Value::Integer(t),
                            Value::Integer(r),
                            Value::Integer(b),
                        ] => Rect::from_units([
                            (*l).try_into().ok()?,
                            (*t).try_into().ok()?,
                            (*r).try_into().ok()?,
                            (*b).try_into().ok()?,
                        ]),
                        _ => None,
                    })
                    .collect::<Option<Vec<_>>>()?;
                Some(Highlight { note: id, selection: Selection { page, quote, rectangles } })
            })
            .collect();
        highlights.sort_unstable_by_key(|highlight| (highlight.selection.page, highlight.note));
        highlights
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::body;
    use crate::files::add_file_note;

    #[test]
    fn reading_position_belongs_to_the_note_and_file_version() {
        let mut space = Space::create(Id::generate()).unwrap();
        let hash = FileHash::of(b"%PDF original");
        let note = add_file_note(&mut space, hash, 13, "Report.pdf", MEDIA_TYPE).unwrap();
        let copy = add_file_note(&mut space, hash, 13, "Copy.pdf", MEDIA_TYPE).unwrap();
        let position = ReadingPosition::new(3, 0.456_789).unwrap();
        assert!(space.set_pdf_reading_position(note, hash, position).unwrap());
        assert!(!space.set_pdf_reading_position(note, hash, position).unwrap());
        let mut reopened = Space::open(&space.snapshot().unwrap(), Id::generate()).unwrap();
        assert_eq!(reopened.pdf_reading_position(note, hash), Some(position));
        assert_eq!(reopened.pdf_reading_position(copy, hash), None);
        let revised = FileHash::of(b"%PDF revised");
        reopened.add_file(revised, 12, MEDIA_TYPE).unwrap();
        reopened.set_field(note, "file", &Value::File(revised)).unwrap();
        assert_eq!(reopened.pdf_reading_position(note, revised), None);
        assert!(!reopened.set_pdf_reading_position(note, hash, position).unwrap());
    }

    #[test]
    fn anchor_survives_sync_and_matches_the_source_and_file_version() {
        let mut space = Space::create(Id::generate()).unwrap();
        let original = FileHash::of(b"%PDF original");
        let revised = FileHash::of(b"%PDF revised");
        let source =
            add_file_note(&mut space, original, 13, "Report.pdf", "application/pdf").unwrap();
        let copy = add_file_note(&mut space, original, 13, "Copy.pdf", "application/pdf").unwrap();
        let mut peer = Space::open(&space.snapshot().unwrap(), Id::generate()).unwrap();
        let selection = Selection {
            page: 2,
            quote: "A [quoted]  passage.\r\n\r\nOn two lines.".to_owned(),
            rectangles: vec![
                Rect::from_fractions([0.10, 0.15, 0.80, 0.18]).unwrap(),
                Rect::from_fractions([0.10, 0.19, 0.40, 0.22]).unwrap(),
            ],
        };
        let note = space.add_pdf_highlight(source, original, selection.clone()).unwrap();
        assert_eq!(space.add_pdf_highlight(source, original, selection.clone()).unwrap(), note);
        let updates = space.updates_since(&peer.version()).unwrap().unwrap();
        peer.import_checked(&updates).unwrap();
        assert_eq!(
            peer.pdf_highlights(source, original),
            vec![Highlight { note, selection: selection.clone() }]
        );
        let body = peer.note(note).unwrap().body;
        let (quote, _) = body.split_once("\n\n").unwrap();
        assert_eq!(quote, "> A \\[quoted\\] passage\\.\n> \n> On two lines\\.");
        assert_eq!(body::link_targets(&body), [source].into());
        let link = body::wikilinks(&body).remove(0);
        assert_eq!(link.fragment.as_deref().and_then(highlight_fragment), Some(note));
        assert_eq!(peer.pdf_highlights(copy, original), []);

        peer.add_file(revised, 12, "application/pdf").unwrap();
        peer.set_field(source, "file", &Value::File(revised)).unwrap();
        assert_eq!(peer.pdf_highlights(source, revised), []);
        assert!(peer.add_pdf_highlight(source, original, selection).is_err());
        assert_eq!(peer.pdf_highlights(source, original).len(), 1);

        peer.delete_note(note).unwrap();
        assert_eq!(peer.pdf_highlights(source, original), []);
    }
}
