# ADR-0059: Tags

**Status:** accepted 2026-09-26. The owner asked for tags on "pretty much everything" on 2026-09-25
(#55). On 2026-09-26 the owner asked the lead to go with the board's proposal of plain ink tags, and
left the modelling to the lead. Schema 0.11 becomes 0.12. Decisions 5, 8 and 9 were made precise
on 2026-09-27, when tags were built.

## The ask

"We need a tag system for pretty much everything." Board: `design/proposals/cables/cable-filter.dc.html`,
panel 3: "One tag list for the whole design: a device, a cable, a port, a rack or a network takes any
of them. A tag is a group in the Cables list, a column and a filter in Inventory." Tags also feed
the cable groups (#54) and search.

## What was looked at

- `schema/schema.yaml`: `Note` and the `Notable` class (ADR-0053 §5) put one kind on several
  owners through a class on the `from:` side. `HasTenant` and `HasServiceType` hang design-wide
  kinds off the workspace root. `OfType` and `AttachedTo` are reference edges into a kind that
  already has a containment parent.
- `client/src/document/cascade.ts`: removing a node removes every live edge that touches it, so a
  removed tag leaves no dangling reference, and a removed device takes its tag links with it.
- The layer rule (R-L2, gate `dict.layer.violation`): a parsed configuration can only create
  config-layer kinds.

## Decisions

1. **A tag is a node, not a field.** A new kind, `Tag`, with one field, `name`. It hangs off the
   workspace root through a new containment edge, `HasTag`, as `Tenant` does. It is
   `layer: physical` and `emits: false`, as `Note` is, so a parsed configuration can never create
   one. It joins `Placeable`, as every kind but `LayoutPin` does (`shipped_tree.rs` holds that);
   the client does not draw tags.
2. **Objects point at tags.** A new reference edge, `TaggedWith`, runs from a new class,
   `Taggable`, to `Tag`. Both ends are many: an object takes any number of tags, and a tag is on
   any number of objects. `Taggable` is `Device`, `PassiveNode`, `PhysicalPort`, `Cable`, `Rack`,
   `Premises`, `Vlan`, `ContainerNetwork` and `Container`. It can widen later, as `Placeable` has.
3. **Tags are plain ink.** A tag has no colour. On a cable, colour keeps meaning the real sheath.
4. **One tag list per design.** Tags that span an organisation come later.
   *Amended 2026-12-11 (owner, sign-off card d86, both picks A):* each design keeps its own list,
   and anyone with Draw still makes a tag there. The organisation also keeps a list of its own,
   outside every design (migration 0160, `organisation_tags`, sealed under the organisation
   content key as faceplate templates are): each tag's name and a one-line meaning. Only the
   organisation's Steward (the organisation-root grant) adds, renames, explains or deletes one;
   every member reads it, and Add tag offers it first. An organisation tag is the same tag as
   every design tag whose name has the same key: whitespace collapsed, upper- then lower-cased,
   which is the identity `schema/schema.yaml` gives a tag. Nothing in a design points at the list,
   so no schema field was added. A rename, delete or merge on the list reaches every design the
   Steward may read that holds the tag: one change per design, built on the server
   (`fathom_workspace::tags`) and written through the browser's path (ADR-0063) in the Steward's
   name, so each design's History shows who did it. A rename onto a tag the design already holds
   moves each object to it, which is the merge "what it gives up" deferred, for organisation
   tags only. A design that refuses the change (the Steward lacks Draw there, or the design kept
   moving under the write) is named in the answer and keeps the old name; Steward › Tags then
   lists it as found only in that design, and running the rename or delete again finishes it.
   A design indexed before the list existed counts as behind until its index is rebuilt, so a
   rename or delete still reaches it. Each design's tags and their counts are kept in the estate index
   (`estate_tags`, sealed under the index key), and a device's tags give it the search term
   `tag:<key>` (ADR-0079), so `tag:pci` in Ctrl K finds across designs.
   *What it gives up:* the browser's fold (decision 5) also folds compatibility forms (NFKC); the
   server, which has no Unicode normalisation of its own, keys by case only. A tag spelled with
   full-width letters in one design is one tag there and a separate one to the organisation's
   list, which Steward › Tags offers to merge. Renaming a tag inside one design (decision 8) is
   refused for an organisation tag, in Inventory › Tags, on a chip and by the server for any
   change that renames one (`fathom_workspace::tags::tags_renamed`): the Steward renames it.
5. **A name is a tag's identity.** A name is trimmed, runs of spaces inside it become one, and it is
   stored in Unicode's composed form (NFC). It is 1 to 64 characters long, counted in code points,
   and may not hold control characters, invisible formatting characters such as the zero-width
   space, or half of a surrogate pair. Two names are the same tag when they fold to the same key:
   the name in compatibility form (NFKC), upper-cased, then lower-cased. So names that differ only
   in case, ß and ss, full-width and ordinary letters, and composed and decomposed accents are each
   one tag. The editor refuses a second tag with an existing name, and readers treat two such tags
   as one. Two people adding the same tag at once can produce two nodes, and nobody should see that
   as two tags.
6. **A VLAN row takes a tag through its members.** A VLAN row is derived from several `Vlan` nodes
   (ADR-0058 decision 1). Tagging the row tags every member, untagging it untags every member, and
   the row shows the tags of all its members together. A Docker network is one node and takes its
   tag directly.
7. **A tag outlives its last use.** It stays in the list and is still offered when its last object
   loses it. Removing a tag is its own action, and it takes the tag off every object.
   *Amended 2026-11-09 (sign-offs r111, from the r110 audit):* the node still outlives its last use,
   so the same name reuses it and a cable group naming it keeps resolving, but a tag nothing carries
   is no longer offered as a suggestion or a cable group. Inventory › Tags lists every tag, empty
   ones last and marked Not used, and is where a tag is renamed or deleted.
8. **Each tag action is one undoable change** (ADR-0053): tag an object (creating the tag if it is
   new), untag it, rename a tag, remove a tag. A rename to a name another tag already uses is refused
   by name. A rename to the same tag under another spelling, such as a change of case, is allowed,
   and a rename that changes nothing writes nothing.
9. **0.12 is additive, and old designs keep opening.** One new kind, one new field
   (`Tag.name`, field key 343), one new class and two new edges. The client and the server read 0.10
   and 0.11 payloads and write 0.12 (ADR-0058 decision 6).

## What it gives up

- Subnet rows cannot take a tag. They are masked addresses, with no node to point from, until a
  subnet is stored as a thing of its own.
- The same-name rule is enforced by the editor only. A payload with two tags of the same name still
  opens, and shows them as one.
- A rename that would merge two tags is refused rather than merged. Merging can come later, if it is
  missed.
- The fold is simple, not linguistic. A capital ẞ does not fold with ß or ss, a dotless ı folds with
  i, and a Turkish dotted İ folds apart from i. Names that need a zero-width joiner or non-joiner,
  such as some emoji and some Persian words, are refused.

## Order of work

1. The schema: `Tag`, `HasTag`, `Taggable`, `TaggedWith`, field key 343 and version 0.12; regenerate,
   and read 0.10 and 0.11 payloads.
2. Tag chips in the device, port, cable, rack and network editors, with "Add tag" suggesting existing
   tags.
3. Tags in search, as a column and filter in Inventory, and as groups in the cable filter (#54).
