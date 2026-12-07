# Space document

This specification defines the Loro document that holds a space: its root containers, the keys in
each, and how each value's bytes look. It follows
[decision ZIB0001](../decisions/ZIB0001-storage-format-for-spaces.md) and the decisions it links to.
The [identifiers specification](identifiers.md) defines the text form of every identifier, and the
[schemas specification](schemas.md) defines the contents of `schemas`.

## Conventions

- **Containers.** Each root container has a fixed name and type. A value written as "map" below is a
  Loro map container, "text" is a Loro text container, and every other value is a plain Loro value:
  a string, a 64-bit signed integer, a boolean, or a list of plain values.
- **Keys.** Keys that Zib defines are lowercase words joined by hyphens.
- **Identifiers.** Identifiers are strings in their canonical text form, as keys and as values
  alike.
- **Timestamps.** A timestamp is an integer: milliseconds since the Unix epoch, in Coordinated
  Universal Time, with no time zone, from the writing machine's clock. Every time this specification
  records, such as when a machine created a note or removed another machine, is a timestamp.
- **Hashes.** A file's hash is its 32-byte [BLAKE3] hash, written as 64 lowercase hexadecimal
  digits.
- **Unknown keys.** A writer never removes or overwrites a key or root container that this
  specification doesn't define, and never rewrites a whole map from the keys it understands. A later
  addition to this specification may define it.

## Root containers

| Name             | Type | Holds                                                  |
| ---------------- | ---- | ------------------------------------------------------ |
| `meta`           | map  | The space's own attributes                             |
| `notes`          | map  | Every note, keyed by its identifier                    |
| `tombstones`     | map  | Notes deleted for good, keyed by their identifier      |
| `settings`       | map  | The space's synced settings                            |
| `spelling-words` | map  | Accepted words stored before dictionary notes          |
| `schemas`        | map  | The definitions of note types, as `schemas.md` says    |
| `files`          | map  | An entry for each blob, keyed by its hash              |
| `machines`       | map  | The machines that share the space, keyed by identifier |

## `meta`

- **`id`:** string. The space's identifier. The machine that creates the space writes it in the
  space's first commit, and nothing changes it afterward.

## `notes`

Each key is a note's identifier, and each value is a map with these keys:

- **`type`:** string. The name of the note's type. A writer sets it when it creates the note and
  never changes it.
- **`body`:** text. The note's markdown, as the [note bodies specification](note-bodies.md) defines
  it.
