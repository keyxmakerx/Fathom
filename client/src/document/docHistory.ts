// A doc's versions (#59, sign-off d59): read from the design's own field history for the doc's title and body, the
// record every edit already keeps (`archiveField`), so nothing new is stored. A version is one save: the title and
// body as they stood after it. Restore writes an old version's words as a new edit, so the versions after it stay.
// The design's history keeps the newest 16 values of a field and its first; `truncated` says how many fell out.

import { editDoc } from './docs';
import { findNode, type Document } from './model';

export interface DocVersion {
  /** 1 is the first. */
  n: number;
  title: string;
  body: string;
  who: string;
  when: number;
  /** The "Why?" comment saved with the change, if one was written. */
  comment: string;
}

interface Point {
  field: 'title' | 'body';
  value: string;
  prov: string;
}

export function docVersions(doc: Document, docId: string): { versions: DocVersion[]; truncated: number } {
  const node = findNode(doc, docId);
  if (!node) return { versions: [], truncated: 0 };
  const points: Point[] = [];
  let truncated = 0;
  for (const field of ['title', 'body'] as const) {
    const key = `Doc.${field}`;
    const record = doc.history.find((h) => h.element === docId && h.field === key);
    if (record) {
      truncated = Math.max(truncated, record.truncated);
      for (const e of record.entries) if (e.presence === 'set' && typeof e.value === 'string') points.push({ field, value: e.value, prov: e.prov });
    }
    const now = node.fields[key];
    if (now?.presence === 'set' && typeof now.value === 'string') points.push({ field, value: now.value, prov: now.prov });
  }
  const provs = new Map(doc.provenance.map((p) => [p.id, p]));
  const commentOf = new Map<string, string>();
  for (const b of doc.batches) {
    if (!b.comment) continue;
    for (const op of b.ops) if (op.type === 'set_field' && op.element === docId) commentOf.set(op.prov, b.comment);
  }
  // One save writes the title and body under one actor and one time: those are one version.
  const saves = new Map<string, { who: string; when: number; points: Point[] }>();
  for (const p of points) {
    const prov = provs.get(p.prov);
    const when = prov?.assertedAt ?? 0;
    const who = prov?.assertedBy ?? '';
    const key = `${when}\u0000${who}`;
    const save = saves.get(key) ?? { who, when, points: [] };
    save.points.push(p);
    saves.set(key, save);
  }
  const ordered = [...saves.values()].sort((a, b) => a.when - b.when);
  const versions: DocVersion[] = [];
  let title = '';
  let body = '';
  for (const save of ordered) {
    for (const p of save.points) {
      if (p.field === 'title') title = p.value;
      else body = p.value;
    }
    const comment = save.points.map((p) => commentOf.get(p.prov)).find((c) => c !== undefined) ?? '';
    versions.push({ n: versions.length + 1, title, body, who: save.who, when: save.when, comment });
  }
  return { versions, truncated };
}

/** Writes version `n`'s title and body as a new version. The same document back when it already reads that way. */
export function restoreDocVersion(doc: Document, docId: string, n: number, opts?: { actor?: string; now?: number }): Document {
  const v = docVersions(doc, docId).versions.find((x) => x.n === n);
  if (!v) throw new Error(`Version ${n} of this doc is not kept any more.`);
  return editDoc(doc, docId, { title: v.title, body: v.body }, { ...opts, label: `restore doc version ${n}` });
}
