// The face editor's selection panel (d62, ADR-0101): what is selected and the layout presets for a
// group of ports, the plate's kind and size, every face's ports, and the model this box is drawn
// from, with Save as a model and, for a Steward, Sign.
import { useState, type JSX } from 'react';

import type { PortFace } from '../../../document/compat';
import { BAY_SHAPES, type BoxKind, type Drawing, type FaceMarkView, type MarkPlace, type MarkShape } from '../../../document/faceMarks';
import type { ChassisView } from '../../../document/view';
import { connectorName } from '../../drawing/faceplate';
import { DrawingPreview } from './DrawingPreview';
import { EDITOR_FACES, FACE_NAMES, faceOffered, faceSummary, type PortRect } from './faceItems';
import { PRESETS, layOut, type PresetName } from './facePresets';

export interface SaveMeta {
  name: string;
  vendor: string;
  cite: string;
  read_on: string;
  note: string;
}

export interface FacePanelModel {
  /** Models are kept in an organisation's catalogue; a design in none cannot keep one. */
  available: boolean;
  loaded: boolean;
  error: string | null;
  /** The model and version this box was drawn from, if it was saved or placed from one. */
  current: {
    id: string;
    name: string;
    version: number;
    latest: number;
    signedBy: string | null;
    /** Do the box's faces still equal that version's drawing? Only then does its vouch count here. */
    matches: boolean;
    /** Is the model's newest version vouched for? */
    latestSigned: boolean;
  } | null;
  /** The catalogue's copy of that version, which is what a Steward signs. */
  signing: { drawing: Drawing; version: number } | null;
  /** A Steward of the organisation who did not draw this version may vouch for it, once. */
  canSign: boolean;
  /** Saves the box's drawing; resolves to the words to show. */
  onSave: (meta: SaveMeta, asNewVersion: boolean) => Promise<string>;
  onSign: () => Promise<void>;
  /** The newest version of every model in the catalogue, to draw this box from. */
  choices: Array<{ id: string; name: string; version: number; signed: boolean }>;
  /** Draws this box from a model. Answers the ports the drawing has not got when no choice was made
   * (nothing changed), else null. */
  onUse: (modelId: string, removeGone?: boolean) => string[] | null;
}

const MARK_WORDS: Record<MarkShape, string> = {
  rect: 'Rectangle',
  rounded: 'Rounded rectangle',
  line: 'Line',
  polyline: 'Polyline',
  light: 'Status light',
  fan: 'Fan grille',
  label: 'Label',
  psu_bay: 'PSU bay',
  card_bay: 'Card slot',
  drive_bay: 'Drive bay',
};

const natural = (a: string, b: string) => a.localeCompare(b, undefined, { numeric: true });

function selectedWords(ports: readonly PortRect[], marks: readonly FaceMarkView[]): string {
  if (ports.length === 0 && marks.length === 1) return MARK_WORDS[marks[0]!.shape] + (marks[0]!.text ? ` · ${marks[0]!.text}` : '');
  if (marks.length === 0 && ports.length === 1) return `${ports[0]!.port.label} · ${connectorName(ports[0]!.port.connector)}${ports[0]!.port.cable ? ' · cabled' : ''}`;
  if (marks.length === 0 && ports.length > 1 && new Set(ports.map((p) => p.port.connector)).size === 1) {
    const labels = ports.map((p) => p.port.label).sort(natural);
    return `${ports.length} × ${connectorName(ports[0]!.port.connector)} · ${labels[0]} – ${labels[labels.length - 1]}`;
  }
  return `${ports.length + marks.length} things`;
}

function bayWords(marks: readonly FaceMarkView[]): string[] {
  return BAY_SHAPES.flatMap((s) => {
    const n = marks.filter((m) => m.shape === s).length;
    return n === 0 ? [] : [`${n} ${MARK_WORDS[s]}${n === 1 ? '' : 's'}`];
  });
}

