// The full-screen relational filter over Inventory (sign-off d48, mockup d48-1): start from an address, a VLAN, a
// device or a tag, add steps (a relation or a condition), group by one of nine groupings, and read the same filter
// as words. The words are the truth: the builder reads them (`relateWords.ts`) and writes them back, so the line
// round-trips with the steps and works in Inventory's filter line. Esc goes back to the list with the words in it.

import { useEffect, useMemo, useState } from 'react';

import type { PlaceIndex } from './placeIndex';
import { parseQuery, quoteValue, type Op } from './query';
import { canvasKeys, groupKeys, runRelations, startWords, type RelateGraph } from './relate';
import type { QuerySchema } from './rowQuery';
import { ANCHOR_KINDS, GROUPS, RELATIONS, THOSE, readFilter, relationSpec, writeFilter, type Anchor, type AnchorKind, type RelFilter, type RelationKey, type Step } from './relateWords';
import type { FilterLit } from './FilterOnCanvas';
import './fullFilter.css';

export interface FullFilterProps {
  /** The line it opens on. */
  initial: string;
  graph: RelateGraph | null;
  idx: PlaceIndex;
  /** The Devices list's schema, for conditions. */
  schema: QuerySchema;
  /** Devices Where leaves in the list; results outside it are not listed. */
  allowed: ReadonlySet<string>;
  /** Draw on this design: Save may share with it. */
  canShareDesign: boolean;
  onClose: (line: string) => void;
  onOpen: (key: string) => void;
  onShowOnCanvas: (lit: FilterLit) => void;
  onSave: (name: string, toDesign: boolean, line: string) => void;
}

const OPS: ReadonlyArray<{ op: Op; label: string }> = [
  { op: ':', label: 'is' },
  { op: '!=', label: 'is not' },
  { op: '~', label: 'contains' },
  { op: '^', label: 'starts with' },
  { op: '>', label: 'over' },
  { op: '<', label: 'under' },
  { op: '>=', label: 'at least' },
  { op: '<=', label: 'at most' },
];

const CONDITION = /^([a-z][a-z0-9_.]*)(!=|>=|<=|:|~|\^|>|<)(.*)$/i;

