// MOD-10: a device's Wi-Fi networks on its panel (sign-off r-model-gaps-after, approved 2026-12-11). Every network in
// the design is listed with a tick for the ones this device broadcasts; a person with Draw ticks one to start, unticks
// to stop, edits one, or adds one (which this device then broadcasts). The passphrase is never a field: it is the vault's.
// Shown for every device (a server can run hostapd), open only for an access point, router or firewall, or when it
// already broadcasts one.

import { useState, type FormEvent } from 'react';

import {
  WIFI_BAND_WORDS,
  WIFI_BANDS,
  WIFI_SECURITY,
  WIFI_SECURITY_WORDS,
  bandsWords,
  type WifiChange,
  type WifiPatch,
  type WifiView,
} from '../../document/wifi';
import type { EditorActions } from './contract';
import { Fold } from './Fold';
import { vlanWithName } from '../../api/ipPlan';
import './wifi.css';

export const WIFI_VAULT_WORDS = 'The passphrase is never stored here. Keep it in the vault.';

/** The roles whose panel opens the section without being asked. */
const WIFI_ROLES = new Set(['access_point', 'router', 'firewall']);

/** One network in a line: VLAN, bands, security. */
export function wifiMeta(n: Pick<WifiView, 'vlan' | 'bands' | 'security' | 'hidden'>, vlanNames?: ReadonlyMap<number, string>): string {
  return [
    n.vlan != null ? vlanWithName(n.vlan, vlanNames) : '',
    bandsWords(n.bands),
    n.security != null ? WIFI_SECURITY_WORDS[n.security] : '',
    n.hidden ? 'hidden' : '',
  ]
    .filter(Boolean)
    .join(' · ');
}

interface Draft {
  ssid: string;
  vlan: string;
  bands: readonly string[];
  security: string;
  hidden: boolean;
  note: string;
}

export const draftOf = (n?: WifiView): Draft => ({
  ssid: n?.ssid ?? '',
  vlan: n?.vlan != null ? String(n.vlan) : '',
  bands: n?.bands ?? [],
  security: n?.security ?? '',
  hidden: n?.hidden ?? false,
  note: n?.note ?? '',
});

/** What the form changed. A new network says what it has; an edited one says only what differs, so an old value that
 * a guard would now refuse is not written again by saving something else. */
export function patchOf(draft: Draft, from: Draft | null): WifiPatch {
  const patch: WifiPatch = {};
  const was = from ?? draftOf();
  if (from === null || draft.ssid !== was.ssid) patch.ssid = draft.ssid;
  if (draft.vlan.trim() !== was.vlan.trim()) patch.vlan = draft.vlan.trim() === '' ? null : Number(draft.vlan);
  if (draft.bands.join() !== was.bands.join()) patch.bands = draft.bands.length === 0 ? null : draft.bands;
  if (draft.security !== was.security) patch.security = draft.security === '' ? null : draft.security;
  if (draft.hidden !== was.hidden) patch.hidden = draft.hidden ? true : null;
  if (draft.note !== was.note) patch.note = draft.note.trim() === '' ? null : draft.note;
  return patch;
}

