# ZIB0029 Read and highlight PDFs

## Context

The owner wants to read Portable Document Format (PDF) files in Zib and highlight passages while
reading. Zib already imports PDFs as file notes and extracts text and thumbnails. The Linux app
opens the file in the desktop's default viewer. [Decision ZIB0004][files] keeps file bytes immutable
and puts annotations in notes.

## Decision

Import PDFs as `pdf` notes. Store the original in `file` and use the same text and thumbnail
derivations as earlier PDF imports. The reader also opens PDFs it already holds in `file` notes.
Embeds show the first-page thumbnail and open the document on activation.

Show the PDF when its note opens. Poppler renders the current page on Linux. It maps a text
selection to a quote and rectangles. The pane handles navigation, zoom, and selection. The owner can
open and resize an editable note pane beside the reader. Zib already uses Poppler's command-line
tools for text and thumbnails.

Save each highlight as its own `pdf-highlight` note in the source's space. A highlight holds the
quote, the source note identifier, the file hash, the page number, and rectangles relative to the
displayed page. Zib draws the rectangles when it displays that version of the file. The note appears
in search and links to the source. Highlights sync with the rest of the space.

Use the highlight note's identifier as a fragment on the source note's link. It survives edits to
the highlight's note body and keeps working across devices. The source identifier still names the
file note for backlinks and for readers that open the whole note. The reader scrolls continuously
and renders pages near the viewport.

The Linux reader opens the PDF and renders its pages on a background thread. It displays the local
first-page thumbnail when available while the worker renders a sharper page. The reader creates page
widgets near the viewport and keeps a bounded cache of rendered pages.

The [PDF highlights specification][highlights] defines the anchor and the reader's behavior.

## Rejected alternatives

- **Papers.** The viewer supplies GTK navigation and selection. Its libraries lack a compatible
  standalone Rust binding for this build.
- **A browser viewer.** PDF.js and EmbedPDF offer rendering, selection, and annotation tools. On
  Linux they require a browser engine and a bridge between the viewer and the core.
- **Write an annotated file for each highlight.** Saving a new file after every selection changes
  the hash, transfers the PDF again, and makes it harder to merge independently added highlights.

## Consequences

- The Linux packages link Poppler's GLib library. The Rust core owns the shared note format.
- The reader highlights text within one page at a time. Image-only pages need text recognition or a
  separate tool for selecting an area.

[files]: ZIB0004-storage-and-sync-of-files.md
[highlights]: ../specs/pdf-highlights.md
