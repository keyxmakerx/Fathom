// MOD-11: public hostnames on the panel (sign-off: option A, approved 2026-12-11). Under each container in the host's
// Containers section the names it answers are listed, with a proxy's count of what it routes; a device that answers or
// routes a name itself has a small Hostnames fold. A person with Draw adds, edits and removes them with one small form;
// a reader sees the same lists without the controls. The name is kept as text and never looked up (invariant 2).

import { useState, type FormEvent } from 'react';

import {
  HOSTNAME_FOOTNOTE,
  HOSTNAME_TLS,
  HOSTNAME_TLS_WORDS,
  type ContainerHostnames,
  type HostnameChange,
  type HostnameFields,
  type HostnameLinks,
  type HostnameRef,
  type HostnameTls,
  type HostnameView,
} from '../../document/hostnames';
import type { EditorActions } from './contract';
import { Fold } from './Fold';
import './hostnames.css';

// ---------------------------------------------------------------------------
// Words

/** "Routes 12 hostnames". */
export const routesWords = (n: number): string => `Routes ${n} ${n === 1 ? 'hostname' : 'hostnames'}`;

/** What a row says besides the name: where it is answered when that is not where it is listed, whether it is public, and
 * the proxy with what it does to TLS. `listedUnder` is the id of the container or device the row sits under. */
export function hostnameMeta(h: HostnameView, listedUnder: string): string {
  const parts: string[] = [];
  if (h.servedBy !== null && h.servedBy.id !== listedUnder) {
    parts.push(h.servedBy.kind === 'PublishedPort' && h.servedBy.port !== undefined ? `answered on port ${h.servedBy.port}` : `answered by ${h.servedBy.label}`);
  }
  if (h.public !== null) parts.push(h.public ? 'public' : 'inside only');
  if (h.routedVia !== null && h.routedVia.id !== listedUnder) {
    parts.push(`via ${h.routedVia.label}${h.tls !== null ? `, ${HOSTNAME_TLS_WORDS[h.tls]}` : ''}`);
  } else if (h.routedVia !== null) {
    parts.push(`routed here${h.tls !== null ? `, ${HOSTNAME_TLS_WORDS[h.tls]}` : ''}`);
  }
  return parts.join(' · ');
}

// ---------------------------------------------------------------------------
// The form

interface Draft {
  name: string;
  /** '' not stated, 'public', 'inside'. */
  visibility: string;
  servedBy: string;
  routedVia: string;
  tls: string;
  note: string;
}

const visibilityOf = (v: boolean | null): string => (v === null ? '' : v ? 'public' : 'inside');

export const draftOf = (h: HostnameView | null, servedBy: string): Draft => ({
  name: h?.name ?? '',
  visibility: visibilityOf(h?.public ?? null),
  servedBy: h === null ? servedBy : (h.servedBy?.id ?? ''),
  routedVia: h?.routedVia?.id ?? '',
  tls: h?.tls ?? '',
  note: h?.note ?? '',
});

const publicOf = (visibility: string): boolean | null => (visibility === '' ? null : visibility === 'public');

/** What a save sends. A new name says what it has; an edit says only what differs, so an old value that a guard would
 * now refuse is not written again by saving something else. */
export function changeFromDraft(draft: Draft, from: Draft | null, id: string | null): HostnameChange {
  if (id === null || from === null) {
    return {
      kind: 'add',
      fields: {
        name: draft.name,
        ...(draft.visibility !== '' ? { public: publicOf(draft.visibility) } : {}),
        ...(draft.note.trim() !== '' ? { note: draft.note } : {}),
        ...(draft.servedBy !== '' ? { servedBy: draft.servedBy } : {}),
        ...(draft.routedVia !== '' ? { routedVia: draft.routedVia } : {}),
        ...(draft.routedVia !== '' && draft.tls !== '' ? { tls: draft.tls as HostnameTls } : {}),
      },
    };
  }
  const patch: HostnameFields = {};
  if (draft.name !== from.name) patch.name = draft.name;
  if (draft.visibility !== from.visibility) patch.public = publicOf(draft.visibility);
  if (draft.note !== from.note) patch.note = draft.note.trim() === '' ? null : draft.note;
  const links: HostnameLinks = {};
  if (draft.servedBy !== from.servedBy) links.servedBy = draft.servedBy === '' ? null : draft.servedBy;
  if (draft.routedVia !== from.routedVia) {
    links.routedVia = draft.routedVia === '' ? null : draft.routedVia;
    links.tls = draft.routedVia === '' || draft.tls === '' ? null : (draft.tls as HostnameTls);
  } else if (draft.tls !== from.tls) {
    links.tls = draft.tls === '' ? null : (draft.tls as HostnameTls);
  }
  return { kind: 'update', id, patch, links };
}

