// A doc's history (#59, sign-off d59): every kept version, any two compared (struck and bold, as UI-SPEC's tracked
// changes do it), and Restore, which writes the older words as a new version. Nothing is erased.

import { useState } from 'react';
import type { DocVersion } from '../../document/docHistory';
import { readableBody } from '../../document/docRefs';
import { diffLines } from '../../document/textDiff';
import type { DocsApi } from './context';

function when(ms: number): string {
  if (ms <= 0) return '';
  const d = new Date(ms);
  const day = d.toLocaleDateString(undefined, { day: 'numeric', month: 'short' });
  return `${day} ${String(d.getHours()).padStart(2, '0')}:${String(d.getMinutes()).padStart(2, '0')}`;
}

function VersionText({ v, against, side, label }: { v: DocVersion; against: DocVersion; side: 'older' | 'newer'; label: (id: string) => string }) {
  const mine = readableBody(v.body, label);
  const theirs = readableBody(against.body, label);
  const lines = side === 'older' ? diffLines(mine, theirs) : diffLines(theirs, mine);
  return (
    <pre className="doc-history__text">
      {lines
        .filter((l) => (side === 'older' ? l.kind !== 'added' : l.kind !== 'gone'))
        .map((l, i) =>
          l.kind === 'same' ? (
            <span key={i}>{l.text}{'\n'}</span>
          ) : l.kind === 'gone' ? (
            <del key={i}>{l.text}{'\n'}</del>
          ) : (
            <ins key={i}>{l.text}{'\n'}</ins>
          ),
        )}
    </pre>
  );
}

export function DocHistory({ api, id, nameOf }: { api: DocsApi; id: string; nameOf: (account: string) => string }) {
  const { versions, truncated } = api.versions(id);
  const latest = versions[versions.length - 1];
  const [left, setLeft] = useState<number>(Math.max(1, versions.length - 1));
  const [right, setRight] = useState<number>(versions.length);
  const [refusal, setRefusal] = useState<string | null>(null);
  if (!latest) return <p className="docs-note">No versions are kept for this doc.</p>;
  const a = versions.find((v) => v.n === left) ?? versions[0]!;
  const b = versions.find((v) => v.n === right) ?? latest;
  const anyComment = versions.some((v) => v.comment);
  const [older, newer] = a.n <= b.n ? [a, b] : [b, a];
  const label = (v: DocVersion) => `Version ${v.n} · ${nameOf(v.who)} · ${when(v.when)}${v.n === latest.n ? ' (now)' : ''}`;
  const picker = (value: number, set: (n: number) => void, aria: string) => (
    <select value={value} onChange={(e) => set(Number(e.target.value))} aria-label={aria}>
      {[...versions].reverse().map((v) => (
        <option key={v.n} value={v.n}>
          {label(v)}
        </option>
      ))}
    </select>
  );
  const restore = () => {
    const r = api.restore(id, older.n);
    if (r?.refused) setRefusal(r.refused);
    else {
      setRefusal(null);
      setLeft(older.n);
      setRight(versions.length + 1);
    }
  };
  return (
    <div className="doc-history" data-testid="doc-history">
      <div className="doc-history__pick">
        {picker(left, setLeft, 'Compare this version')}
        <span>against</span>
        {picker(right, setRight, 'With this version')}
      </div>
      {older.n === newer.n ? (
        <p className="docs-note">Pick two different versions to compare them.</p>
      ) : (
        <div className="doc-history__compare">
          <div>
            <div className="doc-history__side">Version {older.n}{older.title !== newer.title ? ` · ${older.title}` : ''}</div>
            <VersionText v={older} against={newer} side="older" label={api.refLabel} />
          </div>
          <div>
            <div className="doc-history__side">{newer.n === latest.n ? `Now · version ${newer.n}` : `Version ${newer.n}`}{older.title !== newer.title ? ` · ${newer.title}` : ''}</div>
            <VersionText v={newer} against={older} side="newer" label={api.refLabel} />
          </div>
        </div>
      )}
      {older.n !== latest.n && older.body === latest.body && older.title === latest.title ? (
        <p className="docs-note">Version {older.n} reads the same as now.</p>
      ) : api.canEdit && older.n !== latest.n ? (
        <div className="doc-history__restore">
          <button type="button" className="btn-main" onClick={restore} data-testid="doc-restore">
            Restore version {older.n}
          </button>
          <span className="docs-note">
            Restoring adds version {latest.n + 1} with version {older.n}'s text. Nothing is erased: every version stays in the design's history.
          </span>
        </div>
      ) : null}
      {refusal != null ? <p className="docs-problem">{refusal}</p> : null}
      {/* Comment only when some version carries one: an empty column costs the narrow panel its width. */}
      <table className="docs-table doc-history__list">
        <thead>
          <tr>
            <th>Version</th>
            <th>Who</th>
            <th>When</th>
            {anyComment ? <th>Comment</th> : null}
          </tr>
        </thead>
        <tbody>
          {[...versions].reverse().map((v) => (
            <tr key={v.n} className={v.n === older.n ? 'is-picked' : undefined} onClick={() => setLeft(v.n)}>
              <td>{v.n}</td>
              <td>{nameOf(v.who)}</td>
              <td className="docs-table__when">{when(v.when)}</td>
              {anyComment ? <td>{v.comment || '—'}</td> : null}
            </tr>
          ))}
        </tbody>
      </table>
      {truncated > 0 ? (
        <p className="docs-note">
          The design keeps a doc's newest 16 versions and its first; {truncated} {truncated === 1 ? 'version' : 'versions'} in between are no
          longer kept here. The design's History still has every save.
        </p>
      ) : null}
    </div>
  );
}