- **`fields`:** map. Each key is a field's name, and each value is the field's value, encoded by its
  kind as [Field values](#field-values) describes. A field without a value has no key. The last
  write to each key wins.
- **`meta`:** map, with these keys:
  - **`created`:** timestamp. When a machine created the note.
  - **`created-by`:** string. The identifier of the machine that created it.
  - **`updated`:** timestamp. When its body or fields last changed.
  - **`updated-by`:** string. The identifier of the machine that last changed them.
- **`settings`:** map. The note's synced settings, as [Settings](#settings) describes. Changing a
  setting doesn't change `updated`.

### Field values

| Kind      | Value                                                                   |
| --------- | ----------------------------------------------------------------------- |
| text      | String                                                                  |
| integer   | Integer                                                                 |
| decimal   | String of an optional `-`, digits, and an optional `.` with more digits |
| boolean   | Boolean                                                                 |
| date      | String `YYYY-MM-DD`                                                     |
| time      | String `HH:MM` or `HH:MM:SS` on a 24-hour clock, and no time zone       |
| timestamp | Timestamp                                                               |
| link      | String: the target note's identifier                                    |
| file      | String: the blob's hash                                                 |
| choice    | String: one of the values the field's schema lists                      |
| list      | List of values of the list's item kind, each encoded as its kind is     |

A decimal keeps the digits the owner wrote, so `12.50` stays `12.50`, and readers compare decimals
by value. A list is one plain value, so the last write to the whole list wins.

### Writing notes

- **Creating.** A writer creates a note in one commit: its map with `type`, `body`, `fields`, `meta`
  with all four keys, and `settings`.
- **Editing.** An editor commits the owner's edits to a note 3 seconds after the owner pauses, and
  when the note closes. While the note is live, as the [sync specification](sync.md#live-editing)
  defines, it commits within 50 milliseconds instead.
- **Updated.** A writer sets `updated` and `updated-by` when it changes a note's body or fields, but
  while an editor has the note open, at most once a minute, and once more when the note closes. Each
  write stays in the document's history, so writing them on every commit would bloat it.
- **Deleting for good.** A writer deletes a note for good in one commit: it removes the note's key
  from `notes` and adds its entry to `tombstones`.
- **Moving.** Moving a note to another space removes it from this space with no tombstone, as
  [decision ZIB0005](../decisions/ZIB0005-note-identifiers-and-links.md) describes.

## `tombstones`

Each key is the identifier of a note deleted for good, and each value is a map:

- **`title`:** string. The note's last title, as markdown with its span formatting.
- **`deleted`:** timestamp. When a machine deleted the note.
- **`deleted-by`:** string. The identifier of the machine that deleted it.

A writer never removes a tombstone. A link to its identifier shows its title, styled as deleted.

## Settings

The space's `settings` and each note's `settings` map keys to plain values. Each key starts with the
name of the implementation that reads it and a period, such as `linux.` or `android.`, or with
`zib.` for a setting every implementation shares. The last write to each key wins. The specification
for each setting defines its key, its value, and its default, and a key that's absent takes its
default.

## `files`

Each key is a blob's hash, and each value is a map:

- **`size`:** integer. The blob's size in bytes.
- **`media-type`:** string. The blob's media type, such as `application/pdf`.
- **`holders`:** map. Each key is the identifier of a machine that holds the whole blob and has
  checked its hash, and each value is the timestamp when it began to hold it. A machine adds and
  removes only its own key.

A machine that adds a blob writes its entry, with itself as a holder, in the commit that first
refers to the blob. [Decision ZIB0004](../decisions/ZIB0004-storage-and-sync-of-files.md) defines
when a machine drops a blob and when an entry leaves the map.

## `machines`

Each key is a machine's identifier, and each value is a map:

- **`key`:** string. The machine's 32-byte Ed25519 public key, as 64 lowercase hexadecimal digits.
- **`name`:** string. The machine's name, which any member can change.
- **`policy`:** string. `all` or `on-demand`, as decision ZIB0004 defines them. It never changes.
- **`removed`:** timestamp. When a member removed the machine. A machine without this key is a
  member. No writer ever removes this key once it's set, and members treat the machine as removed
  even if a later write changes its other keys.

## Loro

- **Encoding.** Machines exchange updates and snapshots in Loro's binary encoding, as Loro 1.0 and
  later define it. Each implementation stores the document on its machine as it chooses.
- **Peers.** Each process that opens a space picks a new random Loro peer identifier each time, so
  no two writers ever share one.
- **Commits.** Each change in this specification that says "in one commit" happens in a single Loro
  commit, so other machines receive the whole change or none of it.

## `spelling-words`

The optional `spelling-words` root map holds words stored before dictionary notes. Each key is one
word. A writer converts the right single quotation mark (U+2019) to an apostrophe (U+0027), applies
Unicode normalization form C, converts the word to lowercase with Unicode's default mapping, and
applies the same normalization again. The writer sets the key to the boolean `true` in one commit.
Readers use the same conversion when looking up words and accept a word only if its key has the
value `true`. An absent map represents an empty dictionary.

Each entry syncs independently. Adding a word leaves the note body and its metadata alone. When a
note moves between spaces, its editor uses the destination space's dictionary. When one space merges
into another, the destination keeps its own dictionary.

[Decision ZIB0021](../decisions/ZIB0021-store-accepted-words-per-space.md) describes the storage
choice.

## Spelling dictionary notes

The space setting `zib.spelling-dictionary.<id>` has the boolean value `true` for a dictionary note.
The suffix is the note's canonical identifier. The writer creates a regular `note` and its setting
in one commit. The initial title is `# Spelling Dictionary`. The first line with text is the title.
Each subsequent line holds one word after trimming white space. Readers ignore empty lines and lines
that aren't a single Unicode word with a letter and without a number or underscore. Readers compare
words using the normalization in [`spelling-words`](#spelling-words).

The editor reads words from every registered note still in the space. If machines create a
dictionary at the same time, both notes contribute words. The editor opens the registered note with
the lowest identifier and adds new words there. It creates a note if none of the registered notes
remain. Deleting or moving a registered note removes its words from the space's dictionary. The
setting stays in the original space.

If the space has no dictionary settings, the editor reads the `spelling-words` map. When it first
creates a dictionary note, it copies those words into the note. Once a dictionary setting exists,
the editor reads only the registered notes. It leaves the map intact.

## Ignored spelling words

The note setting `zib.spelling-ignore.<word>` holds the boolean `true` for a word the owner ignores
in that note. The suffix uses the normalization in [`spelling-words`](#spelling-words). Readers
suppress spelling errors for every occurrence of that word in the note. A setting with any other
value has no effect.

Each word syncs independently. Moving the note copies its ignored words to the destination with the
note.

## Moving note settings

Moving a note to another space copies every key in its `settings` map to the destination with the
note, including keys this specification doesn't define.

## Backlinks pane height

The note setting `linux.backlinks-height` holds a positive integer: the height in logical pixels
that the owner gave the pane of notes linking to that note, below its text. When the setting is
absent, or holds anything else, the pane fits its notes, up to a fifth of the editor's height. The
Linux app writes the setting when the owner lets go of the pane's divider, and removes it when they
unpin the height. Writing or removing it doesn't change the note's body or metadata.

## Visibility of the PDF notes pane

The note setting `linux.pdf-notes-visible` holds a boolean. The Linux app writes `true` when the
owner shows the notes beside a PDF and `false` when they hide them. On opening the PDF note, the app
shows the notes pane if the setting is `true`. Writing the setting doesn't change the note's body or
metadata.

## Visibility of the image notes pane

The note setting `linux.image-notes-visible` holds a boolean. The Linux app writes `true` when the
owner shows the notes beside an image and `false` when they hide them. When the image note opens,
the pane shows if the setting holds `true`. An absent or non-boolean value hides the pane. The
setting syncs and moves with the note. Writing it leaves the note's body, fields, and metadata
intact.

## Reading position in a PDF

The note setting `linux.pdf-reading-position` holds a list of three values in order. The first is
the canonical file hash as text. The second is the page number as an integer starting at 1. The
third is a vertical offset from the top of that page, in millionths of its height, as an integer
from 0 to 1,000,000 inclusive. The Linux app uses the setting only when the hash matches the PDF it
opens and the page exists in that file. Writing the setting leaves the note's body and metadata
intact.

## Saved searches

The optional `saved-searches` root map holds the definitions in the
[saved searches specification](saved-searches.md).

## Platforms

No platform differs.

## Work order

The optional `work-order` root container is a Loro movable list. It holds work-item identifiers in
the order that the [projects and tasks specification](projects-and-tasks.md) defines. Parent links
determine membership; this sequence supplies only presentation order. Preserve the container when
writing other parts of the space.

## Timestamp metadata names

Current writers use `created-at` and `updated-at` in a note's `meta` map, and `deleted-at` in a
tombstone. These values remain integer milliseconds since the Unix epoch. The machine identifier
keys remain `created-by`, `updated-by`, and `deleted-by`. Creating a note sets both timestamp keys;
editing it updates only `updated-at`, with the existing throttling rules.

For each timestamp, readers prefer the suffixed key and fall back to the earlier `created`,
`updated`, or `deleted` key when the suffixed key is absent. Readers preserve older keys in existing
documents. New notes and tombstones use only the suffixed timestamp keys. The
[field inventory](note-fields.md) lists the canonical names.

## Work subtree deletion

Deleting a project or task removes its whole derived subtree and writes a tombstone for each note in
one commit. The [projects and tasks specification](projects-and-tasks.md#subtree-deletion) defines
the affected set. Record the same `deleted-at` and `deleted-by` values on every tombstone in that
operation. Keep existing work-order entries and unrelated notes. Sync imports the written removals
and tombstones without walking the receiving replica's hierarchy again.

Recurrence upkeep also handles [occurrences created offline][late-occurrences] for a deleted series
and tasks still attached to them.

## Waiting values

The optional `waiting-values` root map retains Waiting completion candidates. Each key is nonempty
trimmed text, and each value is boolean true. Writers add a value in the same commit that sets it on
a project or task. Writers never remove these entries when changing status or deleting notes.
Readers ignore malformed entries. Concurrent additions merge as map keys. The
[work specification](projects-and-tasks.md#work-status) defines completion and inheritance.

## Completed task visibility

The note setting `zib.show-completed` holds a boolean. True shows completed tasks in that note's
work view; false hides them under the normal visibility rules. An absent or non-boolean value
defaults to false. Store the setting on the project or root task whose hierarchy the view displays.
Each note has its own value, independent of its ancestors. It syncs and moves with the note. Writing
the setting doesn't change the note body, fields, or metadata.

## Recurring tasks

The optional `recurrence-revisions` map on a task and the optional `recurrence-actions` map on an
occurrence note follow the [recurring tasks specification](recurring-tasks.md). Both use mergeable
child maps.

The optional mergeable `recurrence-body-seeds` map on an occurrence records digests of its starting
body. See the [recurring tasks specification](recurring-tasks.md#identity-and-body).

## Note archive state

The optional `archived` key in a note's `meta` map holds a boolean. True archives the note. False,
an absent key, or any other value means the note is active. A new note omits the key. An archive
write sets true. A restore write sets false. Both writes use the same map register, so Loro resolves
concurrent changes with its usual map ordering. A write that changes archive state updates the
note's modification metadata under the existing edit throttling rules.

The note keeps its identifier, body, fields, and settings. Readers resolve links to archived notes
as usual. Moving an archived note between spaces carries its archive state.

## Backlink disclosure on the desktop

The desktop shows a backlink disclosure after the note body. It opens the previews in the same
scrolling view as the note. An existing positive `linux.backlinks-height` value opens the disclosure
when the note loads. The desktop keeps that value for compatibility and doesn't write a new height.

Backlink previews use the target title for a link without a custom label.

## Editor column width

The desktop editor gives the writing area 60% of the window width when space permits. The column
uses the available width when a side pane or media view reduces that space.

## Desktop note actions

The note menu groups note actions and places the print commands in a submenu. File notes have an
external open action in the note menu. The Spaces menu imports files as separate notes.

Consecutive shaded lines in a code block share a background. The editor keeps the usual spacing
between the block and the text that follows.

[blake3]: https://github.com/BLAKE3-team/BLAKE3
[late-occurrences]: recurring-tasks.md#late-arrivals-for-a-deleted-series
