//! Paragraph selection from Poppler's text layout for one displayed page.

use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};

use zib_core::pdf::{Rect, Selection};

const MAX_LAYOUT_BYTES: u64 = 16 * 1024 * 1024;

pub(super) struct Paragraphs(Vec<Paragraph>);

struct Paragraph {
    bounds: [f64; 4],
    quote: String,
    rectangles: Vec<Rect>,
}

impl Paragraphs {
    pub fn read(path: &Path, page: u32) -> Option<Self> {
        let page = page.to_string();
        let mut child = Command::new("pdftotext")
            .args(["-bbox-layout", "-cropbox", "-enc", "UTF-8", "-f", &page, "-l", &page])
            .arg(path)
            .arg("-")
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let mut output = String::new();
        let pipe = child.stdout.take().expect("pdftotext has a pipe");
        let complete = pipe
            .take(MAX_LAYOUT_BYTES + 1)
            .read_to_string(&mut output)
            .is_ok_and(|len| len as u64 <= MAX_LAYOUT_BYTES);
        if !complete {
            let _ = child.kill();
        }
        if !child.wait().ok()?.success() || !complete {
            return None;
        }
        Self::parse(&output)
    }

    fn parse(output: &str) -> Option<Self> {
        // The bounding box document's standard HTML declaration precedes the text layout.
        let document = roxmltree::Document::parse(&output[output.find("<html")?..]).ok()?;
        let page = document.descendants().find(|node| node.tag_name().name() == "page")?;
        let width: f64 = page.attribute("width")?.parse().ok()?;
        let height: f64 = page.attribute("height")?.parse().ok()?;
        if !width.is_finite() || !height.is_finite() || width <= 0.0 || height <= 0.0 {
            return None;
        }
        let bounds = |node: roxmltree::Node<'_, '_>| {
            let coordinate = |name: &str, size: f64| {
                let value = node.attribute(name)?.parse::<f64>().ok()? / size;
                value.is_finite().then_some(value)
            };
            Some([
                coordinate("xMin", width)?,
                coordinate("yMin", height)?,
                coordinate("xMax", width)?,
                coordinate("yMax", height)?,
            ])
        };
        let paragraphs = page
            .descendants()
            .filter(|node| node.tag_name().name() == "block")
            .filter_map(|block| {
                let mut lines = Vec::new();
                let mut rectangles = Vec::new();
                for line in block.children().filter(|node| node.tag_name().name() == "line") {
                    let Some(rectangle) = bounds(line).and_then(Rect::from_fractions) else {
                        continue;
                    };
                    let words: Vec<_> = line
                        .children()
                        .filter(|node| node.tag_name().name() == "word")
                        .filter_map(|word| word.text())
                        .collect();
                    if !words.is_empty() {
                        lines.push(words.join(" "));
                        rectangles.push(rectangle);
                    }
                }
                let bounds = bounds(block)?;
                (!lines.is_empty()).then(|| Paragraph {
                    bounds,
                    quote: lines.join("\n"),
                    rectangles,
                })
            })
            .collect();
        Some(Self(paragraphs))
    }

    pub fn select(&self, page: u32, from: (f64, f64), to: (f64, f64)) -> Option<Selection> {
        let origin = self.0.iter().position(|paragraph| paragraph.distance(from) <= 0.0)?;
        // The pointer can be in the gap between paragraphs or out past the page while dragging.
        let end = self
            .0
            .iter()
            .enumerate()
            .min_by(|(_, a), (_, b)| a.distance(to).total_cmp(&b.distance(to)))?
            .0;
        let paragraphs = &self.0[origin.min(end)..=origin.max(end)];
        let quote = paragraphs
            .iter()
            .map(|paragraph| paragraph.quote.as_str())
            .collect::<Vec<_>>()
            .join("\n\n");
        let rectangles =
            paragraphs.iter().flat_map(|paragraph| paragraph.rectangles.iter().copied()).collect();
        Some(Selection { page, quote, rectangles })
    }
}

impl Paragraph {
    fn distance(&self, (x, y): (f64, f64)) -> f64 {
        let [left, top, right, bottom] = self.bounds;
        (left - x).max(x - right).max(0.0).hypot((top - y).max(y - bottom).max(0.0))
    }
}