export function WifiForm({
  initial,
  submit,
  busy,
  onSubmit,
  onCancel,
  onEdit,
  extra,
}: {
  initial: WifiView | null;
  submit: string;
  busy: boolean;
  onSubmit: (patch: WifiPatch) => void;
  onCancel: () => void;
  /** Called on every edit, so a refusal of an earlier try stops showing once the person changes something. */
  onEdit?: () => void;
  extra?: React.ReactNode;
}) {
  const from = initial === null ? null : draftOf(initial);
  const [draft, setDraft] = useState<Draft>(from ?? draftOf());
  const set = (change: Partial<Draft>) => {
    setDraft((d) => ({ ...d, ...change }));
    onEdit?.();
  };
  const send = (e: FormEvent) => {
    e.preventDefault();
    const patch = patchOf(draft, from);
    if (Object.keys(patch).length > 0) onSubmit(patch);
    else onCancel();
  };
  return (
    <form className="wifi-section__form" onSubmit={send} data-testid="wifi-form">
      <label className="wifi-section__label">
        <span className="drawing-editor__field-label">Name (SSID)</span>
        <input type="text" value={draft.ssid} onChange={(e) => set({ ssid: e.target.value })} autoFocus={initial === null} autoComplete="off" spellCheck={false} data-testid="wifi-ssid" />
      </label>
      <label className="wifi-section__label">
        <span className="drawing-editor__field-label">VLAN</span>
        <input type="text" inputMode="numeric" value={draft.vlan} onChange={(e) => set({ vlan: e.target.value })} placeholder="1 to 4094" autoComplete="off" data-testid="wifi-vlan" />
      </label>
      <fieldset className="wifi-section__bands">
        <legend className="drawing-editor__field-label">Bands</legend>
        {WIFI_BANDS.map((b) => (
          <label key={b}>
            <input type="checkbox" checked={draft.bands.includes(b)} onChange={(e) => set({ bands: e.target.checked ? [...draft.bands, b] : draft.bands.filter((x) => x !== b) })} />
            {WIFI_BAND_WORDS[b]}
          </label>
        ))}
      </fieldset>
      <label className="wifi-section__label">
        <span className="drawing-editor__field-label">Security</span>
        <select value={draft.security} onChange={(e) => set({ security: e.target.value })} data-testid="wifi-security">
          <option value="">Not stated</option>
          {WIFI_SECURITY.map((s) => (
            <option key={s} value={s}>
              {WIFI_SECURITY_WORDS[s]}
            </option>
          ))}
        </select>
      </label>
      <label className="wifi-section__check">
        <input type="checkbox" checked={draft.hidden} onChange={(e) => set({ hidden: e.target.checked })} />
        Hidden (the name is not announced)
      </label>
      <label className="wifi-section__label">
        <span className="drawing-editor__field-label">Note</span>
        <input type="text" value={draft.note} onChange={(e) => set({ note: e.target.value })} autoComplete="off" />
      </label>
      <p className="wifi-section__hint">{WIFI_VAULT_WORDS}</p>
      <div className="wifi-section__buttons">
        <button type="submit" className="btn-main btn-small" disabled={busy} data-testid="wifi-submit">
          {submit}
        </button>
        <button type="button" className="btn-quiet btn-small" onClick={onCancel} disabled={busy}>
          Cancel
        </button>
        {extra}
      </div>
    </form>
  );
}

type Mode = { kind: 'none' } | { kind: 'add' } | { kind: 'edit'; id: string } | { kind: 'remove'; id: string };