const noChange = (c: HostnameChange): boolean => c.kind === 'update' && Object.keys(c.patch).length === 0 && Object.keys(c.links).length === 0;

const TLS_CHOICES: Readonly<Record<HostnameTls, string>> = {
  terminates: 'TLS ends at the proxy',
  passes_through: 'TLS passes through to the service',
};

export function HostnameForm({
  initial,
  serveOptions,
  defaultServedBy,
  proxies,
  submit,
  busy,
  onSubmit,
  onCancel,
  onEdit,
  extra,
}: {
  initial: HostnameView | null;
  /** What can answer the name here. */
  serveOptions: readonly { value: string; label: string }[];
  defaultServedBy: string;
  proxies: { containers: readonly HostnameRef[]; devices: readonly HostnameRef[] };
  submit: string;
  busy: boolean;
  onSubmit: (change: HostnameChange) => void;
  onCancel: () => void;
  /** Called on every edit, so a refusal of an earlier try stops showing once the person changes something. */
  onEdit?: () => void;
  extra?: React.ReactNode;
}) {
  const from = initial === null ? null : draftOf(initial, defaultServedBy);
  const [draft, setDraft] = useState<Draft>(from ?? draftOf(null, defaultServedBy));
  const set = (change: Partial<Draft>) => {
    setDraft((d) => ({ ...d, ...change }));
    onEdit?.();
  };
  const send = (e: FormEvent) => {
    e.preventDefault();
    const change = changeFromDraft(draft, from, initial?.id ?? null);
    if (noChange(change)) onCancel();
    else onSubmit(change);
  };
  return (
    <form className="hostnames__form" onSubmit={send} data-testid="hostname-form">
      <label className="hostnames__label">
        <span className="drawing-editor__field-label">Name</span>
        <input
          type="text"
          value={draft.name}
          onChange={(e) => set({ name: e.target.value })}
          placeholder="photos.example.net"
          autoFocus={initial === null}
          autoComplete="off"
          autoCapitalize="off"
          spellCheck={false}
          data-testid="hostname-name"
        />
      </label>
      <label className="hostnames__label">
        <span className="drawing-editor__field-label">Reachable from</span>
        <select value={draft.visibility} onChange={(e) => set({ visibility: e.target.value })} data-testid="hostname-public">
          <option value="">Not stated</option>
          <option value="public">The internet (public)</option>
          <option value="inside">Inside only</option>
        </select>
      </label>
      <label className="hostnames__label">
        <span className="drawing-editor__field-label">Answered by</span>
        <select value={draft.servedBy} onChange={(e) => set({ servedBy: e.target.value })} data-testid="hostname-served-by">
          {serveOptions.map((o) => (
            <option key={o.value} value={o.value}>
              {o.label}
            </option>
          ))}
        </select>
      </label>
      <label className="hostnames__label">
        <span className="drawing-editor__field-label">Routed through (a proxy)</span>
        <select value={draft.routedVia} onChange={(e) => set({ routedVia: e.target.value })} data-testid="hostname-routed-via">
          <option value="">No proxy</option>
          {proxies.containers.length > 0 ? (
            <optgroup label="Containers">
              {proxies.containers.map((p) => (
                <option key={p.id} value={p.id}>
                  {p.label}
                </option>
              ))}
            </optgroup>
          ) : null}
          {proxies.devices.length > 0 ? (
            <optgroup label="Devices">
              {proxies.devices.map((p) => (
                <option key={p.id} value={p.id}>
                  {p.label}
                </option>
              ))}
            </optgroup>
          ) : null}
        </select>
      </label>
      {draft.routedVia !== '' ? (
        <label className="hostnames__label">
          <span className="drawing-editor__field-label">At the proxy</span>
          <select value={draft.tls} onChange={(e) => set({ tls: e.target.value })} data-testid="hostname-tls">
            <option value="">Not stated</option>
            {HOSTNAME_TLS.map((t) => (
              <option key={t} value={t}>
                {TLS_CHOICES[t]}
              </option>
            ))}
          </select>
        </label>
      ) : null}
      <label className="hostnames__label">
        <span className="drawing-editor__field-label">Note</span>
        <input type="text" value={draft.note} onChange={(e) => set({ note: e.target.value })} autoComplete="off" data-testid="hostname-note" />
      </label>
      <div className="hostnames__buttons">
        <button type="submit" className="btn btn-main btn-small" disabled={busy || draft.name.trim() === ''} data-testid="hostname-submit">
          {submit}
        </button>
        <button type="button" className="btn btn-quiet btn-small" onClick={onCancel} disabled={busy}>
          Cancel
        </button>
        {extra}
      </div>
    </form>
  );
}

