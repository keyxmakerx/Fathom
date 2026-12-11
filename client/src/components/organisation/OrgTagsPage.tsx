// Steward › Tags (sign-off d86): the organisation's tag list, each with a one-line meaning and
// where it is used, and the tags found only in designs, to join the list or merge into one on it.
// Anyone with Draw still makes a tag in a design (pick A). A rename, delete or merge here reaches
// every design, one change in each design's History, in the Steward's name (pick A).

import { useCallback, useEffect, useState } from 'react';

import { describeError } from '../../api/invitations';
import {
  createOrgTag,
  deleteOrgTag,
  editOrgTag,
  fetchTagEstate,
  forgetOrgTags,
  clearLooseTag,
  mergeIntoOrgTag,
  type LooseTag,
  type OrgTagUse,
  type Reached,
  type TagEstate,
} from '../../api/orgTags';
import { foldTagName } from '../../document/tags';

type Load = { status: 'loading' } | { status: 'error'; message: string } | { status: 'ready'; value: TagEstate };

const count = (n: number, one: string, many: string): string => `${n.toLocaleString('en-GB')} ${n === 1 ? one : many}`;

/** Letters and digits of a name, folded, so `PCI-DSS`, `pci dss` and `pci_dss` read alike. */
function bare(name: string): string {
  return foldTagName(name).replace(/[^\p{L}\p{N}]/gu, '');
}

/** The list's tag that `name` is a former name of: a rename that has not reached that design yet. */
export function formerOf(name: string, list: readonly OrgTagUse[]): OrgTagUse | null {
  const key = foldTagName(name);
  return list.find((t) => t.was.some((w) => foldTagName(w) === key)) ?? null;
}

/** The list's tag a tag found in designs most likely means: the same letters and digits, or one
 * starting with the other (three or more each). Only a suggestion: the Steward decides. */
export function nearTag(name: string, list: readonly OrgTagUse[]): OrgTagUse | null {
  const b = bare(name);
  if (b === '') return null;
  return (
    list.find((t) => bare(t.name) === b) ??
    list.find((t) => {
      const o = bare(t.name);
      return o.length >= 3 && b.length >= 3 && (o.startsWith(b) || b.startsWith(o));
    }) ??
    null
  );
}

/** Where a tag found only in designs is: "House", "House and 2 more". */
export function whereWords(loose: LooseTag): string {
  const first = loose.designs[0]?.designName ?? 'an unnamed design';
  return loose.designs.length > 1 ? `${first} and ${loose.designs.length - 1} more` : first;
}

/** What reaching every design did, in a sentence. */
export function reachedWords(what: string, r: Reached | null): string {
  if (r === null) return what;
  const changed = r.changed === 0 ? ' No design held it.' : ` Changed in ${count(r.changed, 'design', 'designs')}, each in its own History.`;
  const refused =
    r.refused.length === 0
      ? ''
      : ` Not changed in ${r.refused.map((x) => `${x.designName ?? 'an unnamed design'} (${x.why})`).join(', ')}.`;
  return `${what}${changed}${refused}`;
}

type Editing = { id: string; field: 'name' | 'meaning'; draft: string } | null;

/** One set of columns for both tables, so the list and the tags found only in designs line up. */
const columns = (
  <colgroup>
    <col className="org-tags__col-tag" />
    <col />
    <col className="org-tags__col-num" />
    <col className="org-tags__col-num" />
    <col className="org-tags__col-act" />
  </colgroup>
);

