// What a doc's body names (#59, sign-off d59): `[[<node id>]]` links a thing by its id, and a line holding only
// `[[facts <node id>]]` is a live fact block, drawn from the graph each time the doc
// opens; `[[facts:ports <node id>]]` draws its ports in use. Both are stored by id (conventions, invariant 7), so a
// rename never breaks one; the words shown are read when it is drawn. The id always ends against `]]`. Pure: no React, no storage of its own. The server's credential check reads a link as prose and
// passes it: the `]]` closing the id keeps the ULID from reading as a token, which is why a fact set comes before the id (pinned in `fathom-workspace`).

import { allDocs, docKindWord, thingLabel, type DocView } from './docs';
import { elementName } from './liveDoc';
import { asNumber, edgesIn, fieldValue, findNode, parseNodeId, type Document, type NodeKind } from './model';

const ID = '[a-z][a-z0-9-]*:[0-9A-HJKMNP-TV-Z]{26}';
/** One link inside a line. */
export const LINK = new RegExp(`\\[\\[(${ID})\\]\\]`, 'g');
/** A fact block: alone on its line. */
export const FACTS_LINE = new RegExp(`^\\s*\\[\\[facts(?::(summary|ports))? (${ID})\\]\\]\\s*$`);
const ANY_REF = new RegExp(`\\[\\[(?:facts(?::(?:summary|ports))? )?(${ID})\\]\\]`, 'g');

export type FactSet = 'summary' | 'ports';

export function linkText(id: string): string {
  return `[[${id}]]`;
}

export function factsText(id: string, set: FactSet = 'summary'): string {
  return set === 'summary' ? `[[facts ${id}]]` : `[[facts:${set} ${id}]]`;
}

/** The fact block a line holds, or null. */
export function factsOfLine(line: string): { id: string; set: FactSet } | null {
  const m = FACTS_LINE.exec(line);
  return m ? { id: m[2]!, set: (m[1] as FactSet | undefined) ?? 'summary' } : null;
}

/** Every id a body names, by link or fact block, once each, in the order first named. */
export function refsIn(body: string): string[] {
  const seen = new Set<string>();
  for (const m of body.matchAll(ANY_REF)) seen.add(m[1]!);
  return [...seen];
}

/** Ids a body links to, leaving out fact blocks (a device page's own facts are not a mention). */
export function linksIn(body: string): string[] {
  const seen = new Set<string>();
  for (const line of body.split('\n')) {
    if (factsOfLine(line)) continue;
    for (const m of line.matchAll(LINK)) seen.add(m[1]!);
  }
  return [...seen];
}

function kindOf(id: string): NodeKind | null {
  try {
    return parseNodeId(id).kind;
  } catch {
    return null;
  }
}

/** "Mentioned in": the docs whose body links to `id`, other than the docs already on it, newest first. */
export function mentionsOf(doc: Document, id: string): DocView[] {
  return allDocs(doc)
    .filter((d) => d.id !== id && d.ownerId !== id && linksIn(d.body).includes(id))
    .sort((a, b) => b.when - a.when);
}

/** What a link reads as now: the thing's name, a doc's kind and title, "VLAN 10", or "a removed item". */
export function refLabel(doc: Document, id: string): string {
  const n = findNode(doc, id);
  if (!n || n.absentSince !== undefined) return 'a removed item';
  const kind = kindOf(id);
  if (kind === 'Doc') {
    const d = allDocs(doc).find((v) => v.id === id);
    return d ? `${docKindWord(d.kind)} · ${d.title}` : 'a doc';
  }
  if (kind === 'Vlan') {
    const vid = asNumber(fieldValue(n.fields, 'Vlan.vlan_id'));
    const name = fieldValue(n.fields, 'Vlan.name');
    return `VLAN ${vid ?? '?'}${typeof name === 'string' && name !== '' ? ` ${name}` : ''}`;
  }
  const own = thingLabel(doc, id);
  // A cable with no label is said by what it joins.
  return kind === 'Cable' && own === 'Cable' ? elementName(doc, id, false) : own;
}

