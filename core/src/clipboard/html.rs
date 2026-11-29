//! Renders the note's markup as a clipboard HTML fragment.

use std::collections::HashMap;
use std::fmt::Write as _;

use crate::Id;
use crate::body::Alignment;
use crate::markup::{self, Block, Inline};

#[derive(Default)]
pub struct HtmlRefs {
    pub images: HashMap<Id, String>,
    pub titles: HashMap<Id, String>,
}

pub fn html(markdown: &str, refs: &HtmlRefs) -> String {
    let mut writer = Writer { refs, out: String::new() };
    writer.blocks(&markup::parse(markdown));
    writer.out
}

struct Writer<'a> {
    refs: &'a HtmlRefs,
    out: String,
}

impl Writer<'_> {
    fn blocks(&mut self, blocks: &[Block]) {
        for block in blocks {
            match block {
                Block::Heading { level, content } => {
                    self.span(&format!("h{level}"), content);
                }
                Block::Paragraph(content) => self.span("p", content),
                Block::Quote(content) => {
                    self.out.push_str("<blockquote>");
                    self.blocks(content);
                    self.out.push_str("</blockquote>");
                }
                Block::List { start, items } => {
                    let tag = if let Some(start) = start {
                        let _ = write!(self.out, "<ol start=\"{start}\">");
                        "ol"
                    } else {
                        self.out.push_str("<ul>");
                        "ul"
                    };
                    for item in items {
                        self.out.push_str("<li>");
                        if let Some(checked) = item.checked {
                            self.out.push_str(if checked { "☑ " } else { "☐ " });
                        }
                        match item.blocks.as_slice() {
                            [Block::Paragraph(content)] => self.inlines(content),
                            blocks => self.blocks(blocks),
                        }
                        self.out.push_str("</li>");
                    }
                    let _ = write!(self.out, "</{tag}>");
                }
                Block::Code { text, .. } | Block::Math(text) | Block::Diagram(text) => {
                    self.literal("pre", text);
                }
                Block::Table { header_rows, header_columns, alignments, rows } => {
                    self.out.push_str("<table><tbody>");
                    for (row, cells) in rows.iter().enumerate() {
                        self.out.push_str("<tr>");
                        for (column, cell) in cells.iter().enumerate() {
                            let tag = if row < *header_rows || column < *header_columns {
                                "th"
                            } else {
                                "td"
                            };
                            let align = match alignments.get(column) {
                                Some(Alignment::Center) => "center",
                                Some(Alignment::Right) => "right",
                                _ => "left",
                            };
                            let _ = write!(
                                self.out,
                                "<{tag} style=\"border:1px solid #bbb;text-align:{align}\">"
                            );
                            self.blocks(cell);
                            let _ = write!(self.out, "</{tag}>");
                        }
                        self.out.push_str("</tr>");
                    }
                    self.out.push_str("</tbody></table>");
                }
                Block::Rule => self.out.push_str("<hr>"),
                Block::Html(text) => self.literal("p", text),
            }
        }
    }

    fn inlines(&mut self, inlines: &[Inline]) {
        for inline in inlines {
            match inline {
                Inline::Text(text) => escape(&mut self.out, text),
                Inline::Code(text) => self.literal("code", text),
                Inline::Math { source, .. } => self.literal("code", source),
                Inline::Emphasis(content) => self.span("em", content),
                Inline::Strong(content) => self.span("strong", content),
                Inline::Strikethrough(content) => self.span("s", content),
                Inline::Underline(content) => self.span("u", content),
                Inline::Highlight(content) => {
                    self.out.push_str("<span style=\"background-color:#fff2cc\">");
                    self.inlines(content);
                    self.out.push_str("</span>");
                }
                Inline::Link { url, content }
                    if allowed_url(url, &["http", "https", "mailto", "zib"]) =>
                {
                    self.link(url, content);
                }
                Inline::Link { content, .. } => self.inlines(content),
                Inline::Image { url, alt } if allowed_url(url, &["http", "https"]) => {
                    self.image(url, alt);
                }
                Inline::Image { alt, .. } => escape(&mut self.out, alt),
                Inline::WikiLink { target, label } => {
                    let label = label.clone().unwrap_or_else(|| self.title(*target));
                    self.link(&format!("zib:note/{target}"), &label);
                }
                Inline::Embed { target, label } => {
                    if let Some(src) = self.refs.images.get(target) {
                        let alt = label.as_deref().map_or_else(
                            || markup::flatten_text(&self.title(*target)),
                            |text| markup::flatten_text(&markup::inline_markdown(text)),
                        );
                        self.image(src, &alt);
                    } else {
                        let label = label
                            .as_deref()
                            .map_or_else(|| self.title(*target), markup::inline_markdown);
                        self.link(&format!("zib:note/{target}"), &label);
                    }
                }
                Inline::SoftBreak => self.out.push(' '),
                Inline::HardBreak => self.out.push_str("<br>"),
            }
        }
    }

    fn title(&self, target: Id) -> Vec<Inline> {
        self.refs.titles.get(&target).map_or_else(
            || vec![Inline::Text(target.to_string())],
            |title| markup::inline_markdown(title),
        )
    }

    fn image(&mut self, src: &str, alt: &str) {
        self.out.push_str("<img src=\"");
        escape(&mut self.out, src);
        self.out.push_str("\" alt=\"");
        escape(&mut self.out, alt);
        self.out.push_str("\">");
    }

    fn link(&mut self, url: &str, content: &[Inline]) {
        self.out.push_str("<a href=\"");
        escape(&mut self.out, url);
        self.out.push_str("\">");
        self.inlines(content);
        self.out.push_str("</a>");
    }

    fn literal(&mut self, tag: &str, text: &str) {
        let _ = write!(self.out, "<{tag}>");
        escape(&mut self.out, text);
        let _ = write!(self.out, "</{tag}>");
    }

    fn span(&mut self, tag: &str, content: &[Inline]) {
        let _ = write!(self.out, "<{tag}>");
        self.inlines(content);
        let _ = write!(self.out, "</{tag}>");
    }
}

fn allowed_url(url: &str, schemes: &[&str]) -> bool {
    url::Url::parse(url).is_ok_and(|url| schemes.contains(&url.scheme()))
}

fn escape(out: &mut String, text: &str) {
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(ch),
        }
    }
}