/** A condition the builder can show as field, operator and value; anything else stays a line of words. */
function readCondition(unit: string): { field: string; op: Op; value: string } | null {
  const m = CONDITION.exec(unit);
  return m ? { field: m[1]!.toLowerCase(), op: m[2] as Op, value: m[3]!.replace(/"/g, '') } : null;
}

const writeCondition = (field: string, op: Op, value: string): string => `${field}${op}${value === '' ? '' : quoteValue(value)}`;

const fmt = (n: number): string => n.toLocaleString('en-GB');

export function FullFilter(props: FullFilterProps) {
  const { initial, graph, idx, schema, allowed, canShareDesign, onClose, onOpen, onShowOnCanvas, onSave } = props;
  const [line, setLine] = useState(initial);
  const [naming, setNaming] = useState(false);
  const [name, setName] = useState('');
  const [toDesign, setToDesign] = useState(false);

  const filter = useMemo(() => readFilter(line), [line]);
  const write = (f: RelFilter) => setLine(writeFilter(f));
  const setStep = (i: number, s: Step) => write({ ...filter, steps: filter.steps.map((x, j) => (j === i ? s : x)) });
  const removeStep = (i: number) => write({ ...filter, steps: filter.steps.filter((_, j) => j !== i) });

  const parsed = useMemo(() => parseQuery(line, schema.fields, 'devices'), [line, schema]);
  const run = useMemo(() => (graph ? runRelations(graph, idx, parsed.terms, schema) : null), [graph, idx, parsed, schema]);
  const keys = useMemo(() => (run && filter.steps.length > 0 ? run.keys.filter((k) => allowed.has(k)) : []), [run, allowed, filter.steps.length]);
  const groups = useMemo(() => (graph ? groupKeys(graph, idx, keys, filter.group) : []), [graph, idx, keys, filter.group]);
  const errors = [...parsed.errors, ...(run?.errors ?? [])];
  const firstRel = filter.steps.findIndex((s) => s.type === 'relation');
  const pathish = filter.steps.some((s) => s.type === 'relation' && (s.relation === 'path-to' || s.relation === 'cabled-to' || s.relation === 'trunks-of'));

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape' && !e.defaultPrevented && !naming) onClose(line);
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [line, naming, onClose]);

  const deviceNames = useMemo(() => (graph ? [...graph.rows.values()].map((r) => r.title).sort() : []), [graph]);
  const tagNames = useMemo(() => (graph ? [...new Set([...graph.rows.values()].flatMap((r) => r.tags))].sort() : []), [graph]);

  /** The start: the first relation's thing. With no relation yet, typing a start makes one (a drawn path). */
  const startAnchor: Anchor = firstRel >= 0 ? (filter.steps[firstRel] as Extract<Step, { type: 'relation' }>).anchor : { kind: 'address', value: '' };
  const setStart = (a: Anchor) => {
    if (firstRel >= 0) {
      const s = filter.steps[firstRel] as Extract<Step, { type: 'relation' }>;
      setStep(firstRel, { ...s, anchor: a });
    } else write({ ...filter, steps: [{ type: 'relation', relation: 'path-to', anchor: a }, ...filter.steps] });
  };

  const addStep = (type: 'relation' | 'condition') =>
    write({
      ...filter,
      steps: [...filter.steps, type === 'relation' ? { type: 'relation', relation: 'same-rack', anchor: { kind: 'those' } } : { type: 'condition', unit: 'role:switch' }],
    });

  const showOnCanvas = () => {
    if (!graph || !run) return;
    onShowOnCanvas({ line: line.trim(), keys: canvasKeys(graph, { ...run, keys }), count: keys.length });
  };

  let n = 0;
  return (
    <div className="ff" role="region" aria-label="Filter, full screen">
      <div className="ff-head">
        {/* Sign-off ui-r1-rules "Nav": a boxed Back at the top left of what it leaves. */}
        <button type="button" className="btn" title="Back to the list (Esc)" onClick={() => onClose(line)}>
          <span aria-hidden="true">←</span> Back
        </button>
        <b className="ff-head__title">Filter</b>
        <span className="ff-head__note">· full screen · Esc goes back to the list</span>
        <span className="ff-grow" />
        <button type="button" disabled={keys.length === 0} onClick={showOnCanvas}>
          Show on canvas
        </button>
        <button type="button" className="btn-main" disabled={line.trim() === ''} aria-expanded={naming} onClick={() => setNaming(!naming)}>
          Save as…
        </button>
      </div>
      {naming ? (
        <form
          className="ff-save"
          onSubmit={(e) => {
            e.preventDefault();
            onSave(name, canShareDesign && toDesign, line.trim());
            setNaming(false);
            setName('');
          }}
          onKeyDown={(e) => {
            if (e.key === 'Escape') {
              e.preventDefault();
              setNaming(false);
            }
          }}
        >
          <input aria-label="Name this filter" placeholder="Name this filter" value={name} maxLength={100} autoFocus onChange={(e) => setName(e.currentTarget.value)} />
          <label>
            <input type="radio" name="ff-who" checked={!toDesign} onChange={() => setToDesign(false)} /> Yours. Kept in this browser, not in the design.
          </label>
          <label title={canShareDesign ? undefined : 'Sharing with the design needs Draw on it.'}>
            <input type="radio" name="ff-who" checked={toDesign} disabled={!canShareDesign} onChange={() => setToDesign(true)} /> Share with this design
          </label>
          <button type="submit" className="btn-main">
            Save
          </button>
          <span className="ff-save__note">It is kept under Devices in the side list.</span>
        </form>
      ) : null}

      <div className="ff-body">
        <div className="ff-steps">
          <div className="ff-label">Start with</div>
          <div className="ff-step">
            <span className="ff-n">{(n += 1)}</span>
            <AnchorPicker anchor={startAnchor} allowThose={false} onChange={setStart} deviceNames={deviceNames} tagNames={tagNames} />
          </div>
          <div className="ff-label">Then</div>
          {filter.steps.map((s, i) => {
            if (s.type === 'relation') {
              const first = i === firstRel;
              const spec = relationSpec(s.relation);
              return (
                <div key={i} className="ff-stepbox">
                  <div className="ff-step">
                    <span className="ff-n">{(n += 1)}</span>
                    <select aria-label={`Step ${n}: relation`} value={s.relation} onChange={(e) => setStep(i, { ...s, relation: e.currentTarget.value as RelationKey })}>
                      {RELATIONS.map((r) => (
                        <option key={r.key} value={r.key}>
                          {r.menu} {first ? 'it' : s.anchor.kind === 'those' ? 'those' : '…'}
                        </option>
                      ))}
                    </select>
                    {first ? null : <AnchorPicker anchor={s.anchor} allowThose onChange={(a) => setStep(i, { ...s, anchor: a })} deviceNames={deviceNames} tagNames={tagNames} />}
                    {first ? null : <RemoveStep n={n} onRemove={() => removeStep(i)} />}
                  </div>
                  <p className="ff-note">{spec.note}</p>
                </div>
              );
            }
            const c = readCondition(s.unit);
            return (
              <div key={i} className="ff-step">
                <span className="ff-n">{(n += 1)}</span>
                <span className="ff-where">where</span>
                {c ? (
                  <>
                    <select aria-label={`Step ${n}: field`} value={c.field} onChange={(e) => setStep(i, { type: 'condition', unit: writeCondition(e.currentTarget.value, c.op, c.value) })}>
                      {schema.fields.some((f) => f.key === c.field) ? null : <option value={c.field}>{c.field}</option>}
                      {schema.fields.map((f) => (
                        <option key={f.key} value={f.key}>
                          {f.key}
                        </option>
                      ))}
                    </select>
                    <select aria-label={`Step ${n}: test`} value={c.op} onChange={(e) => setStep(i, { type: 'condition', unit: writeCondition(c.field, e.currentTarget.value as Op, c.value) })}>
                      {OPS.map((o) => (
                        <option key={o.op} value={o.op}>
                          {o.label}
                        </option>
                      ))}
                    </select>
                    <input aria-label={`Step ${n}: value`} className="ff-value" value={c.value} onChange={(e) => setStep(i, { type: 'condition', unit: writeCondition(c.field, c.op, e.currentTarget.value) })} />
                  </>
                ) : (
                  <input aria-label={`Step ${n}: words`} className="ff-value ff-value--wide" value={s.unit} onChange={(e) => setStep(i, { type: 'condition', unit: e.currentTarget.value })} />
                )}
                <RemoveStep n={n} onRemove={() => removeStep(i)} />
              </div>
            );
          })}
          <div className="ff-add">
            <button type="button" className="btn-quiet" onClick={() => addStep('relation')}>
              + Add a relation
            </button>
            <button type="button" className="btn-quiet" onClick={() => addStep('condition')}>
              + Add a condition
            </button>
          </div>

          <div className="ff-label">Group by</div>
          <div className="ff-groups" role="group" aria-label="Group by">
            {GROUPS.map((g) => (
              <button key={g.key} type="button" className="btn-small" aria-pressed={filter.group === g.key} onClick={() => write({ ...filter, group: filter.group === g.key ? null : g.key })}>
                {g.label}
              </button>
            ))}
          </div>

          <div className="ff-label">The same filter as words</div>
          <input className="ff-words" aria-label="The same filter as words" spellCheck={false} autoComplete="off" value={line} onChange={(e) => setLine(e.currentTarget.value)} />
          <p className="ff-note">The words work in Inventory’s filter line, in the Devices, Ports, Cables and Racks lists, beside tag:edge and the rest.</p>
          {errors.length > 0 ? (
            <div className="ff-errors" role="alert">
              {errors.map((e, i) => (
                <div key={`${e.raw}:${i}`}>{e.message}</div>
              ))}
            </div>
          ) : null}
        </div>

        <div className="ff-results">
          <div className="ff-results__head">
            <b>
              {fmt(keys.length)} {keys.length === 1 ? 'device' : 'devices'}
            </b>{' '}
            {graph ? startWords(graph, parsed.terms) : ''}
          </div>
          {keys.length === 0 ? (
            <p className="ff-empty">{filter.steps.length === 0 ? 'Start from an address, a VLAN, a device or a tag.' : 'Nothing matches every step.'}</p>
          ) : (
            <table className="ff-table">
              <thead>
                <tr>
                  <th>Name</th>
                  <th>Model</th>
                  <th>{pathish ? 'How the drawn path runs' : 'Why it is here'}</th>
                  <th className="ff-num">Hops</th>
                </tr>
              </thead>
              {groups.map((grp) => (
                <tbody key={grp.label || 'all'}>
                  {grp.label ? (
                    <tr className="ff-group-row">
                      <th colSpan={4}>
                        {grp.label} · {grp.keys.length}
                      </th>
                    </tr>
                  ) : null}
                  {grp.keys.map((k) => {
                    const row = graph!.rows.get(k)!;
                    const hit = run?.hits.get(k);
                    return (
                      <tr key={k}>
                        <td>
                          <button type="button" className="ff-name" onClick={() => onOpen(k)}>
                            {row.title}
                          </button>
                        </td>
                        <td>{row.cells.model || '—'}</td>
                        <td>{hit?.how || '—'}</td>
                        <td className="ff-num">{hit?.hops ?? '—'}</td>
                      </tr>
                    );
                  })}
                </tbody>
              ))}
            </table>
          )}
        </div>
      </div>
    </div>
  );
}

function RemoveStep({ n, onRemove }: { n: number; onRemove: () => void }) {
  return (
    <button type="button" className="btn-quiet btn-small" aria-label={`Remove step ${n}`} onClick={onRemove}>
      <svg width="10" height="10" viewBox="0 0 10 10" aria-hidden="true">
        <path d="M1 1 9 9M9 1 1 9" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" />
      </svg>
    </button>
  );
}

function AnchorPicker(props: { anchor: Anchor; allowThose: boolean; onChange: (a: Anchor) => void; deviceNames: readonly string[]; tagNames: readonly string[] }) {
  const { anchor, allowThose, onChange, deviceNames, tagNames } = props;
  const kind = anchor.kind;
  const value = anchor.kind === 'those' ? '' : anchor.value;
  const meta = ANCHOR_KINDS.find((k) => k.kind === kind);
  const list = kind === 'device' ? deviceNames : kind === 'tag' ? tagNames : [];
  const listId = list.length > 0 ? `ff-list-${kind}` : undefined;
  return (
    <>
      <select
        aria-label="Starts from"
        value={kind}
        onChange={(e) => {
          const k = e.currentTarget.value as AnchorKind | typeof THOSE;
          onChange(k === THOSE ? { kind: 'those' } : { kind: k, value });
        }}
      >
        {allowThose ? <option value={THOSE}>those results</option> : null}
        {ANCHOR_KINDS.map((k) => (
          <option key={k.kind} value={k.kind}>
            {k.label}
          </option>
        ))}
      </select>
      {kind === 'those' ? null : (
        <>
          <input aria-label={meta?.label ?? 'Value'} className="ff-value" list={listId} placeholder={meta?.placeholder} value={value} onChange={(e) => onChange({ kind, value: e.currentTarget.value })} />
          {listId ? (
            <datalist id={listId}>
              {list.map((x) => (
                <option key={x} value={x} />
              ))}
            </datalist>
          ) : null}
        </>
      )}
    </>
  );
}
