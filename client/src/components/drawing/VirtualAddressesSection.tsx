// The device panel's "Virtual addresses" section (ADR-0093 decision 5), on any device whose role is load_balancer:
// each virtual server with its address, port and protocol, its pool and members, and source translation, with add,
// edit and remove (one undo step each, `document/loadBalancers.ts`). A pasted one is listed and left as the paste
// wrote it. It says what Fathom does not record, so a trace that walks every member is not read as a choice.

import { useContext, useMemo, useState, type FormEvent } from 'react';

import {
  addVirtualServer,
  addressWords,
  editVirtualServer,
  removeVirtualServer,
  virtualServersOf,
  type LbProtocol,
  type LbTranslation,
  type VirtualServerInput,
  type VirtualServerView,
} from '../../document/loadBalancers';
import { actorOpts, attempt } from '../inventory/RoutesSection';
import { Fold } from './Fold';
import { RoutingContext } from './RoutingTab';
import '../inventory/vpns.css';
import './virtualAddresses.css';

const BLANK: VirtualServerInput = { name: '', address: '', port: '443', protocol: 'tcp', enabled: true, translation: 'automap', members: '' };

function inputOf(v: VirtualServerView): VirtualServerInput {
  return {
    name: v.name,
    address: v.address,
    port: v.port != null ? String(v.port) : '',
    protocol: v.protocol,
    enabled: v.enabled,
    translation: v.translation === 'snat_pool' ? 'automap' : v.translation,
    members: v.members.map((m) => (m.port != null ? `${m.address}:${m.port}` : m.address)).join('\n'),
  };
}

function translationWords(t: VirtualServerView['translation']): string {
  if (t === 'automap') return 'source translated to its own address (automap)';
  if (t === 'snat_pool') return 'source translated from a SNAT pool';
  return 'no source translation: servers must route replies back through it';
}

function Form({ initial, onSave, onClose, saveLabel }: { initial: VirtualServerInput; onSave: (v: VirtualServerInput) => string | null; onClose: () => void; saveLabel: string }) {
  const [v, setV] = useState(initial);
  const [error, setError] = useState<string | null>(null);
  const set = (patch: Partial<VirtualServerInput>) => setV((o) => ({ ...o, ...patch }));
  const submit = (e: FormEvent) => {
    e.preventDefault();
    const refused = onSave(v);
    setError(refused);
    if (refused == null) onClose();
  };
  return (
    <form className="vpns__form lb-form" onSubmit={submit} data-testid="lb-form">
      <label className="vpns__field">
        <span>Name</span>
        <input className="vpns__input" value={v.name} onChange={(e) => set({ name: e.target.value })} placeholder="web-443" />
      </label>
      <div className="lb-form__row">
        <label className="vpns__field lb-form__grow">
          <span>Virtual address</span>
          <input className="vpns__input vpns__input--mono" value={v.address} onChange={(e) => set({ address: e.target.value })} placeholder="10.1.1.10" />
        </label>
        <label className="vpns__field lb-form__port">
          <span>Port</span>
          <input className="vpns__input vpns__input--mono" value={v.port} onChange={(e) => set({ port: e.target.value })} placeholder="any" inputMode="numeric" />
        </label>
        <label className="vpns__field lb-form__port">
          <span>Protocol</span>
          <select className="vpns__input" value={v.protocol} onChange={(e) => set({ protocol: e.target.value as LbProtocol })}>
            <option value="tcp">TCP</option>
            <option value="udp">UDP</option>
            <option value="any">any</option>
          </select>
        </label>
      </div>
      <label className="vpns__field">
        <span>Pool members, one per line</span>
        <textarea className="vpns__input vpns__input--mono" rows={3} value={v.members} onChange={(e) => set({ members: e.target.value })} placeholder={'10.50.0.21:443\n10.50.0.22:443'} />
      </label>
      <label className="vpns__field">
        <span>Source address</span>
        <select className="vpns__input" value={v.translation} onChange={(e) => set({ translation: e.target.value as LbTranslation })}>
          <option value="automap">Its own address (automap)</option>
          <option value="none">Left as the client&rsquo;s</option>
        </select>
      </label>
      <label className="lb-form__check">
        <input type="checkbox" checked={v.enabled} onChange={(e) => set({ enabled: e.target.checked })} /> Enabled
      </label>
      {error != null && <p className="vpns__error">{error}</p>}
      <div className="vpns__actions">
        <button type="submit" className="vpns__primary">
          {saveLabel}
        </button>
        <button type="button" onClick={onClose}>
          Cancel
        </button>
      </div>
    </form>
  );
}

