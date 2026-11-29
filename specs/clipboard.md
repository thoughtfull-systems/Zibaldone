# Clipboard

This specification follows [decision ZIB0031][decision].

## Copy and cut

The clipboard offers the exact Markdown selection as plain text. It also offers a formatted
selection that can include formatting marks from just outside the selection to keep the selected
text styled. Cut copies the same data as copy.

Zib encodes its own clipboard format in Concise Binary Object Representation (CBOR).

- `text/html` carries an HTML fragment in UTF-8. Available embedded pictures use image data Uniform
  Resource Locators (URLs). Links to Zib notes use the note uniform resource identifier defined in
  the [identifiers specification](identifiers.md#uris).
- `application/vnd.zibaldone.fragment+cbor` carries one CBOR map with the keys `images` and
  `markdown`. The `markdown` value is the formatted selection as text. The `images` value is an
  array of maps, possibly empty, with one entry per available embedded image note. Each entry has a
  `bytes` byte string with the original image, plus text entries `media_type` with the image's media
  type, `note` with its original identifier, and `title` with its Markdown title. The media type
  starts with `image/`. Writers use the canonical form of the identifier. The encoded fragment has a
  maximum size of 134,217,728 bytes.

The clipboard can offer Markdown while loading images. An unreadable image stays a reference to its
original note.

## Paste into Zib

The editor uses the CBOR fragment when it can read it. Otherwise, the editor can paste an image from
an image-only clipboard or read plain text.

For each image in a fragment, the editor keeps the source identifier if it can already read the same
image through it. Otherwise, it reuses an image with the same file hash in the destination space or
creates an image note there. The editor replaces the identifier in each affected embed. The rest of
the fragment's Markdown stays intact. Paste inserts the text as one editor operation. If the editor
switches notes or the text at the selection changes while a paste is pending, the editor abandons
the paste.

## Platforms

On Linux, Copy and Cut write these representations to the regular clipboard. The primary selection
continues to offer plain text.

[decision]: ../decisions/ZIB0031-copy-formatted-selections.md
