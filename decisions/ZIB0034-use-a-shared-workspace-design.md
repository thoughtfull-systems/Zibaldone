<!-- vale Google.Headings = NO -->

# ZIB0034 Use a shared workspace design

<!-- vale Google.Headings = YES -->

## Context

Zib serves note writing, search, and task planning in the same window. The owner wants a focused
editor and ready-made task views, and plans to build an Android app with a visually similar
interface.

## Decision

Give Notes and Tasks dedicated navigation. Keep search results and the agent in optional panes.
Place note actions on the note, space actions in Spaces, and synchronization controls next to sync
status. Use one Settings dialog. Save ordinary edits as the owner works and use confirmation for
explicit actions such as deleting a note.

Use deep slate blue on light surfaces and orange-amber on warm charcoal in dark mode. Use muted red
for active navigation and urgent dates in dark mode. Use the same palette, typography hierarchy,
action labels, and view structure as the target for Android. Use native controls and layouts suited
to each platform. A narrow layout can give a pane its own screen.

Use existing search fields and effective dates for task views. Preserve the existing note types,
space formats, and synchronization protocol.
