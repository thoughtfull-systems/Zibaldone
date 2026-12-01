<!-- vale Google.Headings = NO -->

# ZIB0032 Archive notes

<!-- vale Google.Headings = YES -->

## Context

A note can remain useful as a reference after it stops belonging in everyday searches or open work.
The owner needs to find it by title, link to it, and restore it later.

## Decision

Store archive state as a boolean in the note's synced metadata. The same rule applies to every note
type. Archiving keeps the note's identifier, contents, and dates. An archived note's schedule and
deadline have no effect until the owner restores it.

Omit archived notes from ordinary searches. Let a saved search opt in through its query expression.
Include archived notes in quick open and quick linking after all active matches. Dim and italicize
their titles in these pickers and in search results. Use the standard typography in the note editor
and italicize links to archived notes in the usual link color. Keep archived work items in their
project and task views.

Archiving a recurring series pauses its schedule and archives its occurrences for as long as the
series stays archived. Individual occurrences can also carry their own archive state.

## Rejected alternatives

- **Use a note field.** Every schema would need to define and reserve that field. Archive state
  applies even to note types that define no fields.
- **Move archived notes to another space.** Each note would leave its original project or task
  context. A separate space would also need its own sharing configuration.

## Consequences

The [space document specification][document] defines storage, and the
[saved search specification][search] defines query behavior.

[document]: ../specs/space-document.md#note-archive-state
[search]: ../specs/saved-searches.md#archived-notes
