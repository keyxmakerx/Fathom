// The relational filter's words (sign-off d48): a relation from a thing, and a grouping. Pure, and
// with no graph: `relate.ts` answers the words, `query.ts` reads them inside the filter line.
//   path-to:10.0.20.15   same-network:sw-core   cabled-to:vlan:20   same-rack:those   group:rack
// The first relation in a line starts from its thing; `those` means the results so far, so
// `path-to:cam-porch role:switch cabled-to:those` is "devices cabled to the switches on a drawn
// path to cam-porch". A later relation with a thing of its own narrows: both must hold.

export type RelationKey = 'path-to' | 'same-network' | 'cabled-to' | 'same-rack' | 'member-of' | 'trunks-of';

export interface RelationSpec {
  key: RelationKey;
  /** The builder's menu: "everything …" reads on with "it" (the start) or "those" (the results so far). */
  menu: string;
  /** The words a step reads as, before its thing. */
  reads: string;
  /** Said under the step when it is picked. */
  note: string;
}

/** Fathom never judges policy: the drawn-path step says so in its own sentence (UI-SPEC "Inside a box"). */
export const POLICY_NOTE = 'Firewall policy is not judged: Fathom never says permitted or denied.';

export const RELATIONS: readonly RelationSpec[] = [
  { key: 'path-to', menu: 'everything with a drawn path to', reads: 'with a drawn path to', note: `Follows drawn cables, through patch panels, and drawn lines. ${POLICY_NOTE}` },
  { key: 'same-network', menu: 'everything on the same network as', reads: 'on the same network as', note: 'Shares a subnet by address, or an access VLAN.' },
  { key: 'cabled-to', menu: 'everything cabled to', reads: 'cabled to', note: 'The far end of each cable run, through patch panels.' },
  { key: 'same-rack', menu: 'everything in the same rack as', reads: 'in the same rack as', note: 'Racked, or on a shelf in the rack.' },
  { key: 'member-of', menu: 'everything that is a member of', reads: 'a member of', note: 'A VLAN’s members, or the devices carrying a tag.' },
  { key: 'trunks-of', menu: 'everything carried on trunks of', reads: 'carried on trunks of', note: 'A trunk port’s far end; for a VLAN, the devices that trunk it.' },
];

const RELATION_KEYS = new Set<string>(RELATIONS.map((r) => r.key));
export const relationSpec = (key: RelationKey): RelationSpec => RELATIONS.find((r) => r.key === key)!;
export const isRelationKey = (s: string): s is RelationKey => RELATION_KEYS.has(s);

/** The results so far, as a relation's thing. */
export const THOSE = 'those';

export type GroupKey = 'rack' | 'row' | 'site' | 'subnet' | 'vlan' | 'type' | 'vendor' | 'model' | 'tag';

/** Nine groupings. Fathom has no building or closet on a device (a design sits in one closet), so row and
 * model stand in for them; the Sign-offs card asks. */
export const GROUPS: ReadonlyArray<{ key: GroupKey; label: string }> = [
  { key: 'rack', label: 'rack' },
  { key: 'row', label: 'row' },
  { key: 'site', label: 'site' },
  { key: 'subnet', label: 'subnet' },
  { key: 'vlan', label: 'VLAN' },
  { key: 'type', label: 'type' },
  { key: 'vendor', label: 'vendor' },
  { key: 'model', label: 'model' },
  { key: 'tag', label: 'tag' },
];
const GROUP_KEYS = new Set<string>(GROUPS.map((g) => g.key));
export const isGroupKey = (s: string): s is GroupKey => GROUP_KEYS.has(s);

/** What a relation starts from. A device is matched by name; an address by any device holding it. */
export type Anchor = { kind: 'address'; value: string } | { kind: 'vlan'; value: string } | { kind: 'tag'; value: string } | { kind: 'device'; value: string } | { kind: 'those' };

export type AnchorKind = Exclude<Anchor['kind'], 'those'>;

export const ANCHOR_KINDS: ReadonlyArray<{ kind: AnchorKind; label: string; placeholder: string }> = [
  { kind: 'address', label: 'an address', placeholder: '10.0.20.15' },
  { kind: 'vlan', label: 'a VLAN', placeholder: '20' },
  { kind: 'device', label: 'a device', placeholder: 'sw-core' },
  { kind: 'tag', label: 'a tag', placeholder: 'edge' },
];

const V4 = /^\d{1,3}(\.\d{1,3}){3}$/;
const looksLikeAddress = (s: string): boolean => (V4.test(s) && s.split('.').every((p) => Number(p) <= 255)) || (/^[0-9a-f:]+$/i.test(s) && s.includes(':') && s.length > 2);

