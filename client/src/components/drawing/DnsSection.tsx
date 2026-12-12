// MOD-12: DNS servers on the panel (sign-off: option A, approved 2026-12-12). A device or container that runs a DNS
// server shows what it is ("DNS · Unbound · resolver"), who it forwards to (another server in the design, a link; or
// addresses outside it), the zones it serves, and on the target a quiet line saying who forwards to it. A server in a
// container sits under that container in the Containers section; a device's own get a DNS fold. A person with Draw adds,
// edits and removes them with small forms; a reader sees the same lists without the controls. Nothing is looked up
// (invariant 2), and the rules a form can break are the Rust guards', whose words come back as the refusal.

import { useState } from 'react';

import {
  DNS_FOOTNOTE,
  roleWords,
  softwareWords,
  type ContainerDns,
  type DnsChange,
  type DnsServerRef,
  type DnsServerView,
  type AnsweredForwardView,
  type ForwardView,
} from '../../document/dns';
import type { EditorActions } from './contract';
import { ForwardForm, ForwardersForm, ServerForm, ZoneForm } from './DnsForms';
import { Fold } from './Fold';
import './dns.css';

// ---------------------------------------------------------------------------
// Words

/** "DNS · Unbound · resolver". */
export const serverTitle = (s: Pick<DnsServerView, 'softwareWords' | 'role'>): string => {
  const role = roleWords(s.role);
  return `DNS · ${s.softwareWords}${role === '' ? '' : ` · ${role}`}`;
};

/** Who a forward or a forwarded-from line names: "Ruby (Pi-hole)", "pihole on dockerhost (Pi-hole)". */
const nameOf = (r: DnsServerRef) => (
  <>
    <strong>{r.ownerName}</strong>
    {r.onHost === null ? '' : ` on ${r.onHost}`} ({r.softwareWords})
  </>
);

/** The quiet line on the target: "Ruby answers forwards from Painite". */
export const answersWords = (owner: string, a: AnsweredForwardView): string =>
  `${owner} answers forwards from ${a.from.ownerName}${a.from.onHost === null ? '' : ` on ${a.from.onHost}`}${a.domain === null ? '' : ` for ${a.domain}`}`;

export const outsideWords = (forwarders: readonly string[]): string => `Forwards to ${forwarders.join(', ')}`;

// ---------------------------------------------------------------------------
// Making a change: the one place a form's change is sent and a refusal kept

function useRun(actions: EditorActions) {
  const [busy, setBusy] = useState(false);
  const [refusal, setRefusal] = useState<string | null>(null);
  const onDns = actions.dns?.onDns;
  /** Resolves true when the change was made. */
  const run = async (change: DnsChange): Promise<boolean> => {
    if (onDns == null || busy) return false;
    setBusy(true);
    setRefusal(null);
    const result = await onDns(change);
    setBusy(false);
    if (result?.refused) {
      setRefusal(result.refused);
      return false;
    }
    return true;
  };
  return { busy, refusal, clear: () => setRefusal(null), run, canEdit: onDns != null };
}

function Refusal({ words }: { words: string | null }) {
  if (words == null) return null;
  return (
    <div className="dns__refusal" role="alert" data-testid="dns-refusal">
      {words}
    </div>
  );
}

// ---------------------------------------------------------------------------
// One server

type Mode = 'none' | 'edit' | 'remove' | 'forward' | 'forwarders' | 'zone';

function ForwardLine({ f, canEdit, busy, onRemove }: { f: ForwardView; canEdit: boolean; busy: boolean; onRemove: () => void }) {
  return (
    <li className="dns__line" data-testid="dns-forward-row">
      <span>
        {f.domain === null ? (
          <>Forwards to {nameOf(f.to)} for everything</>
        ) : (
          <>
            Forwards <code>{f.domain}</code> to {nameOf(f.to)}
          </>
        )}
      </span>
      {canEdit ? (
        <button type="button" className="btn btn-quiet btn-small" onClick={onRemove} disabled={busy} aria-label={`Stop forwarding ${f.domain ?? 'everything'} to ${f.to.label}`}>
          Remove
        </button>
      ) : null}
    </li>
  );
}