// ---------------------------------------------------------------------------
// A list of names with its controls: under one container, or in a device's fold

type Mode = { kind: 'none' } | { kind: 'add' } | { kind: 'edit'; id: string } | { kind: 'remove'; id: string };

/** The names under one owner, and the form to add one. `ownerId` is the container or device they are listed under. */
function HostnameList({
  actions,
  ownerId,
  ownerName,
  rows,
  routes,
  serveOptions,
  defaultServedBy,
  startAdding,
  onClosed,
}: {
  actions: EditorActions;
  ownerId: string;
  ownerName: string;
  rows: readonly HostnameView[];
  /** How many names the owner routes, when it routes any. */
  routes: number;
  /** What can answer a name here; a name nothing answers gets "Not stated" added, so editing it does not move it. */
  serveOptions: readonly { value: string; label: string }[];
  defaultServedBy: string;
  startAdding?: boolean;
  /** Called when the form is closed with nothing added, for a list that is only there while adding. */
  onClosed?: () => void;
}) {
  const [mode, setMode] = useState<Mode>(startAdding ? { kind: 'add' } : { kind: 'none' });
  const [busy, setBusy] = useState(false);
  const [refusal, setRefusal] = useState<string | null>(null);
  const onHostname = actions.hostnames?.onHostname;

  const close = () => {
    setMode({ kind: 'none' });
    setRefusal(null);
    onClosed?.();
  };
  const run = async (change: HostnameChange) => {
    if (onHostname == null || busy) return;
    setBusy(true);
    setRefusal(null);
    const result = await onHostname(change);
    setBusy(false);
    if (result?.refused) {
      setRefusal(result.refused);
      return;
    }
    setMode({ kind: 'none' });
    onClosed?.();
  };
  const proxies = () => actions.hostnames?.proxies() ?? { containers: [], devices: [] };
  const optionsFor = (h: HostnameView | null) =>
    h !== null && h.servedBy === null ? [{ value: '', label: 'Not stated' }, ...serveOptions] : serveOptions;

  return (
    <div className="hostnames" data-testid="hostnames">
      {routes > 0 ? (
        <div className="hostnames__routes" data-testid="hostnames-routes">
          {routesWords(routes)}
        </div>
      ) : null}
      {rows.length > 0 ? (
        <ul className="hostnames__list" data-testid="hostnames-list">
          {rows.map((h) => {
            if (mode.kind === 'edit' && mode.id === h.id && onHostname != null) {
              return (
                <li key={h.id} className="hostnames__item">
                  <HostnameForm
                    initial={h}
                    serveOptions={optionsFor(h)}
                    defaultServedBy={defaultServedBy}
                    proxies={proxies()}
                    submit="Save"
                    busy={busy}
                    onSubmit={(change) => void run(change)}
                    onCancel={close}
                    onEdit={() => setRefusal(null)}
                    extra={
                      <button type="button" className="btn btn-danger btn-small" onClick={() => setMode({ kind: 'remove', id: h.id })} disabled={busy}>
                        Remove from design
                      </button>
                    }
                  />
                </li>
              );
            }
            const meta = hostnameMeta(h, ownerId);
            return (
              <li key={h.id} className="hostnames__item" data-testid="hostname-row">
                <span className="hostnames__name">{h.name}</span>
                {meta !== '' ? <span className="hostnames__meta">{meta}</span> : null}
                {h.note !== '' ? <span className="hostnames__note">{h.note}</span> : null}
                {onHostname != null ? (
                  <button type="button" className="btn btn-quiet btn-small" onClick={() => setMode({ kind: 'edit', id: h.id })} aria-label={`Edit ${h.name}`}>
                    Edit
                  </button>
                ) : null}
                {mode.kind === 'remove' && mode.id === h.id ? (
                  <div className="hostnames__confirm" role="group" aria-label={`Remove ${h.name}`}>
                    <p>Remove {h.name} from this design? {ownerName} stays. Undo brings it back.</p>
                    <div className="hostnames__buttons">
                      <button type="button" className="btn btn-danger btn-small" onClick={() => void run({ kind: 'remove', id: h.id })} disabled={busy}>
                        Remove
                      </button>
                      <button type="button" className="btn btn-quiet btn-small" onClick={close} disabled={busy}>
                        Keep it
                      </button>
                    </div>
                  </div>
                ) : null}
              </li>
            );
          })}
        </ul>
      ) : null}
      {mode.kind === 'add' && onHostname != null ? (
        <HostnameForm
          initial={null}
          serveOptions={serveOptions}
          defaultServedBy={defaultServedBy}
          proxies={proxies()}
          submit="Add hostname"
          busy={busy}
          onSubmit={(change) => void run(change)}
          onCancel={close}
          onEdit={() => setRefusal(null)}
        />
      ) : onHostname != null && !startAdding ? (
        <button type="button" className="btn btn-quiet btn-small hostnames__add" onClick={() => setMode({ kind: 'add' })} data-testid="hostname-add">
          Add a hostname
        </button>
      ) : null}
      {refusal != null ? (
        <div className="hostnames__refusal" role="alert" data-testid="hostname-refusal">
          {refusal}
        </div>
      ) : null}
    </div>
  );
}

