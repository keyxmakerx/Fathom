// MOD-12: the small forms of the DNS section. Each makes one `DnsChange` and says nothing about what is allowed: the
// rules (one server of a kind per box, no forward to itself, what a name or an address may be) are the Rust guards',
// and their words come back as the refusal. `onEdit` is called on every edit so an earlier refusal stops showing.

import { useState, type FormEvent, type ReactNode } from 'react';

import {
  DNS_ROLES,
  DNS_ROLE_WORDS,
  DNS_SOFTWARE,
  DNS_SOFTWARE_WORDS,
  splitAddresses,
  type DnsChange,
  type DnsServerRef,
  type DnsServerView,
  type DnsZoneView,
} from '../../document/dns';
import './dns.css';

interface FormProps {
  busy: boolean;
  onSubmit: (change: DnsChange) => void;
  onCancel: () => void;
  onEdit?: () => void;
}

function Buttons({ submit, disabled, busy, onCancel, extra }: { submit: string; disabled?: boolean; busy: boolean; onCancel: () => void; extra?: ReactNode }) {
  return (
    <div className="dns__buttons">
      <button type="submit" className="btn btn-main btn-small" disabled={busy || disabled === true} data-testid="dns-submit">
        {submit}
      </button>
      <button type="button" className="btn btn-quiet btn-small" onClick={onCancel} disabled={busy}>
        Cancel
      </button>
      {extra}
    </div>
  );
}

// ---------------------------------------------------------------------------
// A server: what runs, and what it is for

interface ServerDraft {
  software: string;
  role: string;
  note: string;
}

export function ServerForm({
  ownerId,
  initial,
  submit,
  extra,
  busy,
  onSubmit,
  onCancel,
  onEdit,
}: FormProps & { ownerId: string; initial: DnsServerView | null; submit: string; extra?: ReactNode }) {
  const from: ServerDraft = { software: initial?.software ?? 'unbound', role: initial?.role ?? 'resolver', note: initial?.note ?? '' };
  const [draft, setDraft] = useState<ServerDraft>(from);
  const set = (change: Partial<ServerDraft>) => {
    setDraft((d) => ({ ...d, ...change }));
    onEdit?.();
  };
  const send = (e: FormEvent) => {
    e.preventDefault();
    if (initial === null) {
      onSubmit({
        kind: 'add-server',
        fields: { ownerId, software: draft.software, role: draft.role, ...(draft.note.trim() !== '' ? { note: draft.note } : {}) },
      });
      return;
    }
    const patch: { software?: string; role?: string; note?: string | null } = {};
    if (draft.software !== from.software) patch.software = draft.software;
    if (draft.role !== from.role) patch.role = draft.role;
    if (draft.note !== from.note) patch.note = draft.note.trim() === '' ? null : draft.note;
    if (Object.keys(patch).length === 0) onCancel();
    else onSubmit({ kind: 'edit-server', id: initial.id, patch });
  };
  return (
    <form className="dns__form" onSubmit={send} data-testid="dns-server-form">
      <label className="dns__label">
        <span className="drawing-editor__field-label">Runs</span>
        <select value={draft.software} onChange={(e) => set({ software: e.target.value })} data-testid="dns-software">
          {DNS_SOFTWARE.map((s) => (
            <option key={s} value={s}>
              {DNS_SOFTWARE_WORDS[s]}
            </option>
          ))}
        </select>
      </label>
      <label className="dns__label">
        <span className="drawing-editor__field-label">Used as</span>
        <select value={draft.role} onChange={(e) => set({ role: e.target.value })} data-testid="dns-role">
          {DNS_ROLES.map((r) => (
            <option key={r} value={r}>
              {DNS_ROLE_WORDS[r]}
            </option>
          ))}
        </select>
      </label>
      <label className="dns__label">
        <span className="drawing-editor__field-label">Note</span>
        <input type="text" value={draft.note} onChange={(e) => set({ note: e.target.value })} autoComplete="off" data-testid="dns-note" />
      </label>
      <Buttons submit={submit} busy={busy} onCancel={onCancel} extra={extra} />
    </form>
  );
}

// ---------------------------------------------------------------------------
// A forward to another server in the design

