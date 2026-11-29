# Document highlights

This specification follows [decision ZIB0029][decision]. Portable Document Format (PDF) highlights
are notes in the same space as their source file note.

## Anchor

Each `pdf-highlight` note has these fields. Search indexes `quote` as text and filters on `page` and
`source-id`. The other fields have search mode `none`.

| Name         | Kind            | Value                                            |
| ------------ | --------------- | ------------------------------------------------ |
| `file-hash`  | Text            | The canonical hash of the selected PDF blob.     |
| `page`       | Integer         | A page number starting at 1.                     |
| `quote`      | Text            | The selected text with outer whitespace removed. |
| `rectangles` | List of integer | One or more groups of four coordinates.          |
| `source-id`  | Link            | The note that holds the PDF in its `file` field. |

Each group lists the left, top, right, and bottom coordinates in that order. Coordinates start at
the upper-left corner of the displayed page after the file's crop and page rotation. Multiply each
coordinate's fraction of the displayed width or height by 1,000,000 and round to the nearest
integer. Left is smaller than right, and top is smaller than bottom. All coordinates range from 0 to
1,000,000 inclusive. Use the same coordinates at every zoom level.

The initial body contains the quote as plain text in Markdown, with each run of whitespace replaced
by one space. It also contains a wikilink to the source note with the page number beside it. The
owner can edit this body independently of the anchor.

For new highlights, format the selected text as a Markdown block quote. Keep the line breaks and
collapse each run of whitespace within a line to one space. Prefix each line with `>` and a space,
including empty lines. Put the source link after a blank line outside the block quote.

## Creating and reading highlights

The core accepts a highlight when the source note's `file` field points to the given hash and the
blob has media type `application/pdf`. A repeat of the same page, quote, and ordered rectangles for
that source and hash returns the existing note. Creation writes the note and its fields in one
commit to the space document.

The reader shows only highlights whose source and hash match the displayed file. It skips incomplete
anchors, invalid coordinates, and highlights for pages outside the file. Removing a highlight note
removes its mark. Replacing the source file leaves old highlight notes available through search, but
the reader draws their marks only when it shows that version of the file.

## Platforms

The Linux app shows the PDF in the main window when the owner opens its file note. The owner can
switch between the PDF and the note body without moving to another page. The reader highlights
selectable text on one page at a time. It shows marks on the page when it opens and refreshes them
as changes arrive from other machines. A page without a text layer opens for reading. The core
stores the same anchor regardless of the viewer.

In the Linux reader, double-click a word to select it and triple-click a paragraph to select it.
Dragging after either click extends the selection by whole words or paragraphs on that page. The
reader uses the PDF's text layout to find paragraphs.

## Links to highlights

Write a highlight fragment as `highlight-` followed by the highlight note's canonical identifier.
The target before the fragment is the source file note's identifier. These fragments work in
wikilinks and in `zib:note/` addresses. For example,
`[[01fwhe4ydgfk1shh6w1g60eecf#highlight-01k97krzh1fcx9rk9fhsgt1de7]]` opens the source and scrolls
to the mark named by the highlight note. This uses the existing anchor fields.

The reader resolves the mark only if the highlight belongs to the source and its stored hash matches
the PDF on screen. If the reader can't resolve the mark, it opens the source file note and displays
an error. A client that doesn't recognize the fragment opens the source note.

A new highlight note labels its source link with **Show in PDF** and the page number. In the Linux
app, clicking a plain source link from an earlier highlight note also scrolls to its mark. The Linux
app offers **Copy link** after saving a highlight, which copies a wikilink to the mark.

The Linux reader waits for page sizes and the scroll range before moving the linked mark into view.
It uses estimated page sizes while it measures the document, prioritizes rendering the linked page,
and draws the highlight once the page image is available.

## Continuous reading

The Linux reader lays out pages in order in one scrolling view. Page navigation and a highlight link
move the same scroll position. The reader keeps that position when the owner switches to the note
body and back.

When the owner leaves a PDF, closes its window, or quits, the Linux reader saves the current page
and vertical offset on the note. Opening the same file again restores that location after page
layout. A link to a highlight opens at the mark. With no usable saved location, the reader starts at
the beginning of the document.

When reopening at a saved location, the Linux reader renders the saved page first. It estimates the
heights of other pages and keeps the reading location as their measurements arrive.

## Reading beside the note

The Linux app opens PDF notes with the reader filling the note area. **Show notes** opens the
editable note body and its backlinks beside the reader. The owner can drag the divider to resize the
two panes. **Hide notes** gives the area back to the reader. Both actions keep the current page
open.

The Linux app remembers whether the notes pane shows for each PDF note. Reopening the PDF restores
that setting. A PDF without a saved setting opens with the notes pane hidden.

[decision]: ../decisions/ZIB0029-read-and-highlight-pdfs.md