export function FacePanel(props: {
  chassis: ChassisView;
  face: PortFace;
  kind: BoxKind;
  size: { w: number; h: number };
  selectedIds: ReadonlySet<string>;
  ports: readonly PortRect[];
  marks: readonly FaceMarkView[];
  onLayOut: (moves: Array<{ id: string; x: number; y: number }>) => void;
  onSetText: (markId: string, words: string) => void;
  onPlaceMark: (place: MarkPlace) => void;
  model: FacePanelModel;
}): JSX.Element {
  const { chassis, face, kind, size, selectedIds, ports, marks, onLayOut, onSetText, onPlaceMark, model } = props;
  const selPorts = ports.filter((p) => selectedIds.has(p.id));
  const selMarks = marks.filter((m) => selectedIds.has(m.id));
  const one = selPorts.length === 0 && selMarks.length === 1 ? selMarks[0]! : null;
  const named = one && (one.shape === 'label' || BAY_SHAPES.includes(one.shape)) ? one : null;
  const mm = (n: number) => `${Math.round(n * 10) / 10} mm`;

  return (
    <aside className="face-panel" aria-label="Selection" onPointerDown={(e) => e.stopPropagation()}>
      <section className="face-panel__section">
        <h3 className="face-panel__head">Selected{selectedIds.size > 1 ? ' · group' : ''}</h3>
        {selectedIds.size === 0 ? (
          <p className="face-panel__quiet">Nothing yet. Press a port or a mark; Shift adds to the group.</p>
        ) : (
          <p className="face-panel__big" data-testid="face-selected">
            {selectedWords(selPorts, selMarks)}
          </p>
        )}
        {named && <NameField key={named.id} mark={named} onSetText={onSetText} />}
        {one?.shape === 'polyline' && (
          <div className="face-panel__row">
            <button
              type="button"
              className="btn btn-small"
              disabled={one.points.length >= 64}
              onClick={() => {
                const last = one.points[one.points.length - 1] ?? { x: one.x, y: one.y };
                onPlaceMark({ id: one.id, x: one.x, y: one.y, points: [...one.points, { x: Math.min(size.w, last.x + 20), y: last.y }] });
              }}
            >
              Add a corner
            </button>
            <button type="button" className="btn btn-small btn-quiet" disabled={one.points.length <= 1} onClick={() => onPlaceMark({ id: one.id, x: one.x, y: one.y, points: one.points.slice(0, -1) })}>
              Take the last corner off
            </button>
          </div>
        )}
      </section>

      {selPorts.length > 1 && selMarks.length === 0 && (
        <section className="face-panel__section">
          <h3 className="face-panel__head">Layout</h3>
          <div className="face-panel__presets" role="group" aria-label="Lay the group out">
            {PRESETS.map((p) => (
              <button
                key={p.name}
                type="button"
                className="btn btn-small"
                onClick={() =>
                  onLayOut(
                    layOut(
                      selPorts.map((r) => ({ id: r.id, label: r.port.label, x: r.x, y: r.y, w: r.w, h: r.h })),
                      p.name as PresetName,
                      size,
                    ).map((c) => ({ id: c.id, x: c.cx, y: c.cy })),
                  )
                }
              >
                {p.words}
              </button>
            ))}
          </div>
        </section>
      )}

      <section className="face-panel__section">
        <h3 className="face-panel__head">The plate</h3>
        <dl className="face-panel__facts">
          <dt>Kind</dt>
          <dd>{kind === 'rack' ? 'Rack gear' : 'Free-standing'}</dd>
          <dt>Height</dt>
          <dd>{kind === 'rack' ? `${Math.max(1, chassis.heightU)} U · ${mm(size.h)}` : mm(size.h)}</dd>
          <dt>Width</dt>
          <dd>{kind === 'rack' ? `Full · ${mm(size.w)}` : mm(size.w)}</dd>
        </dl>
        {kind === 'free' && <p className="face-panel__quiet">A free-standing face is as large as its outline. Draw one with the shapes.</p>}
      </section>

      <section className="face-panel__section">
        <h3 className="face-panel__head">Faces</h3>
        <dl className="face-panel__facts" data-testid="face-summary">
          {EDITOR_FACES.filter((f) => faceOffered(kind, f)).map((f) => {
            const on = chassis.ports.filter((p) => p.face === f && p.rowKind === undefined);
            const words = [faceSummary(on, connectorName), ...bayWords((chassis.marks ?? []).filter((m) => m.face === f))].filter((w) => w !== '').join(' · ');
            return (
              <FaceRow key={f} face={f} current={f === face} words={words || 'nothing yet'} />
            );
          })}
        </dl>
      </section>

      <ModelSection chassis={chassis} model={model} />
    </aside>
  );
}