export function ForwardForm({ server, targets, busy, onSubmit, onCancel, onEdit }: FormProps & { server: DnsServerView; targets: readonly DnsServerRef[] }) {
  // The first server that is not this one; this one is still listed, so the guard's words answer a forward to itself.
  const first = targets.find((t) => t.id !== server.id) ?? targets[0];
  const [target, setTarget] = useState(first?.id ?? '');
  const [scope, setScope] = useState<'all' | 'domain'>('all');
  const [domain, setDomain] = useState('');
  const send = (e: FormEvent) => {
    e.preventDefault();
    onSubmit({ kind: 'add-forward', fields: { serverId: server.id, targetId: target, ...(scope === 'domain' ? { domain } : {}) } });
  };
  return (
    <form className="dns__form" onSubmit={send} data-testid="dns-forward-form">
      <label className="dns__label">
        <span className="drawing-editor__field-label">Forwards to</span>
        <select
          value={target}
          onChange={(e) => {
            setTarget(e.target.value);
            onEdit?.();
          }}
          data-testid="dns-forward-target"
        >
          {targets.map((t) => (
            <option key={t.id} value={t.id}>
              {t.label}
            </option>
          ))}
        </select>
      </label>
      <label className="dns__label">
        <span className="drawing-editor__field-label">For</span>
        <select
          value={scope}
          onChange={(e) => {
            setScope(e.target.value === 'domain' ? 'domain' : 'all');
            onEdit?.();
          }}
          data-testid="dns-forward-scope"
        >
          <option value="all">Everything</option>
          <option value="domain">One domain</option>
        </select>
      </label>
      {scope === 'domain' ? (
        <label className="dns__label">
          <span className="drawing-editor__field-label">Domain</span>
          <input
            type="text"
            value={domain}
            onChange={(e) => {
              setDomain(e.target.value);
              onEdit?.();
            }}
            placeholder="lab.internal"
            autoComplete="off"
            autoCapitalize="off"
            spellCheck={false}
            data-testid="dns-forward-domain"
          />
        </label>
      ) : null}
      <Buttons submit="Add forward" busy={busy} onCancel={onCancel} disabled={target === '' || (scope === 'domain' && domain.trim() === '')} />
    </form>
  );
}

// ---------------------------------------------------------------------------
// Forwarders outside the design

export function ForwardersForm({ server, busy, onSubmit, onCancel, onEdit }: FormProps & { server: DnsServerView }) {
  const from = server.forwarders.join(', ');
  const [text, setText] = useState(from);
  const send = (e: FormEvent) => {
    e.preventDefault();
    const list = splitAddresses(text);
    if (list.join(', ') === from) onCancel();
    else onSubmit({ kind: 'edit-server', id: server.id, patch: { forwarders: list } });
  };
  return (
    <form className="dns__form" onSubmit={send} data-testid="dns-forwarders-form">
      <label className="dns__label">
        <span className="drawing-editor__field-label">Forwards everything else to (outside the design)</span>
        <input
          type="text"
          value={text}
          onChange={(e) => {
            setText(e.target.value);
            onEdit?.();
          }}
          placeholder="1.1.1.1, 9.9.9.9"
          autoComplete="off"
          spellCheck={false}
          data-testid="dns-forwarders"
        />
      </label>
      <Buttons submit="Save forwarders" busy={busy} onCancel={onCancel} />
    </form>
  );
}

// ---------------------------------------------------------------------------
// A zone it serves

const NEW_ZONE = '';

export function ZoneForm({ server, zones, busy, onSubmit, onCancel, onEdit }: FormProps & { server: DnsServerView; zones: readonly DnsZoneView[] }) {
  const served = new Set(server.zones.map((z) => z.zone.id));
  const offered = zones.filter((z) => !served.has(z.id));
  const [pick, setPick] = useState(offered[0]?.id ?? NEW_ZONE);
  const [name, setName] = useState('');
  const [note, setNote] = useState('');
  const isNew = pick === NEW_ZONE;
  const send = (e: FormEvent) => {
    e.preventDefault();
    onSubmit({
      kind: 'serve-zone',
      serverId: server.id,
      zone: isNew ? { name, ...(note.trim() !== '' ? { note } : {}) } : { zoneId: pick },
    });
  };
  return (
    <form className="dns__form" onSubmit={send} data-testid="dns-zone-form">
      {offered.length > 0 ? (
        <label className="dns__label">
          <span className="drawing-editor__field-label">Serves the zone</span>
          <select
            value={pick}
            onChange={(e) => {
              setPick(e.target.value);
              onEdit?.();
            }}
            data-testid="dns-zone-pick"
          >
            {offered.map((z) => (
              <option key={z.id} value={z.id}>
                {z.name}
              </option>
            ))}
            <option value={NEW_ZONE}>A new zone</option>
          </select>
        </label>
      ) : null}
      {isNew ? (
        <>
          <label className="dns__label">
            <span className="drawing-editor__field-label">Zone name</span>
            <input
              type="text"
              value={name}
              onChange={(e) => {
                setName(e.target.value);
                onEdit?.();
              }}
              placeholder="home.arpa"
              autoComplete="off"
              autoCapitalize="off"
              spellCheck={false}
              data-testid="dns-zone-name"
            />
          </label>
          <label className="dns__label">
            <span className="drawing-editor__field-label">Note</span>
            <input
              type="text"
              value={note}
              onChange={(e) => {
                setNote(e.target.value);
                onEdit?.();
              }}
              autoComplete="off"
              data-testid="dns-zone-note"
            />
          </label>
        </>
      ) : null}
      <Buttons submit="Serve zone" busy={busy} onCancel={onCancel} disabled={isNew && name.trim() === ''} />
    </form>
  );
}