/** The page, given what the server answered. Separate so a test can render it without a server. */
export function OrgTagsView({
  data,
  busy,
  notice,
  refusal,
  onCreate,
  onEdit,
  onDelete,
  onJoin,
  onMerge,
  onClear,
}: {
  data: TagEstate;
  busy: boolean;
  notice: string | null;
  refusal: string | null;
  onCreate: (name: string, meaning: string) => void;
  onEdit: (tag: OrgTagUse, change: { name?: string; meaning?: string | null }) => void;
  onDelete: (tag: OrgTagUse) => void;
  onJoin: (loose: LooseTag) => void;
  onMerge: (loose: LooseTag, into: OrgTagUse) => void;
  /** Take a tag found only in designs off every design. */
  onClear: (loose: LooseTag) => void;
}) {
  const [adding, setAdding] = useState<{ name: string; meaning: string } | null>(null);
  const [editing, setEditing] = useState<Editing>(null);
  const [confirming, setConfirming] = useState<string | null>(null);

  function commitEdit(tag: OrgTagUse) {
    if (editing === null) return;
    const draft = editing.draft.trim();
    setEditing(null);
    if (editing.field === 'name') {
      if (draft !== '' && draft !== tag.name) onEdit(tag, { name: draft });
    } else if (draft !== (tag.meaning ?? '')) {
      onEdit(tag, { meaning: draft === '' ? null : draft });
    }
  }

  function editor(tag: OrgTagUse, field: 'name' | 'meaning', label: string) {
    return (
      <input
        autoFocus
        className="org-input org-tags__input"
        aria-label={label}
        value={editing?.draft ?? ''}
        onChange={(e) => setEditing({ id: tag.id, field, draft: e.target.value })}
        onKeyDown={(e) => {
          if (e.key === 'Enter') commitEdit(tag);
          else if (e.key === 'Escape') setEditing(null);
        }}
        onBlur={() => commitEdit(tag)}
      />
    );
  }

  return (
    <section className="org-page" data-testid="steward-tags">
      <div className="org-tags__head">
        <div className="org-page__title">Tags · the organisation’s list</div>
        {adding === null ? (
          <button type="button" className="org-btn btn-small" disabled={busy} onClick={() => setAdding({ name: '', meaning: '' })} data-testid="org-tags-new">
            + New tag
          </button>
        ) : null}
      </div>
      <p className="org-field__hint">
        Anyone who draws can tag something in a design. Tags on this list are offered first in every design, with what they mean, and
        searching <span className="org-mono">tag:</span> and a name finds them across every design.
      </p>
      {refusal ? (
        <p className="home__error" role="alert">
          {refusal}
        </p>
      ) : null}
      {notice ? (
        <p className="org-field__hint" role="status" data-testid="org-tags-notice">
          {notice}
        </p>
      ) : null}
      {adding !== null ? (
        <form
          className="org-tags__new"
          onSubmit={(e) => {
            e.preventDefault();
            if (adding.name.trim() === '') return;
            onCreate(adding.name, adding.meaning);
            setAdding(null);
          }}
        >
          <label className="org-field">
            <span className="org-field__label">Tag</span>
            <input autoFocus className="org-input" value={adding.name} maxLength={64} onChange={(e) => setAdding({ ...adding, name: e.target.value })} />
          </label>
          <label className="org-field org-tags__grow">
            <span className="org-field__label">Means</span>
            <input className="org-input" value={adding.meaning} maxLength={200} placeholder="One line, such as In scope for card payments" onChange={(e) => setAdding({ ...adding, meaning: e.target.value })} />
          </label>
          <button type="submit" className="org-btn btn-main btn-small" disabled={busy || adding.name.trim() === ''}>
            Add to the list
          </button>
          <button type="button" className="org-btn btn-small" onClick={() => setAdding(null)}>
            Cancel
          </button>
        </form>
      ) : null}
      {data.tags.length === 0 ? (
        <p className="org-field__hint" data-testid="org-tags-empty">
          No tags on the list yet. Add one, or make one already used in a design the organisation’s.
        </p>
      ) : (
        <table className="org-table org-tags__table" data-testid="org-tags-list">
          {columns}
          <thead>
            <tr>
              <th scope="col">Tag</th>
              <th scope="col">Means</th>
              <th scope="col" className="org-tags__num">
                Designs
              </th>
              <th scope="col" className="org-tags__num">
                Things
              </th>
              <th scope="col" aria-label="Actions" />
            </tr>
          </thead>
          <tbody>
            {data.tags.map((t) => (
              <tr key={t.id}>
                <td>
                  {editing?.id === t.id && editing.field === 'name' ? (
                    editor(t, 'name', `Rename tag ${t.name}`)
                  ) : (
                    <span className="org-tags__chip">{t.name}</span>
                  )}
                </td>
                <td>
                  {editing?.id === t.id && editing.field === 'meaning' ? (
                    editor(t, 'meaning', `What ${t.name} means`)
                  ) : (
                    <button
                      type="button"
                      className="org-tags__meaning"
                      disabled={busy}
                      aria-label={`Change what ${t.name} means`}
                      onClick={() => setEditing({ id: t.id, field: 'meaning', draft: t.meaning ?? '' })}
                    >
                      {t.meaning ?? <span className="org-tags__none">Say what it means</span>}
                    </button>
                  )}
                </td>
                <td className="org-tags__num" data-label={t.designs === 1 ? 'design' : 'designs'}>{t.designs}</td>
                <td className="org-tags__num" data-label={t.things === 1 ? 'thing' : 'things'}>{t.things}</td>
                <td>
                  {confirming === t.id ? (
                    <span className="org-table__actions" role="group" aria-label={`Delete tag ${t.name}?`}>
                      <span className="org-tags__ask">
                        {t.things === 0
                          ? `Delete “${t.name}” from the list?`
                          : `Delete “${t.name}” from the list and from ${count(t.things, 'thing', 'things')} in ${count(t.designs, 'design', 'designs')}?`}
                      </span>
                      <button
                        type="button"
                        className="org-btn btn-small btn-danger"
                        onClick={() => {
                          setConfirming(null);
                          onDelete(t);
                        }}
                      >
                        Delete tag
                      </button>
                      <button type="button" className="org-btn btn-small" onClick={() => setConfirming(null)}>
                        Keep
                      </button>
                    </span>
                  ) : (
                    <span className="org-table__actions">
                      <button type="button" className="org-btn btn-small" disabled={busy} onClick={() => setEditing({ id: t.id, field: 'name', draft: t.name })} aria-label={`Rename tag ${t.name}`}>
                        Rename
                      </button>
                      <button type="button" className="org-btn btn-small btn-danger" disabled={busy} onClick={() => setConfirming(t.id)} aria-label={`Delete tag ${t.name}`}>
                        Delete
                      </button>
                    </span>
                  )}
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
      {data.loose.length > 0 ? (
        <>
          <div className="org-field__label org-tags__loose-head">
            Found only in designs · {count(data.loose.length, 'tag that could join the list', 'tags that could join the list')}
          </div>
          <table className="org-table org-tags__table" data-testid="org-tags-loose">
            {columns}
            <tbody>
              {data.loose.map((l) => {
                const former = formerOf(l.name, data.tags);
                const near = former ?? nearTag(l.name, data.tags);
                const things = l.designs.reduce((n, d) => n + d.things, 0);
                const asking = confirming === `loose:${l.name}`;
                return (
                  <tr key={l.name}>
                    <td>
                      <span className="org-tags__chip">{l.name}</span>
                    </td>
                    <td className="org-tags__where">
                      {whereWords(l)}
                      {former ? (
                        <span className="org-tags__near"> · renamed to {former.name}, not reached here yet</span>
                      ) : near ? (
                        <span className="org-tags__near"> · same as {near.name}?</span>
                      ) : null}
                    </td>
                    <td className="org-tags__num" data-label={l.designs.length === 1 ? 'design' : 'designs'}>{l.designs.length}</td>
                    <td className="org-tags__num" data-label={things === 1 ? 'thing' : 'things'}>{things}</td>
                    <td>
                      {asking ? (
                        <span className="org-table__actions" role="group" aria-label={`Delete tag ${l.name} from every design?`}>
                          <span className="org-tags__ask">
                            Take “{l.name}” off {count(things, 'thing', 'things')} in {count(l.designs.length, 'design', 'designs')}?
                          </span>
                          <button
                            type="button"
                            className="org-btn btn-small btn-danger"
                            onClick={() => {
                              setConfirming(null);
                              onClear(l);
                            }}
                          >
                            Delete everywhere
                          </button>
                          <button type="button" className="org-btn btn-small" onClick={() => setConfirming(null)}>
                            Keep
                          </button>
                        </span>
                      ) : (
                        <span className="org-table__actions">
                          {near ? (
                            <button type="button" className="org-btn btn-small" disabled={busy} onClick={() => onMerge(l, near)}>
                              Merge into {near.name}
                            </button>
                          ) : null}
                          {former ? null : (
                            <button type="button" className="org-btn btn-small" disabled={busy} onClick={() => onJoin(l)}>
                              Make it the organisation’s
                            </button>
                          )}
                          <button
                            type="button"
                            className="org-btn btn-small btn-danger"
                            disabled={busy}
                            onClick={() => setConfirming(`loose:${l.name}`)}
                            aria-label={`Delete tag ${l.name} from every design`}
                          >
                            Delete
                          </button>
                        </span>
                      )}
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </>
      ) : null}
      <p className="org-field__hint">
        Renaming or deleting a tag on the list does it in every design that uses it: one change in each design’s History, in your name.
        {data.behind > 0 ? ` ${count(data.behind, 'design is', 'designs are')} still being counted, so the numbers may be short.` : ''}
      </p>
    </section>
  );
}

export function OrgTagsPage({ organisationId }: { organisationId: string }) {
  const [load, setLoad] = useState<Load>({ status: 'loading' });
  const [busy, setBusy] = useState(false);
  const [notice, setNotice] = useState<string | null>(null);
  const [refusal, setRefusal] = useState<string | null>(null);

  const refresh = useCallback(async () => {
    try {
      setLoad({ status: 'ready', value: await fetchTagEstate(organisationId) });
    } catch (e) {
      setLoad({ status: 'error', message: describeError(e) });
    }
  }, [organisationId]);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  async function act(run: () => Promise<string>) {
    setBusy(true);
    setRefusal(null);
    setNotice(null);
    try {
      setNotice(await run());
      forgetOrgTags(organisationId);
      await refresh();
    } catch (e) {
      setRefusal(describeError(e));
    } finally {
      setBusy(false);
    }
  }

  if (load.status === 'loading') return <p className="home__muted">Loading…</p>;
  if (load.status === 'error') {
    return (
      <section className="org-page">
        <div className="org-page__title">Tags</div>
        <p className="home__error" role="alert">
          {load.message}
        </p>
      </section>
    );
  }
  return (
    <OrgTagsView
      data={load.value}
      busy={busy}
      notice={notice}
      refusal={refusal}
      onCreate={(name, meaning) =>
        void act(async () => {
          const made = await createOrgTag(organisationId, name, meaning);
          return `Added “${made.name}” to the list.`;
        })
      }
      onEdit={(tag, change) =>
        void act(async () => {
          const { tag: after, reached } = await editOrgTag(organisationId, tag.id, change);
          return change.name !== undefined ? reachedWords(`Renamed “${tag.name}” to “${after.name}”.`, reached) : `Saved what “${after.name}” means.`;
        })
      }
      onDelete={(tag) =>
        void act(async () => reachedWords(`Deleted “${tag.name}”.`, await deleteOrgTag(organisationId, tag.id)))
      }
      onJoin={(loose) =>
        void act(async () => {
          const made = await createOrgTag(organisationId, loose.name, null);
          return `“${made.name}” is now the organisation’s.`;
        })
      }
      onMerge={(loose, into) =>
        void act(async () => reachedWords(`Merged “${loose.name}” into “${into.name}”.`, await mergeIntoOrgTag(organisationId, loose.name, into.id)))
      }
      onClear={(loose) => void act(async () => reachedWords(`Deleted “${loose.name}” from every design.`, await clearLooseTag(organisationId, loose.name)))}
    />
  );
}
