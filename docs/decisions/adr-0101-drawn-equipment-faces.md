# ADR-0101: Drawn equipment faces, kept as models in the organisation's catalogue

**Status:** accepted 2026-12-11. Key Maker approved Sign-offs card `d62-draw-equipment-faces` with every
pre-selected pick: the editor is a mode of the opened device; a drawn model is kept in the organisation's
own catalogue on the server; a port snaps to guides to the other things on the face first, then a fine grid.
The brief is `briefs/design-builds/d62-draw-equipment-faces.md` in the project files.

## What existed

A hand-typed box's ports could be dragged anywhere on its plate (schema 0.20, `plate_x`/`plate_y` in
thousandths) and its port list saved as a faceplate template (migration 0076). Nothing drew what else is on
a face, nothing held a face's size, and a template was a list of ports, not a drawing.

## Decisions

1. **The editor is a mode of the opened device.** A hand-typed box in jot mode offers **Draw faces**. One
   face at a time (Front, Rear, Left, Right; rack gear has a front and a rear only), drawn at scale in
   millimetres under a ruler, through jot mode's own plate (`jot/JotPlate.tsx`), never a second plate.
   A palette of connectors (RJ45, SFP+, QSFP28, USB, Console, Power C14), slots (PSU bay, Card slot, Drive
   bay), marks (status light, fan grille, label) and outline shapes (rectangle, rounded rectangle, line,
   polyline). Every icon is a drawn glyph. A thing is dragged on, or clicked to hold it in hand and clicked
   down as often as wanted; Esc drops it.
2. **Snapping.** Guides to the other things on the face first (edges, centres, and the gap two neighbours
   already keep), then a 1 mm grid; Ctrl places freely; the Snap button turns guides off. Jot mode's port
   arranging uses the same rule (`faceSnap.ts`). A guide runs from the thing it lines up with to the thing
   in hand, so it starts and ends on what it names.
3. **The record.** Ports stay `PhysicalPort`s with their label, connector, face and plate place: count and
   names stay in the record, and the drawing adds a face and a place per port. What else is on a face is a
   `FaceMark` (schema 0.43, keys 790 to 799), contained by its box through `HasMark`. A free-standing face
   is as large as its outline; its first outline starts the size the face is. A port's place is kept in
   thousandths of its face, so every face edit places the face's ports again at the same millimetres:
   drawing a larger outline never slides them. One face edit (`editFace`) is one undo step.
4. **A model lives in the organisation's catalogue** (`drawn_models.rs`, migration 0240): versioned, every
   version kept, sealed under the organisation content key as faceplate templates are (the seal, open and
   lock code is shared, `org_sealed.rs`). Anyone with `draw` saves; the server rebuilds the drawing from
   known keys and refuses anything else, caps its counts and lengths, and refuses text with unsafe
   characters (`field_defs::is_unsafe_char`), and the same check runs on a `FaceMark`'s text and corners
   in every written change. A version is **unvouched until signed** by a Steward at the organisation's
   root who did not save it; the save form asks where the drawing comes from and washes the box while
   it is empty. No models were kept in a browser, so none move up.
5. **A placed box keeps its drawing.** `Chassis.drawn_model` and `drawn_version` say which version it was
   drawn from. A newer version is never applied silently: the opened box says so and offers **Update this
   box**, **Update all** (every box drawn from an older version of that model, one undo step) and **See
   what changes**. Ports match by face and label: a port on both is the same port, moves, and keeps its
   cable. A port the new drawing has not got is named first and the update waits for the choice: keep it,
   or take it off (a cable in it stays, with a loose end in Missing links). A box with no drawing yet can
   be drawn from any saved model the same way.
6. **What does not happen here.** The editor never takes off a cabled port; jot mode's own removal does
   that. A bay does not yet know which part sits in it: it draws its slot name.

## Consequences

Schema 0.43; migration 0240; routes `GET`/`POST /organisations/{o}/drawn-models` and
`POST …/drawn-models/{model}/versions/{version}/sign`. The client modules are `document/faceMarks.ts` and
`components/jot/faceDraw/`. `scripts/drive-faces.mjs` drives it on the real app. On a phone the opened
device shows no plate tools, so no Draw faces either.
