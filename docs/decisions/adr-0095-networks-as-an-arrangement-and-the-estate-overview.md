# ADR-0095: Networks drawn as an arrangement of the Diagram view, and the estate stop as the overview

**Status:** accepted 2026-12-11. The owner approved Sign-offs cards `d42-networks-as-a-drawing` and
`d44-enterprise-overview` on 11 December 2026 with every pre-selected pick. This record writes those
picks down before any code, as the d42 build brief asks. Mockups:
`briefs/design-builds/mockups/d42-1.png`, `d42-2.png`, `d44-1.png`, `d44-2.png` in the project files.

**Amends:** ADR-0046 §1 (*"there is no physical view versus logical view"*), as below.
**Builds on:** ADR-0058 (networks are derived), ADR-0074 (folders, roles, folding), ADR-0079 (links
between designs, the estate index), ADR-0091 (four views, one tool row).

## Why ADR-0046 needs a line changed

ADR-0046 §1 says the drawing has no tabs and no logical view: layers two and three live on the port
and in the inspector. Since then the Diagram view (ADR-0061 round 7) and the Links lens (r109) put
VLANs on the drawing by colour, but a VLAN is still only a colour on cables. On 25 September the owner
picked board B, networks as bands, and card d42 says where it lives.

## Decided: networks (d42)

1. **An arrangement, not a place and not a view.** The Diagram view gains a switch in its tool row,
   **By cable | By network**, beside the lens. By cable is the Diagram as it is. By network draws the
   same boxes hung from bands. The view bar keeps its four views (ADR-0091); ADR-0046's two places
   are unchanged. The switch is remembered per browser and design, as Boxes and Icons are.
   *Amendment to ADR-0046 §1:* the drawing still has no tabs and no second picture of the physical
   layer; a logical arrangement of the same boxes is allowed inside the Diagram view, and nowhere else.
2. **What gets a band:** each VLAN row; each subnet row whose prefix is no VLAN row's subnet; each
   Docker network, as a short band under its host; each VPN mesh (`OverlayNetwork`). All four come
   from what Inventory › Networks already derives (`deriveNetworks`, `listOverlays`). No new kind.
3. **Lines here are not cables.** A box hangs from each band it is on by one ink line with a dot per
   interface; a trunk is one line through several bands, a dot on each. Sheath colours never appear.
   Every line starts on a box and ends on a dot on a band.
4. **Boxes are placed by hand in this arrangement only, kept in the design, the same for everyone.**
   Schema 0.43 adds `ArrangementPin` (arrangement, x, y), contained by the chassis it places through
   `HasArrangementPin`, one per arrangement. Moving a box here moves nothing on the Canvas or By cable,
   and `LayoutPin` is untouched. A box with no pin lands under the first band it is on. Bands stack
   by themselves and are not placed.
5. **Selecting a band** marks it with corner ticks, keeps its members lit and fades the rest, and
   opens that network's page in the right panel: the same rows, member lines and words Inventory ›
   Networks shows for it, with *Open in Inventory*.
6. **Every lens still works.** Links is lit when By network is first chosen; it colours each VLAN
   band and its lines. Routing writes its words on the boxes, Power fades what is outside the selected
   device's chain, Cables draws plain ink.

## Decided: the estate overview (d44)

7. **Sites are placed by hand on the upper stops.** A folder's spot on its parent's stop (a site on
   Every site, a building on its site, a closet on its building) is kept with the folder on the server
   and set by a Steward of that folder, as its kind and role are. A reader's drag lasts the session. A
   folder never placed sits in the next free cell of a grid, as all of them did before.
8. **A connection point is where one network meets another**: a customer handoff, a carrier circuit
   end, a cross-connect, a splice, or a link between two of our sites. Schema 0.43 adds three optional
   `PhysicalPort` fields, `connection_point` (the kind), `circuit` and `carrier`, so a port on a device
   or on a passive (a splice tray, a patch panel) can carry the mark. A port whose cable is a link to
   another design (ADR-0079 decision 5) is a connection point whether or not it is marked. Until
   Circuits exist (ADR-0068 point 7) the circuit is text on the mark, as `Cable.provider_circuit` is.
9. **Links between sites are counted bundles** labelled with carrier and circuit (UI-SPEC "The estate
   stop"), counted from the estate index, one per pair of sites, each link counted once although both
   designs index it. A diamond sits where a bundle meets each site box.
10. **Customer sites fold behind the hub that serves them.** A Customer folder names its serving hub
    (a Steward sets it with kind and role); one that names none folds behind the hub it has most links
    to. Each hub carries one counted stack, "On HQ-POP · 212 customer networks", that unfolds on a
    press. This replaces ADR-0074 decision 3's per-role stack for customers; branch sites keep it.
    Fathom still never works out the *role* from links (ADR-0074 decision 2).
11. **Connection points, one press away.** A button on Every site opens one list across the
    organisation: our side, their side, kind, circuit; searchable by circuit, customer or port. *Open
    our side* and *Open their side* open that design at that port, as a label's link does. The list
    comes from the estate index: a connection point is a row of kind `connection`, sealed like every
    other row (ADR-0079 decision 3), and the server answers only from designs the person may read at
    the time of the question (decision 4). A far end in a design the person can't read shows the name
    the near design already gives it and nothing else: no device, no port, no way in.

## What it costs

- One schema version (0.43): one node kind, one edge kind, five field keys. Additive; 0.42 designs
  open as they are.
- One server migration (0210): a folder's spot and its serving hub on `scopes`, and `connection` as a
  value of `estate_rows.kind`. Every design is indexed again on its next search, so connection rows
  fill in without a save.
- A design's ExternalPeer label is shown to people who can't open the far design. It was already
  shown to them on the near design's canvas; the list adds nothing they could not read there.

## Not decided here

- A connection point as the way in to reach a site (VPN, jump host): not picked on d44.
- Circuits as records (ADR-0068 point 7) and a map image behind the estate.
- A fifth view, or any change to the Canvas.