export function DnsServerBlock({ server, actions }: { server: DnsServerView; actions: EditorActions }) {
  const [mode, setMode] = useState<Mode>('none');
  const { busy, refusal, clear, run, canEdit } = useRun(actions);
  const close = () => {
    setMode('none');
    clear();
  };
  // A change that was made closes the form; one that was refused keeps it open with the words under it.
  const send = async (change: DnsChange) => {
    if (await run(change)) setMode('none');
  };
  const dns = actions.dns;
  const forms = canEdit && mode !== 'none';
  const hasLines = server.forwards.length > 0 || server.forwarders.length > 0 || server.zones.length > 0;
  return (
    <div className="dns__server" data-testid="dns-server">
      <div>
        <span className="dns__title" data-testid="dns-title">
          {serverTitle(server)}
        </span>
        {server.note !== '' ? <span className="dns__note"> · {server.note}</span> : null}
      </div>
      {hasLines ? (
        <ul className="dns__lines" data-testid="dns-lines">
          {server.forwards.map((f) => (
            <ForwardLine key={f.edgeId} f={f} canEdit={canEdit} busy={busy} onRemove={() => void run({ kind: 'remove-forward', edgeId: f.edgeId })} />
          ))}
          {server.forwarders.length > 0 ? (
            <li className="dns__line" data-testid="dns-outside">
              <span>
                {outsideWords(server.forwarders)}
                <span className="dns__outside-note"> · outside the design</span>
              </span>
            </li>
          ) : null}
          {server.zones.map((z) => (
            <li key={z.edgeId} className="dns__line" data-testid="dns-zone-row">
              <span>
                Serves <code>{z.zone.name}</code>
                {z.zone.note !== '' ? <span className="dns__note"> · {z.zone.note}</span> : null}
              </span>
              {canEdit ? (
                <button
                  type="button"
                  className="btn btn-quiet btn-small"
                  onClick={() => void run({ kind: 'stop-serving', edgeId: z.edgeId })}
                  disabled={busy}
                  aria-label={`Stop serving ${z.zone.name}`}
                >
                  Stop
                </button>
              ) : null}
            </li>
          ))}
        </ul>
      ) : null}
      {server.answers.map((a) => (
        <p key={a.edgeId} className="dns__answers" data-testid="dns-answers">
          {answersWords(server.ownerName, a)}
        </p>
      ))}
      {forms && mode === 'edit' ? (
        <ServerForm
          ownerId={server.ownerId}
          initial={server}
          submit="Save"
          busy={busy}
          onSubmit={(c) => void send(c)}
          onCancel={close}
          onEdit={clear}
          extra={
            <button type="button" className="btn btn-danger btn-small" onClick={() => setMode('remove')} disabled={busy} data-testid="dns-remove">
              Remove server
            </button>
          }
        />
      ) : null}
      {forms && mode === 'remove' ? (
        <div className="dns__confirm" role="group" aria-label={`Remove ${server.softwareWords}`}>
          <p>
            Remove {server.softwareWords} from this design? {server.ownerName} stays, and so do the zones. Its forwards, and the ones to it, go. Undo brings it back.
          </p>
          <div className="dns__buttons">
            <button type="button" className="btn btn-danger btn-small" onClick={() => void send({ kind: 'remove-server', id: server.id })} disabled={busy} data-testid="dns-remove-confirm">
              Remove
            </button>
            <button type="button" className="btn btn-quiet btn-small" onClick={close} disabled={busy}>
              Keep it
            </button>
          </div>
        </div>
      ) : null}
      {forms && mode === 'forward' ? (
        <ForwardForm server={server} targets={dns?.servers() ?? []} busy={busy} onSubmit={(c) => void send(c)} onCancel={close} onEdit={clear} />
      ) : null}
      {forms && mode === 'forwarders' ? <ForwardersForm server={server} busy={busy} onSubmit={(c) => void send(c)} onCancel={close} onEdit={clear} /> : null}
      {forms && mode === 'zone' ? (
        <ZoneForm server={server} zones={dns?.zones() ?? []} busy={busy} onSubmit={(c) => void send(c)} onCancel={close} onEdit={clear} />
      ) : null}
      {canEdit && mode === 'none' ? (
        <div className="dns__buttons">
          <button type="button" className="btn btn-quiet btn-small" onClick={() => setMode('edit')} aria-label={`Edit ${serverTitle(server)}`} data-testid="dns-edit">
            Edit
          </button>
          <button type="button" className="btn btn-quiet btn-small" onClick={() => setMode('forward')} data-testid="dns-forward">
            Forward to a server
          </button>
          <button type="button" className="btn btn-quiet btn-small" onClick={() => setMode('forwarders')} data-testid="dns-outside-edit">
            Outside forwarders
          </button>
          <button type="button" className="btn btn-quiet btn-small" onClick={() => setMode('zone')} data-testid="dns-zone">
            Serve a zone
          </button>
        </div>
      ) : null}
      <Refusal words={refusal} />
    </div>
  );
}

