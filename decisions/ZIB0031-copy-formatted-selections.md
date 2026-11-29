<!-- vale Google.Headings = NO -->

# ZIB0031 Copy formatted selections

<!-- vale Google.Headings = YES -->

## Context

The editor copies a selection as Markdown. Other apps show the formatting marks, and another
instance of Zib needs access to each image note before it can show the images in the selection.

## Decision

Offer three representations on the clipboard. Keep the selected Markdown as plain text and render it
as Hypertext Markup Language (HTML) for rich-text apps. Use embedded image data in the HTML so
another app can read the pictures from the clipboard. Let the receiving app decide which parts of
the HTML it supports.

Use Concise Binary Object Representation (CBOR) for Zib's own clipboard format. It carries the
Markdown and the original bytes of each image, so another instance can restore the images and keep
Zib's syntax. When an image is already available, keep the existing link or reuse a copy in the
destination space.

The [clipboard specification](../specs/clipboard.md) defines the representations and how to paste
them.

## Rejected alternatives

- **HTML alone.** The receiving editor would have to reconstruct Zib's Markdown extensions and image
  references from HTML.
- **Markdown with paths to images.** The clipboard depends on files the receiver may lack permission
  to read or that exist only on the source machine.