export interface LinkTarget {
  id: string;
  label: string;
  /** What it is, in a word: device, rack, cable, patch panel, VLAN, doc. */
  what: string;
}

const PICKABLE: ReadonlyArray<[NodeKind, string]> = [
  ['Device', 'device'],
  ['Rack', 'rack'],
  ['PassiveNode', 'patch panel'],
  ['Cable', 'cable'],
  ['Vlan', 'VLAN'],
  ['Doc', 'doc'],
];

/** What the `[[` picker offers: devices, racks, patch panels, cables, VLANs (one per number) and docs, matching
 * `query` on their words, at most `limit`. A cable with no label of its own reads as its two ends via `nameOf`. */
export function linkTargets(doc: Document, query: string, opts?: { limit?: number; nameOf?: (id: string) => string | undefined; except?: string }): LinkTarget[] {
  const q = query.trim().toLowerCase();
  const limit = opts?.limit ?? 12;
  const out: LinkTarget[] = [];
  const vlanSeen = new Set<number>();
  for (const [kind, what] of PICKABLE) {
    for (const n of doc.nodes) {
      if (n.absentSince !== undefined || n.id === opts?.except || kindOf(n.id) !== kind) continue;
      if (kind === 'Vlan') {
        const vid = asNumber(fieldValue(n.fields, 'Vlan.vlan_id'));
        if (vid === undefined || vlanSeen.has(vid)) continue;
        vlanSeen.add(vid);
      }
      // A chassis-less device or an unhung cable still has an id worth linking; one with no words at all is not.
      const own = kind === 'Cable' ? (opts?.nameOf?.(n.id) ?? refLabel(doc, n.id)) : refLabel(doc, n.id);
      if (own === kind || own === '') continue;
      if (q !== '' && !own.toLowerCase().includes(q) && !what.toLowerCase().startsWith(q)) continue;
      out.push({ id: n.id, label: own, what });
    }
  }
  out.sort((a, b) => Number(!a.label.toLowerCase().startsWith(q)) - Number(!b.label.toLowerCase().startsWith(q)) || a.label.localeCompare(b.label, undefined, { numeric: true }));
  return out.slice(0, limit);
}

/** The `[[` being typed just before `caret`, as the text after it, or null when the caret is not in one. */
export function openLinkBefore(text: string, caret: number): { start: number; query: string } | null {
  const before = text.slice(0, caret);
  const at = before.lastIndexOf('[[');
  if (at < 0) return null;
  const query = before.slice(at + 2);
  if (query.includes(']') || query.includes('\n') || query.length > 40) return null;
  return { start: at, query };
}

/** A body with each link read as the name it has now and each fact block as one line naming it, for comparing two
 * versions in words rather than ids. */
export function readableBody(body: string, label: (id: string) => string): string {
  return body
    .split('\n')
    .map((line) => {
      const f = factsOfLine(line);
      if (f) return `[${f.set === 'ports' ? 'ports in use' : 'live facts'}: ${label(f.id)}]`;
      return line.replace(LINK, (_, id: string) => label(id));
    })
    .join('\n');
}

/** Docs that link to `id` and the ones it links to, for the Inventory list's "Links to" column. */
export function linkedWords(doc: Document, body: string): string[] {
  return linksIn(body).map((id) => refLabel(doc, id));
}

/** The doc a doc id in a link names, if it is still there. */
export function linkedDoc(doc: Document, id: string): DocView | undefined {
  return kindOf(id) === 'Doc' ? allDocs(doc).find((d) => d.id === id) : undefined;
}

/** How many docs are on `id` or link to it: the Docs tab's count. */
export function docsCount(doc: Document, id: string): number {
  return edgesIn(doc, id, 'DocOn').filter((e) => e.absentSince === undefined).length + mentionsOf(doc, id).length;
}
