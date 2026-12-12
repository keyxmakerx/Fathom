# ADR-0102: The bench: equipment pulled out together, cabled, and put back

**Status:** accepted 2026-12-11. Key Maker approved Sign-offs card `d43-pull-out-onto-a-bench` with
both pre-selected picks: the bench is not kept, and a lead in hand from a plate pushed back springs back
to your hand. The brief is `briefs/design-builds/d43-pull-out-onto-a-bench.md` in the project files.

## What existed

UI-SPEC's patching surface ("plates pull in and push out, as many as needed … the arrangement is scratch
and the cables are facts") was drawn but not built. Jot mode (ADR-0060 decision 10) opened one device
large, with the free boxes near it, and wrote where those boxes stood back to the canvas.

## Decisions

1. **Pull out** is on the right-click menu of a rack, a shelf, a wall and a device, on the device
   panel's ⋯ menu, and on the panel for several devices picked together (right-clicking one of a
   picked group pulls out the group). They open together on the **bench**, over the canvas, under the
   bar's path "… › Bench".
2. **What comes out.** A rack comes whole, its devices at their units in its frame; what sits on its
   shelves stands beside it, and the shelf's row names it. A shelf or a wall comes as the boxes on it,
   each a plate of its own so each can be pushed back alone. **Bring in…** searches every rack, shelf,
   wall and device in the design by name (`bench/benchItems.ts`) and adds the pick.
3. **Nothing on the bench is kept** (the pick). Where a plate or rack sits, a device dragged out of its
   frame to stand beside the rack, and what is on the bench live in the view's own state and go when
   it closes. No schema key, wire op or migration. Back, Esc or the path puts everything where it lives.
4. **Cables are facts.** A cable drawn on the bench goes through the one connect path jot mode and the
   shelf use (`handleJotConnect`), with every single-plate rule: compatible ports only, one cable per
   port, Checks' guard. It is recorded the moment it is dropped and undoes with Ctrl Z like any other.
   A line starts and ends on the centres of the ports it names (`benchCables` reads both ends off the
   ports themselves, so a box placed nowhere still draws its cable).
5. **Nothing on the bench moves a device.** Delete pushes a selected plate or rack back; it never
   removes a device. The bench is modal, so the canvas beneath leaves Delete alone (`shell/keyOwner.ts`).
6. **Turn round** shows the rear of everything: a racked device shows the faceplate facing that way with
   its inlets as ports (`elevation.ts`'s `faceplateItem`, ADR-0050 §1), the frame mirrored with the U
   numbers on the right. A free-standing box (on a shelf, a wall, the canvas or nowhere) shows its rear
   and both sides. A power lead is cabled to an inlet from the same spot.
7. **A plate pushed back while a lead from one of its ports is in hand** (the pick, answering UI-SPEC's
   open question): the lead springs back to the port it came from (Motion 2) and nothing is recorded.
   The same happens when a colleague removes the device. A wrong drop shakes the target port once and
   springs back too, on the bench and in jot mode (`jot/useLead.ts`).
8. **Shared, not copied.** Jot mode's plate (`jot/JotPlate.tsx`), lead in hand (`jot/useLead.ts`) and
   cable curve (`cablePath`) serve both views, and d62's equipment faces draw through the same plate.

## Not in this decision

Kept or named benches. A plate's own Inside or Config on the bench (open the device for those).