function FaceRow({ face, current, words }: { face: PortFace; current: boolean; words: string }): JSX.Element {
  return (
    <>
      <dt className={current ? 'face-panel__current' : undefined}>{FACE_NAMES[face]}</dt>
      <dd>{words}</dd>
    </>
  );
}

function NameField({ mark, onSetText }: { mark: FaceMarkView; onSetText: (id: string, words: string) => void }): JSX.Element {
  const [words, setWords] = useState(mark.text ?? '');
  const commit = () => {
    if (words.trim() !== (mark.text ?? '')) onSetText(mark.id, words);
  };
  return (
    <label className="face-panel__field">
      <span>{mark.shape === 'label' ? 'Words' : 'Slot name'}</span>
      <input
        value={words}
        maxLength={64}
        placeholder={mark.shape === 'label' ? 'label' : 'PSU 1'}
        onChange={(e) => setWords(e.target.value)}
        onBlur={commit}
        onKeyDown={(e) => {
          if (e.key === 'Enter') {
            e.preventDefault();
            commit();
          }
        }}
      />
    </label>
  );
}

function ModelSection({ chassis, model }: { chassis: ChassisView; model: FacePanelModel }): JSX.Element {
  const [open, setOpen] = useState(false);
  const [busy, setBusy] = useState(false);
  const [said, setSaid] = useState<string | null>(null);
  const [failed, setFailed] = useState<string | null>(null);
  const [reviewing, setReviewing] = useState(false);
  const cur = model.current;
  // A next version starts from the words of the version the box was drawn from, citation included.
  const startingMeta = (): SaveMeta => {
    const was = model.signing?.drawing;
    return { name: cur?.name ?? (chassis.hostname || ''), vendor: was?.vendor ?? '', cite: was?.cite ?? '', read_on: was?.read_on ?? '', note: was?.note ?? '' };
  };
  const [meta, setMeta] = useState<SaveMeta>(startingMeta);
  const [asNew, setAsNew] = useState(cur === null);
  const set = (k: keyof SaveMeta) => (e: { target: { value: string } }) => setMeta((m) => ({ ...m, [k]: e.target.value }));

  const save = async () => {
    setBusy(true);
    setFailed(null);
    try {
      setSaid(await model.onSave(meta, cur !== null && !asNew));
      setOpen(false);
    } catch (e) {
      setFailed(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  };
  const sign = async () => {
    setBusy(true);
    setFailed(null);
    try {
      await model.onSign();
      setReviewing(false);
    } catch (e) {
      setFailed(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <section className="face-panel__section">
      <h3 className="face-panel__head">Model</h3>
      {cur ? (
        <p className="face-panel__quiet" data-testid="face-model">
          Drawn as <b>{cur.name}</b>, version {cur.version}
          {cur.latest > cur.version ? ` (version ${cur.latest} is newer and ${cur.latestSigned ? 'vouched' : 'unvouched'})` : ''}.{' '}
          {!cur.matches ? 'Changed since: this box no longer matches that version, so no Steward has vouched for what it shows.' : cur.signedBy ? 'Vouched for by a Steward.' : 'Unvouched until a Steward signs it.'}
        </p>
      ) : (
        <p className="face-panel__quiet">Not saved as a model yet. Saved, it goes in the organisation’s catalogue for every box like this one.</p>
      )}
      {cur && model.canSign && model.signing && !reviewing && (
        <button type="button" className="btn btn-small" onClick={() => setReviewing(true)}>
          Review version {model.signing.version} to sign…
        </button>
      )}
      {cur && model.canSign && model.signing && reviewing && (
        <div className="face-panel__sign" role="group" aria-label={`Sign version ${model.signing.version}`}>
          <DrawingPreview drawing={model.signing.drawing} version={model.signing.version} />
          <p className="face-panel__quiet">Signing vouches for the drawing above, which every box placed from this version gets, not for this box as it is now.</p>
          <div className="face-panel__row">
            <button type="button" className="btn btn-small btn-main" disabled={busy} onClick={() => void sign()}>
              Sign version {model.signing.version} as drawn here
            </button>
            <button type="button" className="btn btn-small btn-quiet" onClick={() => setReviewing(false)}>
              Cancel
            </button>
          </div>
        </div>
      )}
      {said && (
        <p className="face-panel__said" role="status">
          {said}
        </p>
      )}
      {failed && (
        <p className="face-panel__failed" role="alert">
          {failed}
        </p>
      )}
      {model.available && model.choices.length > 0 && <UseModel model={model} />}
      {!model.available ? (
        <p className="face-panel__quiet">This design is in no organisation, so there is no catalogue to keep a model in.</p>
      ) : !open ? (
        <button type="button" className="btn face-panel__wide" onClick={() => (setMeta(startingMeta()), setOpen(true))} disabled={!model.loaded}>
          Save as a model…
        </button>
      ) : (
        <form
          className="face-panel__save"
          onSubmit={(e) => {
            e.preventDefault();
            void save();
          }}
        >
          {cur && (
            <fieldset className="face-panel__choice">
              <label>
                <input type="radio" name="face-save-as" checked={!asNew} onChange={() => setAsNew(false)} /> Version {cur.latest + 1} of {cur.name}
              </label>
              <label>
                <input type="radio" name="face-save-as" checked={asNew} onChange={() => setAsNew(true)} /> A new model
              </label>
            </fieldset>
          )}
          <label className="face-panel__field">
            <span>Name</span>
            <input value={meta.name} maxLength={100} required onChange={set('name')} />
          </label>
          <label className="face-panel__field">
            <span>Vendor</span>
            <input value={meta.vendor} maxLength={100} onChange={set('vendor')} />
          </label>
          <label className={'face-panel__field' + (meta.cite.trim() === '' ? ' face-panel__field--wash' : '')}>
            <span>Where the drawing comes from</span>
            <textarea value={meta.cite} maxLength={500} rows={2} placeholder="The vendor's datasheet or guide, and its page" onChange={set('cite')} />
            {meta.cite.trim() === '' && <small>No citation: the model says so until someone adds one.</small>}
          </label>
          <label className="face-panel__field">
            <span>Read on</span>
            <input type="date" value={meta.read_on} onChange={set('read_on')} />
          </label>
          <label className="face-panel__field">
            <span>Note</span>
            <input value={meta.note} maxLength={200} onChange={set('note')} />
          </label>
          <p className="face-panel__quiet">Saved to the organisation’s catalogue, unvouched until a Steward who did not draw it signs it.</p>
          <div className="face-panel__row">
            <button type="submit" className="btn btn-main" disabled={busy || meta.name.trim() === ''}>
              Save
            </button>
            <button type="button" className="btn btn-quiet" onClick={() => setOpen(false)}>
              Cancel
            </button>
          </div>
        </form>
      )}
    </section>
  );
}

function UseModel({ model }: { model: FacePanelModel }): JSX.Element {
  const [pick, setPick] = useState(model.choices[0]?.id ?? '');
  const [gone, setGone] = useState<string[] | null>(null);
  const use = (removeGone?: boolean) => setGone(model.onUse(pick, removeGone));
  return (
    <div className="face-panel__use">
      <label className="face-panel__field">
        <span>Draw this box from a saved model</span>
        <select value={pick} onChange={(e) => (setPick(e.target.value), setGone(null))} data-testid="face-use-model">
          {model.choices.map((c) => (
            <option key={c.id} value={c.id}>
              {c.name} · version {c.version} · {c.signed ? 'vouched' : 'unvouched'}
            </option>
          ))}
        </select>
      </label>
      {gone === null ? (
        <button type="button" className="btn btn-small" onClick={() => use()} disabled={pick === ''}>
          Use it
        </button>
      ) : (
        <div className="face-panel__ask" role="group" aria-label="Ports the model does not have">
          <p className="face-panel__quiet">
            The model has no {gone.join(', ')}. Keep {gone.length === 1 ? 'it' : 'them'} on this box, or take {gone.length === 1 ? 'it' : 'them'} off?
          </p>
          <div className="face-panel__row">
            <button type="button" className="btn btn-small btn-main" onClick={() => use(false)}>
              Keep
            </button>
            <button type="button" className="btn btn-small btn-danger" onClick={() => use(true)}>
              Take off
            </button>
            <button type="button" className="btn btn-small btn-quiet" onClick={() => setGone(null)}>
              Not now
            </button>
          </div>
        </div>
      )}
    </div>
  );
}