export function WifiSection({ deviceId, actions }: { deviceId: string; actions: EditorActions }) {
  const [mode, setMode] = useState<Mode>({ kind: 'none' });
  const [busy, setBusy] = useState(false);
  const [refusal, setRefusal] = useState<string | null>(null);
  const read = actions.wifi?.wifiOf(deviceId) ?? null;
  const onWifi = actions.wifi?.onWifi;
  if (read == null) return null;
  const mine = read.networks.filter((n) => n.here);
  const elsewhere = read.networks.filter((n) => !n.here);
  // A person who may only look sees what this device broadcasts, and nothing when it broadcasts nothing.
  if (onWifi == null && mine.length === 0) return null;

  const run = async (change: WifiChange, done: boolean = true) => {
    if (onWifi == null || busy) return;
    setBusy(true);
    setRefusal(null);
    const result = await onWifi(change);
    setBusy(false);
    if (result?.refused) setRefusal(result.refused);
    else if (done) setMode({ kind: 'none' });
  };
  const close = () => {
    setMode({ kind: 'none' });
    setRefusal(null);
  };

  const row = (n: WifiView & { here: boolean }) => {
    if (mode.kind === 'edit' && mode.id === n.id) {
      return (
        <li key={n.id} className="wifi-section__item">
          <WifiForm
            initial={n}
            submit="Save"
            busy={busy}
            onSubmit={(patch) => void run({ kind: 'set', id: n.id, patch })}
            onCancel={close}
            onEdit={() => setRefusal(null)}
            extra={
              <button type="button" className="btn-danger btn-small" onClick={() => setMode({ kind: 'remove', id: n.id })} disabled={busy}>
                Remove from design
              </button>
            }
          />
        </li>
      );
    }
    return (
      <li key={n.id} className="wifi-section__item">
        <label className="wifi-section__pick">
          <input
            type="checkbox"
            checked={n.here}
            disabled={onWifi == null || busy}
            aria-label={`${n.ssid} is broadcast from this device`}
            onChange={() => void run({ kind: n.here ? 'stop' : 'broadcast', deviceId: read.deviceId, id: n.id }, false)}
          />
          <span className="wifi-section__ssid">{n.ssid || 'unnamed'}</span>
        </label>
        <span className="wifi-section__meta">{wifiMeta(n, actions.wifi?.vlanNames)}</span>
        {onWifi != null ? (
          <button type="button" className="btn-quiet btn-small" onClick={() => setMode({ kind: 'edit', id: n.id })} aria-label={`Edit ${n.ssid}`}>
            Edit
          </button>
        ) : null}
        {mode.kind === 'remove' && mode.id === n.id ? (
          <div className="wifi-section__confirm" role="group" aria-label={`Remove ${n.ssid}`}>
            <p>
              Remove {n.ssid} from this design? It stops being broadcast by {n.deviceIds.length === 1 ? 'its access point' : `all ${n.deviceIds.length} access points`}. Undo brings it back.
            </p>
            <div className="wifi-section__buttons">
              <button type="button" className="btn-danger btn-small" onClick={() => void run({ kind: 'remove', id: n.id })} disabled={busy}>
                Remove
              </button>
              <button type="button" className="btn-quiet btn-small" onClick={close} disabled={busy}>
                Keep it
              </button>
            </div>
          </div>
        ) : null}
      </li>
    );
  };

  const summary = mine.length === 0 ? 'none' : `${mine.length} ${mine.length === 1 ? 'network' : 'networks'}`;
  const open = mine.length > 0 || WIFI_ROLES.has(read.role ?? '');
  return (
    <Fold title="Wi-Fi" summary={summary} testId="wifi-fold" open={open}>
      <div className="wifi-section" data-testid="wifi-section">
        {mine.length === 0 ? (
          <p className="drawing-editor__empty-next">{onWifi != null ? 'This device broadcasts no network yet. Add one, or tick one already in this design.' : 'This device broadcasts no network.'}</p>
        ) : (
          <ul className="wifi-section__list" data-testid="wifi-list">
            {mine.map(row)}
          </ul>
        )}
        {elsewhere.length > 0 && onWifi != null ? (
          <>
            <div className="drawing-editor__field-label">Also in this design</div>
            <ul className="wifi-section__list" data-testid="wifi-others">
              {elsewhere.map(row)}
            </ul>
          </>
        ) : null}
        {mode.kind === 'add' && onWifi != null ? (
          <WifiForm initial={null} submit="Add network" busy={busy} onSubmit={(fields) => void run({ kind: 'add', deviceId: read.deviceId, fields: { ...fields, ssid: fields.ssid ?? '' } })} onCancel={close} onEdit={() => setRefusal(null)} />
        ) : onWifi != null ? (
          <button type="button" className="btn-small" onClick={() => setMode({ kind: 'add' })} data-testid="wifi-add">
            Add a network
          </button>
        ) : null}
        {refusal != null ? (
          <div className="wifi-section__refusal" role="alert" data-testid="wifi-refusal">
            {refusal}
          </div>
        ) : null}
        {mode.kind === 'add' ? null : <p className="wifi-section__hint">{WIFI_VAULT_WORDS}</p>}
      </div>
    </Fold>
  );
}