const unquote = (v: string): string => v.replace(/"/g, '');
const quote = (v: string): string => (/[\s()|"]/.test(v) ? `"${v.replace(/"/g, '')}"` : v);

/** A relation's thing as written after the colon: `vlan:20`, `tag:edge`, an address, `those`, or a device name. */
export function readAnchor(text: string): Anchor {
  const t = unquote(text).trim();
  if (t === '') return { kind: 'address', value: '' };
  if (t.toLowerCase() === THOSE) return { kind: 'those' };
  const m = /^(vlan|tag|device):(.*)$/i.exec(t);
  if (m) return { kind: m[1]!.toLowerCase() as AnchorKind, value: m[2]! };
  if (looksLikeAddress(t)) return { kind: 'address', value: t };
  return { kind: 'device', value: t };
}

/** The thing written back: a device whose name would read as something else carries `device:`. */
export function writeAnchor(a: Anchor): string {
  if (a.kind === 'those') return THOSE;
  if (a.kind === 'vlan' || a.kind === 'tag') return `${a.kind}:${quote(a.value)}`;
  if (a.kind === 'address') return a.value;
  const plain = readAnchor(a.value);
  return plain.kind === 'device' && !/^(vlan|tag|device):/i.test(a.value) ? quote(a.value) : `device:${quote(a.value)}`;
}

export function anchorWords(a: Anchor): string {
  if (a.kind === 'those') return 'those';
  if (a.kind === 'vlan') return `VLAN ${a.value}`;
  if (a.kind === 'tag') return `the tag ${a.value}`;
  return a.value;
}

export type RelationWord = { kind: 'relation'; relation: RelationKey; anchorText: string } | { kind: 'group'; group: string };

const WORD = /^(-?)([a-z][a-z-]*):(.*)$/i;

/** A token that is one of these words, or null. `neg` is reported so the caller can refuse it. */
export function readRelationWord(tok: string): (RelationWord & { neg: boolean }) | null {
  const m = WORD.exec(tok);
  if (!m) return null;
  const key = m[2]!.toLowerCase();
  if (key === 'group') return { kind: 'group', group: unquote(m[3]!).toLowerCase(), neg: m[1] === '-' };
  if (!isRelationKey(key)) return null;
  return { kind: 'relation', relation: key, anchorText: m[3]!, neg: m[1] === '-' };
}

export function relationWords(relation: RelationKey, a: Anchor): string {
  return `${relationSpec(relation).reads} ${anchorWords(a)}`;
}

// ---------------------------------------------------------------------------
// The step builder's model, and the words both ways.

/** A condition is one unit of the ordinary filter line, kept as typed so nothing is lost. */
export type Step = { type: 'relation'; relation: RelationKey; anchor: Anchor } | { type: 'condition'; unit: string };

export interface RelFilter {
  steps: Step[];
  group: GroupKey | null;
}

export const EMPTY_FILTER: RelFilter = { steps: [], group: null };

/** One top-level unit of a line: a word, or a whole bracket group. Brackets are conditions only. */
function lineUnits(line: string): string[] {
  const out: string[] = [];
  let i = 0;
  let depth = 0;
  let start = -1;
  let quoted = false;
  const flush = (end: number) => {
    if (start >= 0) out.push(line.slice(start, end));
    start = -1;
  };
  for (; i < line.length; i += 1) {
    const ch = line[i]!;
    if (ch === '"') quoted = !quoted;
    if (!quoted && ch === '(') depth += 1;
    if (!quoted && ch === ')') depth = Math.max(0, depth - 1);
    if (!quoted && depth === 0 && /\s/.test(ch)) flush(i);
    else if (start < 0) start = i;
  }
  flush(line.length);
  return out;
}

/** The words into steps. A unit that is not one of these words is a condition, kept as typed. */
export function readFilter(line: string): RelFilter {
  const steps: Step[] = [];
  let group: GroupKey | null = null;
  for (const unit of lineUnits(line)) {
    const w = readRelationWord(unit);
    if (w && !w.neg && w.kind === 'group' && isGroupKey(w.group)) group = w.group;
    else if (w && !w.neg && w.kind === 'relation') steps.push({ type: 'relation', relation: w.relation, anchor: readAnchor(w.anchorText) });
    else steps.push({ type: 'condition', unit });
  }
  return { steps, group };
}

/** Steps into words: one unit per step, then the grouping. */
export function writeFilter(f: RelFilter): string {
  const parts = f.steps.map((s) => (s.type === 'relation' ? `${s.relation}:${writeAnchor(s.anchor)}` : s.unit.trim())).filter((x) => x !== '');
  if (f.group) parts.push(`group:${f.group}`);
  return parts.join(' ');
}

/** True when a line holds any relation or grouping word, so a list knows to ask `relate.ts`. */
export function hasRelationWords(line: string): boolean {
  return lineUnits(line).some((u) => readRelationWord(u) !== null);
}