export function VirtualAddressesSection({ deviceId, role }: { deviceId: string; role: string | null | undefined }) {
  const api = useContext(RoutingContext);
  const doc = api?.doc;
  const rows = useMemo(() => (doc == null ? [] : virtualServersOf(doc, deviceId)), [doc, deviceId]);
  const [editing, setEditing] = useState<string | 'new' | null>(null);
  const [error, setError] = useState<string | null>(null);
  if (api == null || doc == null || role !== 'load_balancer') return null;
  const apply = api.applyDocChange;
  const save = (run: () => void): string | null => {
    let refused: string | null = null;
    attempt(run, (e) => (refused = e));
    return refused;
  };
  const summary = rows.length === 0 ? 'none yet' : rows.length === 1 ? addressWords(rows[0]!) : `${rows.length} addresses`;
  return (
    <Fold title="Virtual addresses" summary={summary} testId="virtual-addresses">
      <div className="lb-section" data-testid="virtual-addresses-body">
        {rows.length === 0 && editing == null && (
          <p className="drawing-editor__empty-next">None yet. A virtual address takes flows for one address and port, and hands each to one server in its pool.</p>
        )}
        <ul className="lb-list">
          {rows.map((v) =>
            editing === v.id && apply != null ? (
              <li key={v.id} className="lb-row">
                <Form initial={inputOf(v)} saveLabel="Save" onClose={() => setEditing(null)} onSave={(input) => save(() => apply(editVirtualServer(doc, v.id, input, actorOpts())))} />
              </li>
            ) : (
              <li key={v.id} className="lb-row" data-testid="lb-row">
                <div className="lb-row__head">
                  <span className="lb-row__name">{v.name}</span>
                  <span className="vpns__mono">{addressWords(v)}</span>
                  {!v.enabled && <span className="lb-row__off">disabled</span>}
                </div>
                <div className="lb-row__line">
                  {v.poolId == null ? (
                    'no pool'
                  ) : (
                    <>
                      pool {v.pool} · {v.members.length === 0 ? 'no members yet' : `${v.members.length} member${v.members.length === 1 ? '' : 's'}`}
                      {v.sharedWith.length > 0 ? ` · shared with ${v.sharedWith.join(', ')}` : ''}
                    </>
                  )}
                </div>
                {v.members.length > 0 && <div className="lb-row__line vpns__mono">{v.members.map((m) => (m.port != null ? `${m.address}:${m.port}` : m.address)).join(', ')}</div>}
                <div className="lb-row__line lb-row__muted">{translationWords(v.translation)}</div>
                {v.pasted ? (
                  <div className="lb-row__line lb-row__muted">from a paste</div>
                ) : apply != null && editing == null ? (
                  <div className="lb-row__actions">
                    <button type="button" onClick={() => setEditing(v.id)}>
                      Edit
                    </button>
                    <button type="button" aria-label={`Remove virtual address ${v.name}`} onClick={() => attempt(() => apply(removeVirtualServer(doc, v.id, actorOpts())), setError)}>
                      Remove
                    </button>
                  </div>
                ) : null}
              </li>
            ),
          )}
        </ul>
        {error != null && <p className="vpns__error">{error}</p>}
        {editing === 'new' && apply != null ? (
          <Form initial={BLANK} saveLabel="Add" onClose={() => setEditing(null)} onSave={(input) => save(() => apply(addVirtualServer(doc, deviceId, input, actorOpts()).doc))} />
        ) : (
          apply != null &&
          editing == null && (
            <div className="vpns__actions">
              <button type="button" onClick={() => setEditing('new')} data-testid="lb-add">
                Add virtual address
              </button>
            </div>
          )
        )}
        <p className="lb-row__muted lb-section__note">Health monitors, balancing method and persistence are not recorded, so a trace walks every member.</p>
      </div>
    </Fold>
  );
}
