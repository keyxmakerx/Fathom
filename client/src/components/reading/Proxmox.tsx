// A Proxmox host in the device panel (ADR-0095, card d57): the three commands that make a
// read-only token, what the newest reading found, and the review that turns it into suggestions.
// Every row is a suggestion; nothing is written until Accept, and then as one undo step. "Gone" is
// never ticked for you.

import { useMemo, useState, type JSX } from 'react';

import type { KeptReading } from '../../api/deviceRead';
import type { Document } from '../../document/model';
import type { EditorChange } from '../drawing';
import { VaultModal } from '../vault/Modal';
import { readProxmox, reviewProxmox, type ProxmoxReading, type ReviewRow, type RowState } from './proxmoxReview';

/** The commands that make a read-only token on the host, as the Proxmox VE admin guide writes them
 * (pve-docs `pveum.adoc`, "API Tokens" and the token example under "Examples", read 2026-12-11):
 * privilege separation on, so the token has only what its ACL gives it; PVEAuditor, Proxmox's
 * read-only role; and an expiry date. */
export const PVEUM_COMMANDS: readonly string[] = [
  'pveum user add fathom@pve',
  'pveum user token add fathom@pve reader -privsep 1 -expire <unix time>',
  "pveum acl modify / -token 'fathom@pve!reader' -role PVEAuditor",
];

export function TokenSteps(): JSX.Element {
  return (
    <div data-testid="pve-token-steps">
      <div className="lbl">Make a read-only token on the host</div>
      <pre className="pve-cmds">{PVEUM_COMMANDS.join('\n')}</pre>
      <div className="small muted">
        Privilege separation on, so the token has only what you give it; PVEAuditor is Proxmox's read-only role; an expiry date. Add it to the vault as an API
        login: the token id (fathom@pve!reader) as its user and the secret, shown once, as its password, ticked read-only.
      </div>
    </div>
  );
}

/** "cluster “lab”, 2 nodes, 5 guests". */
export function proxmoxWords(r: ProxmoxReading): string {
  const n = r.nodes.length;
  const g = r.guests.length;
  return `${r.cluster ? `cluster “${r.cluster}”, ` : ''}${n} node${n === 1 ? '' : 's'}, ${g} guest${g === 1 ? '' : 's'}`;
}

const CHIP: Record<RowState, string> = { match: 'Match', new: 'New', differ: 'Differs', moved: 'Moved', gone: 'Gone' };

function clock(ms: number): string {
  const d = new Date(ms);
  return `${String(d.getHours()).padStart(2, '0')}:${String(d.getMinutes()).padStart(2, '0')}`;
}

export interface ProxmoxReviewProps {
  doc: Document;
  deviceId: string;
  hostname: string;
  latest: KeptReading;
  canDraw: boolean;
  onEdit(change: EditorChange): { refused: string } | void;
  onClose(): void;
}

/** The review: what Proxmox says against what the design says, a row per node, bridge and guest. */
export function ProxmoxReview({ doc, deviceId, hostname, latest, canDraw, onEdit, onClose }: ProxmoxReviewProps): JSX.Element {
  const reading = useMemo(() => readProxmox(latest.reading), [latest.reading]);
  const rows: ReviewRow[] = useMemo(() => (reading ? reviewProxmox(doc, deviceId, reading, latest.incomplete) : []), [doc, deviceId, reading, latest.incomplete]);
  const [flipped, setFlipped] = useState<ReadonlySet<string>>(new Set());
  const [refusal, setRefusal] = useState('');
  const isTicked = (r: ReviewRow) => r.writes && r.ticked !== flipped.has(r.key);
  const counts = (r: ReviewRow) => !r.gate && isTicked(r) && r.needs.every((k) => rows.some((x) => x.key === k && isTicked(x)));
  const ticked = rows.filter(counts);
  const flip = (key: string) => {
    const next = new Set(flipped);
    if (next.has(key)) next.delete(key);
    else next.add(key);
    setFlipped(next);
  };
  const accept = () => {
    if (!reading || ticked.length === 0) return;
    const r = onEdit({ kind: 'proxmox-accept', deviceId, reading, keys: ticked.map((x) => x.key), incomplete: latest.incomplete });
    if (r && 'refused' in r) setRefusal(r.refused);
    else onClose();
  };
  const title = `${hostname} · what Proxmox says`;
  return (
    <VaultModal title={title} onClose={onClose} wide testId="pve-review">
      <div className="pve-review">
        <div className="pve-review__head">
          <span className="muted">
            read {clock(latest.readAt)}
            {reading ? ` · ${proxmoxWords(reading)}` : ''}
          </span>
          {canDraw ? (
            <button type="button" className="btn-main" disabled={ticked.length === 0} onClick={accept} data-testid="pve-accept">
              Accept {ticked.length} ticked
            </button>
          ) : null}
        </div>
        {!reading ? (
          <div className="read-fail">This reading is not one Fathom can show. Read it again.</div>
        ) : rows.length === 0 ? (
          <div className="small muted">Proxmox listed no other nodes, no bridges and no guests.</div>
        ) : (
          <table className="pve-table" data-testid="pve-rows">
            <thead>
              <tr>
                <th aria-label="Ticked" />
                <th>Thing</th>
                <th>What Proxmox says</th>
                <th>What the design says</th>
                <th aria-label="State" />
              </tr>
            </thead>
            <tbody>
              {rows.map((r) => (
                <tr key={r.key} className={`pve-row pve-row--${r.state}`} data-testid={`pve-row-${r.key}`}>
                  <td>
                    {r.writes ? (
                      <input type="checkbox" checked={isTicked(r)} disabled={!canDraw} onChange={() => flip(r.key)} aria-label={r.gate ? `Let this read change what is on ${r.thing}` : `Accept ${r.thing}`} />
                    ) : (
                      <span className="pve-nothing" aria-label="Nothing to change" />
                    )}
                  </td>
                  <td>
                    <b>{r.thing}</b> <span className="muted">{r.sub}</span>
                  </td>
                  <td className={r.state === 'moved' ? 'pve-strong' : undefined}>{r.says}</td>
                  <td className="muted">{r.design}</td>
                  <td>
                    <span className={`pve-chip pve-chip--${r.state}`}>{CHIP[r.state]}</span>
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        )}
        {refusal ? <div className="read-fail">{refusal}</div> : null}
        <div className="small muted">
          Matched by node name, then by MAC. Dropped in the reader before anything leaves it: cloud-init passwords and SSH keys, guest descriptions and
          every setting Fathom does not draw
          {latest.unread ? ` (${latest.unread} here)` : ''}. “Gone” is never ticked for you.
          {rows.some((r) => r.gate) ? ' A node the design already has is changed only when its row is ticked; one not drawn as a server is never ticked for you.' : ''}
          {rows.some((r) => r.kind === 'node' && r.state === 'new') ? ' A guest on a node the design does not have yet goes in with that node.' : ''}
          {latest.incomplete.includes('guests') ? ' The list of guests was cut short, so nothing is marked Gone.' : ''}
        </div>
      </div>
    </VaultModal>
  );
}
