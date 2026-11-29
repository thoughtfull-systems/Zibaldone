# Built-in types

This specification lists the note types that releases define and write into every space, with their
fields. The [schemas specification](schemas.md) defines how a space stores each schema, and
[decision ZIB0002](../decisions/ZIB0002-note-types-and-schemas.md) explains why releases define the
types. Types and fields join this list over time, and never leave it.

## `note`

An ordinary note: every note the owner writes from scratch is a `note`. It has no fields: its body
is all it holds, and its title comes from the body's first line that isn't blank, as for every type.
It has no preview.

## `file`

A file of any kind that has no more specific type, such as a PDF, a spreadsheet, or an archive.

Every field is of the file kind, so its value is the hash of a blob, as the
[space document specification](space-document.md#field-values) says. The note holds the file
directly, with no other note between.

- **`file`** holds the file itself. Its search mode is `none`.
- **`text`** holds the file's extracted text, so search finds the note by the file's contents. Its
  search mode is `text`, its `derivation` is `text`, and it's `derived-from` the `file` field.
- **`thumbnail`** holds a small image of the file's first page, for files a machine can draw. Its
  search mode is `none`, its `derivation` is `thumbnail`, it's `derived-from` the `file` field, and
  it's the type's `preview`.

## `image`

A picture, such as a photo, a scan, or a diagram from another tool.

Every field is of the file kind, so its value is the hash of a blob, as the
[space document specification](space-document.md#field-values) says. The note holds the file
directly, with no other note between.

- **`image`** holds the picture itself. Its search mode is `none`, and it `accepts` `image/*`.
- **`thumbnail`** holds a smaller copy, for lists and previews on machines that don't hold the
  picture. Its search mode is `none`, its `derivation` is `thumbnail`, it's `derived-from` the
  `image` field, and it's the type's `preview`.

An `image` note's body can describe the picture, which search indexes like any body.

### Opening images on Linux

When an image note opens, the Linux app displays the picture from its `image` field in the note
area. It fits the picture to the available space and preserves its proportions. **Show notes** opens
the editable note body and its backlinks to the right of the picture. The owner can drag the divider
to resize the panes. **Hide notes** gives the space back to the image. The app restores each note's
last choice using the [image notes pane setting][image-notes-pane].

## Adding files

When the owner adds a file to a space, by dropping, pasting, sharing, or picking it, the app creates
one note for it, in one commit with the blob's entry in `files`:

- A file whose media type starts with `image/` becomes an `image` note, with the blob in `image`.
- Any other file becomes a `file` note, with the blob in `file`.
- The note's body starts with the file's name, which becomes its title, followed by a blank line.

The derived fields stay empty until a machine that can run their derivations fills them.

## Embeds

`![[id]]` shows each type as [decision ZIB0005](../decisions/ZIB0005-note-identifiers-and-links.md)
describes:

- An `image` note shows its picture at the width of the text, from `image` on a machine that holds
  the blob, and from `thumbnail` until it arrives.
- A `file` note shows its title and its thumbnail, if it has one, and opens the file when the owner
  activates it.
- A `note` shows its title.

An editor that lays images out inside its text draws each available picture on the text's baseline,
at its natural size, shrinking it in proportion when it exceeds the text width. The picture stands
for the entire source range of the embed. The source shows when the selection touches that range,
including either edge. The source occupies the same inline position as the picture, on the text's
baseline. The picture moves up by a text line to make room. The inline position reserves the width
of whichever is wider, the picture or the source, so following text moves right or wraps when the
source needs more room. A missing or unreadable picture keeps the link text.

## `agent-transcript`

An archived agent conversation, as the [agent specification](agent.md#transcripts) defines it. It
has no fields and no preview. Its title comes from its body's first line, as for every note. The
owner can edit, move, and delete it like an ordinary note. It can't become a live agent session.

## `article`

An article captured from the web. The body holds the title and content as markdown, and can embed
the captured pictures. The app can show articles as curios, which are works by other people.

- **`authors`:** a list of text in source order, with search mode `text`.
- **`captured-at`:** a timestamp for the capture action, with search mode `filter`.
- **`published-on`:** the publication date as given by the source, with search mode `filter`.
- **`url`:** the captured tab's web address as text, with search mode `filter`.

An import sets `captured-at` and `url` and sets `authors` and `published-on` when it has values.

## Source fields for files and images

The `file` and `image` types also define the optional `authors`, `captured-at`, `published-on`, and
`url` fields with the same kinds and search modes as `article`. A web PDF import fills these fields
as the [web clipper specification](web-clipper.md#source-fields-for-pdfs) describes.

## `video`

A video captured from the web. Its body holds the title, description, and timestamped transcript
when available. It defines the same fields as `article`. The author's name is the channel name when
the source provides it. The [web clipper specification](web-clipper.md#import-request-for-videos)
describes video imports.

## Platforms

No platform differs in the types it defines. Which derivations each platform runs is in the
[schemas specification](schemas.md#platforms).

## `project` and `task`

Projects hold design notes and organize tasks and child projects. Tasks hold their own markdown and
can belong to a project or another task, or stand alone. Their types never change.

Both types define these optional fields with search mode `filter`:

- **`due-on`:** date. An explicit due date that overrides inheritance.
- **`parent-id`:** link. A project parent for a project, or a project or task parent for a task.
- **`scheduled-on`:** date. An explicit availability date that overrides inheritance.

The `task` type also defines **`completed-on`**, a date with search mode `filter`. A valid date
means completed; an absent or invalid value means incomplete. Neither type has a preview. The
[projects and tasks specification](projects-and-tasks.md) defines parent validation, inheritance,
completion, and their search behavior.

Projects also define `completed-on` as an optional date with search mode `filter`. A valid date
means completed. A missing or invalid date leaves the project incomplete.

## Work status fields

Projects and tasks also define `status` as a choice with values `maybe`, `someday`, and `waiting`,
and `waiting-for` as text. Both use search mode `filter`. The
[work specification](projects-and-tasks.md#work-status) defines their effective values.

The `status` choice also accepts `none`. It stops status inheritance while leaving the item
available. The [status overrides rules](projects-and-tasks.md#status-overrides) define search and
menu behavior.

## Task occurrence notes

A recurring task occurrence uses the `task` type and stores its series link in `series-id`. Task
fields include `recurrence` as a boolean, `recurrence-on`, `skipped-on`, and `superseded-on` as
dates, and `series-id` as a link. These fields use search mode `filter`. The
[recurring tasks specification](recurring-tasks.md) defines their storage and search behavior.

## `pdf-highlight`

A text highlight in a PDF file. It has no preview. The
[PDF highlights specification](pdf-highlights.md) defines its fields and their search modes.

## `pdf`

A PDF imported from a local file or captured from the web. Current imports with media type
`application/pdf` create a `pdf` note. Earlier captures that use the `file` type keep their type and
open in the same reader.

- **`file`** holds the original document. It accepts `application/pdf` and has search mode `none`.
- **`text`** derives text from `file` using the `text` derivation. Its search mode is `text`.
- **`thumbnail`** uses the `thumbnail` derivation on `file`. The result is the type's preview, with
  search mode `none`.

The type defines `authors`, `captured-at`, `published-on`, and `url` with the same kinds and search
modes as `article`. Local imports and web captures use the filename as the initial note title.

An embed of a `pdf` note shows the first page using `thumbnail`. Activating the preview opens the
reader. If the preview is unavailable, the embed shows the note's title or its explicit label as a
link. The same preview works for an earlier `file` note whose attachment has media type
`application/pdf`.

[image-notes-pane]: space-document.md#visibility-of-the-image-notes-pane
