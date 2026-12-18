/** The five lenses, in the bar's fixed left-to-right order — the shell brief "The
 * bar", point 4: "Order: Cables, Links, Routing, Power, Owner." A lens never
 * moves a box and never hides one; it changes the marks and the colours
 * (ADR-0047 §1). */
export const LENSES = ['cables', 'links', 'routing', 'power', 'owner'] as const;

export type Lens = (typeof LENSES)[number];

export const LENS_LABEL: Record<Lens, string> = {
  cables: 'Cables',
  links: 'Links',
  routing: 'Routing',
  power: 'Power',
  owner: 'Owner',
};

/** Pure: is `candidate` the lit lens, given the shell's current `active`
 * lens? Extracted so the lit/unlit decision is testable without rendering
 * anything (the shell brief "the lit one has an ink background and page-coloured
 * text"). */
/** The lenses that change what each place draws (the owner, 2026-09-23). Links draws in the Diagram look (r109);
 * Power greys what a selected UPS does not feed (MOD-7); Owner has no drawing yet. UI review r1 (ui-r1-editor-lens):
 * every place shows all five, in the same order and place; the others are greyed, with the reason (`LENS_OFF_WHY`),
 * and are never the lit one. */
export const LENSES_IN: Record<'racks' | 'inventory', readonly Lens[]> = {
  racks: ['cables', 'links', 'routing', 'power'],
  inventory: ['cables', 'routing', 'power', 'owner'],
};

export function isLensLit(candidate: Lens, active: Lens): boolean {
  return candidate === active;
}
