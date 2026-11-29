# ZIB0030 View images in notes

## Context

The owner wants to see a picture when opening its note, with the option to edit the note alongside
it. The Linux Portable Document Format (PDF) reader already uses a resizable notes pane and
remembers its visibility for each PDF.

## Decision

Open the original picture in the Linux app and share the PDF reader's editable notes pane. The
picture fits the available space as the pane opens, closes, or changes width.

Use a note setting for image pane visibility so each image remembers its choice when it reopens and
when it moves between spaces or machines. Use the PDF pane's hidden default. The
[space document specification][setting] defines the setting.

[setting]: ../specs/space-document.md#visibility-of-the-image-notes-pane