const containerServes = (c: ContainerHostnames): { value: string; label: string }[] =>
  c.serves.map((s) => ({ value: s.id, label: s.kind === 'Container' ? 'This container' : `Its port ${s.port ?? s.label}` }));

/** What a container's row in the Containers section adds: its names, how many it routes, and the controls. */
export function ContainerHostnamesBlock({ container, actions }: { container: ContainerHostnames; actions: EditorActions }) {
  const canEdit = actions.hostnames?.onHostname != null;
  if (container.hostnames.length === 0 && container.routes === 0 && !canEdit) return null;
  return (
    <HostnameList
      actions={actions}
      ownerId={container.id}
      ownerName={container.name}
      rows={container.hostnames}
      routes={container.routes}
      serveOptions={containerServes(container)}
      defaultServedBy={container.id}
    />
  );
}

/** The one line under the Containers list and the Hostnames fold. */
export function HostnameFootnote() {
  return (
    <p className="hostnames__footnote" data-testid="hostnames-footnote">
      {HOSTNAME_FOOTNOTE}
    </p>
  );
}

// ---------------------------------------------------------------------------
// The device's own fold

/** A device's own names: the ones it answers or routes itself (a plain server, HAProxy on a firewall). Not drawn for a
 * device with none, unless the person starts adding one. */
export function HostnamesSection({ deviceId, actions }: { deviceId: string; actions: EditorActions }) {
  const [adding, setAdding] = useState(false);
  const read = actions.hostnames?.hostnamesOf(deviceId) ?? null;
  const canEdit = actions.hostnames?.onHostname != null;
  if (read == null) return null;
  const empty = read.own.length === 0 && read.routes === 0;
  if (empty && !adding) {
    if (!canEdit) return null;
    return (
      <button type="button" className="btn btn-quiet btn-small hostnames__start" onClick={() => setAdding(true)} data-testid="hostname-start">
        Add a hostname for this device
      </button>
    );
  }
  const summary = read.own.length === 0 ? 'none' : `${read.own.length} ${read.own.length === 1 ? 'name' : 'names'}`;
  return (
    <Fold title="Hostnames" summary={summary} testId="hostnames-fold" open>
      <HostnameList
        actions={actions}
        ownerId={read.deviceId}
        ownerName="This device"
        rows={read.own}
        routes={read.routes}
        serveOptions={[
          { value: read.deviceId, label: 'This device' },
          { value: '', label: 'Not stated' },
        ]}
        defaultServedBy={read.deviceId}
        startAdding={empty}
        onClosed={() => setAdding(false)}
      />
      {/* The Containers section says it already when it is there, so a panel carries it once. */}
      {(actions.containersOf?.(read.deviceId) ?? []).length === 0 ? <HostnameFootnote /> : null}
    </Fold>
  );
}