// ---------------------------------------------------------------------------
// The servers of one owner, and the way to add one

function DnsOwnerList({
  actions,
  ownerId,
  servers,
  startAdding,
  onClosed,
}: {
  actions: EditorActions;
  ownerId: string;
  servers: readonly DnsServerView[];
  startAdding?: boolean;
  /** Called when the form is closed, for a list that is only there while adding. */
  onClosed?: () => void;
}) {
  const [adding, setAdding] = useState(startAdding === true);
  const { busy, refusal, clear, run, canEdit } = useRun(actions);
  const close = () => {
    setAdding(false);
    clear();
    onClosed?.();
  };
  const send = async (change: DnsChange) => {
    if (await run(change)) close();
  };
  return (
    <div className="dns" data-testid="dns">
      {servers.map((s) => (
        <DnsServerBlock key={s.id} server={s} actions={actions} />
      ))}
      {adding && canEdit ? (
        <ServerForm ownerId={ownerId} initial={null} submit="Add DNS server" busy={busy} onSubmit={(c) => void send(c)} onCancel={close} onEdit={clear} />
      ) : canEdit && startAdding !== true ? (
        <button type="button" className="btn btn-quiet btn-small dns__add" onClick={() => setAdding(true)} data-testid="dns-add">
          Add a DNS server
        </button>
      ) : null}
      <Refusal words={refusal} />
    </div>
  );
}

/** What a container's row in the Containers section adds: its DNS servers, and for a person with Draw the way to add one. */
export function ContainerDnsBlock({ container, actions }: { container: ContainerDns; actions: EditorActions }) {
  if (container.servers.length === 0 && actions.dns?.onDns == null) return null;
  return <DnsOwnerList actions={actions} ownerId={container.id} servers={container.servers} />;
}

/** The one line under the DNS fold and the Containers list. */
export function DnsFootnote() {
  return (
    <p className="dns__footnote" data-testid="dns-footnote">
      {DNS_FOOTNOTE}
    </p>
  );
}

// ---------------------------------------------------------------------------
// The device's own fold

/** A device's own DNS servers (a resolver on a firewall, one on a Pi). Not drawn for a device with none, unless the
 * person starts adding one. */
export function DnsSection({ deviceId, actions }: { deviceId: string; actions: EditorActions }) {
  const [adding, setAdding] = useState(false);
  const read = actions.dns?.dnsOf(deviceId) ?? null;
  const canEdit = actions.dns?.onDns != null;
  if (read == null) return null;
  const empty = read.own.length === 0;
  if (empty && !adding) {
    if (!canEdit) return null;
    return (
      <button type="button" className="btn btn-quiet btn-small dns__start" onClick={() => setAdding(true)} data-testid="dns-start">
        Add a DNS server for this device
      </button>
    );
  }
  const summary = empty ? 'none' : read.own.map((s) => softwareWords(s.software)).join(', ');
  return (
    <Fold title="DNS" summary={summary} testId="dns-fold" open>
      <DnsOwnerList actions={actions} ownerId={read.deviceId} servers={read.own} startAdding={empty} onClosed={() => setAdding(false)} />
      <DnsFootnote />
    </Fold>
  );
}
