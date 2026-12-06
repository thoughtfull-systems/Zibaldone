<!-- vale Google.Headings = NO -->

# ZIB0033 Manage synchronized machines

<!-- vale Google.Headings = YES -->

## Context

[Decision ZIB0016](ZIB0016-sharing-spaces-with-paired-machines.md) lets the owner share spaces with
paired machines. It asks the owner to move notes to a new space to stop sharing. The owner wants to
see which machines share each space and remove a machine from one place.

## Criteria

- **Keep the spaces.** The owner can stop sharing without changing space or note identities.
- **Show every share.** The owner can see machines that joined by invite and machines that paired
  before Zib recorded pairings locally.
- **Stop further access.** Removing a machine stops sync with each affected space as remaining
  members learn of the removal.

## Decision

Add a Synchronization page to Settings. It lists locally paired machines and the members of every
space it holds, with the local names for those spaces. The owner can share another space with a
paired machine, stop sharing one space, or remove a machine from every space held here.

Use the removal mark from [decision ZIB0006](ZIB0006-sync-of-spaces-and-files.md). When the owner
removes a machine from every space held here, also forget its local pairing. When the owner stops
sharing a single space, keep the pairing for other spaces. Remaining members learn the marks through
ordinary sync. Before applying changes from a peer or sending more live changes, check that it still
belongs to the space.

## Rejected alternatives

- **Move notes to a new space.** The owner has to rebuild sharing, and the new space has a different
  identity.
- **Forget the pairing alone.** A machine can still sync spaces it belongs to.

## Consequences

- The removed machine keeps whatever it already received. Other members refuse its access after they
  learn the removal.
- Rejoining a space after removal requires a new machine identity. Pairing with the same identity
  can still share spaces that have no removal mark for it.
