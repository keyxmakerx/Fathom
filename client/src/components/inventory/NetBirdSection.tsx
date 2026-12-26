// NetBird in the VPN screen (schema 0.57, ADR-0113): groups, access policies, resources with their
// routing peers, and reverse-proxy services, entered by hand. A path trace over this network names
// the policy that lets a flow cross. Nothing is read from NetBird; no key, token or sign-in value
// has a field, and a service keeps only whether each kind of sign-in is on.

import { useMemo, useState } from 'react';

import { parseNodeId, type Document } from '../../document/model';
import {
  POLICY_PROTOCOLS,
  SERVICE_MODES,
  addGroup,
  addPolicy,
  addResource,
  addService,
  hasNetBird,
  readNetBird,
  removeNetBirdItem,
  removeRoutingPeer,
  removeServiceTarget,
  setGroupMember,
  setPolicy,
  setResource,
  setRoutingPeer,
  setService,
  setServiceTarget,
  renameGroup,
  type NbGroup,
  type NbPolicy,
  type NbResource,
  type NbService,
  type NetBirdView,
  type PolicyProtocol,
  type ServiceMode,
} from '../../document/netbird';
import { getSession } from '../../state/sessionState';
import { NetBirdRead } from './NetBirdRead';

interface Props {
  doc: Document;
  overlayId: string;
  applyDocChange: (next: Document) => void;
  canDraw: boolean;
}

const actorOpts = (): { actor: string } | undefined => {
  const s = getSession();
  return s ? { actor: s.accountId } : undefined;
};

function attempt(apply: () => void, setError: (e: string | null) => void): boolean {
  try {
    apply();
    setError(null);
    return true;
  } catch (e) {
    setError(e instanceof Error ? e.message : String(e));
    return false;
  }
}

const PROTOCOL_LABEL: Record<PolicyProtocol, string> = { all: 'Any protocol', tcp: 'TCP', udp: 'UDP', icmp: 'ICMP' };
const MODE_LABEL: Record<ServiceMode, string> = { http: 'HTTP (TLS ends at the proxy)', tcp: 'TCP (passed through)', udp: 'UDP (passed through)', tls: 'TLS (passed through)' };

function devices(doc: Document): { id: string; hostname: string }[] {
  return doc.nodes
    .filter((n) => n.absentSince === undefined && parseNodeId(n.id).kind === 'Device')
    .map((n) => {
      const h = n.fields['Device.hostname'];
      return { id: n.id, hostname: h?.presence === 'set' && typeof h.value === 'string' && h.value !== '' ? h.value : 'unnamed device' };
    })
    .sort((a, b) => a.hostname.localeCompare(b.hostname));
}

function GroupPicks({ label, groups, picked, onToggle, disabled }: { label: string; groups: NbGroup[]; picked: readonly string[]; onToggle: (id: string, on: boolean) => void; disabled: boolean }) {
  return (
    <fieldset className="nb__picks">
      <legend>{label}</legend>
      {groups.length === 0 ? <span className="vpns__note">Add a group first.</span> : null}
      {groups.map((g) => (
        <label key={g.id} className="vpns__check">
          <input type="checkbox" checked={picked.includes(g.id)} disabled={disabled} onChange={(e) => onToggle(g.id, e.target.checked)} />
          {g.name}
        </label>
      ))}
    </fieldset>
  );
}

function GroupRow({ doc, group, view, apply, canDraw }: { doc: Document; group: NbGroup; view: NetBirdView; apply: (d: Document) => void; canDraw: boolean }) {
  const [name, setName] = useState(group.name);
  const [adding, setAdding] = useState('');
  const [error, setError] = useState<string | null>(null);
  const nameOf = (id: string): string => view.resources.find((r) => r.id === id)?.name ?? doc.nodes.find((n) => n.id === id)?.fields['Device.hostname']?.value?.toString() ?? 'unnamed';
  const options = [...devices(doc).map((d) => ({ id: d.id, label: d.hostname })), ...view.resources.map((r) => ({ id: r.id, label: `${r.name} (resource)` }))].filter((o) => !group.memberIds.includes(o.id));
  return (
    <li className="nb__row" data-group-id={group.id}>
      <input className="vpns__input" aria-label="Group name" value={name} onChange={(e) => setName(e.target.value)} disabled={!canDraw} />
      <span className="nb__chips">
        {group.memberIds.length === 0 ? <span className="vpns__note">nothing in it yet</span> : null}
        {group.memberIds.map((m) => (
          <span key={m} className="nb__chip">
            {nameOf(m)}
            {canDraw ? (
              <button type="button" aria-label={`Take ${nameOf(m)} out of ${group.name}`} onClick={() => attempt(() => apply(setGroupMember(doc, group.id, m, false, actorOpts())), setError)}>
                ×
              </button>
            ) : null}
          </span>
        ))}
      </span>
      {canDraw && (
        <span className="vpns__member-actions">
          <select className="vpns__input" aria-label={`Add to ${group.name}`} value={adding} onChange={(e) => { const v = e.target.value; setAdding(''); if (v !== '') attempt(() => apply(setGroupMember(doc, group.id, v, true, actorOpts())), setError); }}>
            <option value="">Add…</option>
            {options.map((o) => (
              <option key={o.id} value={o.id}>
                {o.label}
              </option>
            ))}
          </select>
          <button type="button" disabled={name === group.name} onClick={() => attempt(() => apply(renameGroup(doc, group.id, name, actorOpts())), setError)}>
            Rename
          </button>
          <button type="button" onClick={() => apply(removeNetBirdItem(doc, group.id, actorOpts()))}>
            Remove
          </button>
        </span>
      )}
      {error != null && <p className="vpns__error">{error}</p>}
    </li>
  );
}

function PolicyRow({ doc, policy, view, apply, canDraw }: { doc: Document; policy: NbPolicy; view: NetBirdView; apply: (d: Document) => void; canDraw: boolean }) {
  const [name, setName] = useState(policy.name);
  const [protocol, setProtocol] = useState(policy.protocol);
  const [ports, setPorts] = useState(policy.ports.split('\n').join(', '));
  const [both, setBoth] = useState(policy.bidirectional);
  const [error, setError] = useState<string | null>(null);
  const changed = name !== policy.name || protocol !== policy.protocol || ports !== policy.ports.split('\n').join(', ') || both !== policy.bidirectional;
  const toggle = (side: 'fromIds' | 'toIds') => (id: string, on: boolean) => {
    const cur = policy[side];
    attempt(() => apply(setPolicy(doc, policy.id, { [side]: on ? [...cur, id] : cur.filter((x) => x !== id) }, actorOpts())), setError);
  };
  return (
    <li className="nb__row nb__row--block" data-policy-id={policy.id}>
      <div className="nb__line">
        <input className="vpns__input" aria-label="Policy name" value={name} onChange={(e) => setName(e.target.value)} disabled={!canDraw} />
        <select className="vpns__input" aria-label={`${policy.name} protocol`} value={protocol} onChange={(e) => setProtocol(e.target.value as PolicyProtocol)} disabled={!canDraw}>
          {POLICY_PROTOCOLS.map((p) => (
            <option key={p} value={p}>
              {PROTOCOL_LABEL[p]}
            </option>
          ))}
        </select>
        <input className="vpns__input vpns__input--mono" aria-label={`${policy.name} ports`} value={ports} onChange={(e) => setPorts(e.target.value)} placeholder="ports, e.g. 22, 8000-8100" disabled={!canDraw || protocol === 'all' || protocol === 'icmp'} />
        <label className="vpns__check">
          <input type="checkbox" checked={both} disabled={!canDraw} onChange={(e) => setBoth(e.target.checked)} />
          Both ways
        </label>
      </div>
      <div className="nb__line">
        <GroupPicks label="From" groups={view.groups} picked={policy.fromIds} onToggle={toggle('fromIds')} disabled={!canDraw} />
        <GroupPicks label="To" groups={view.groups} picked={policy.toIds} onToggle={toggle('toIds')} disabled={!canDraw} />
        {canDraw && (
          <span className="vpns__member-actions">
            <button type="button" disabled={!changed} onClick={() => attempt(() => apply(setPolicy(doc, policy.id, { name, protocol, ports: protocol === 'tcp' || protocol === 'udp' ? ports : '', bidirectional: both }, actorOpts())), setError)}>
              Save
            </button>
            <button type="button" onClick={() => apply(removeNetBirdItem(doc, policy.id, actorOpts()))}>
              Remove
            </button>
          </span>
        )}
      </div>
      {error != null && <p className="vpns__error">{error}</p>}
    </li>
  );
}

function ResourceRow({ doc, resource, view, apply, canDraw }: { doc: Document; resource: NbResource; view: NetBirdView; apply: (d: Document) => void; canDraw: boolean }) {
  const [name, setName] = useState(resource.name);
  const [address, setAddress] = useState(resource.address);
  const [peer, setPeer] = useState('');
  const [error, setError] = useState<string | null>(null);
  const spare = devices(doc).filter((d) => !resource.peers.some((p) => p.deviceId === d.id));
  return (
    <li className="nb__row nb__row--block" data-resource-id={resource.id}>
      <div className="nb__line">
        <input className="vpns__input" aria-label="Resource name" value={name} onChange={(e) => setName(e.target.value)} disabled={!canDraw} />
        <input className="vpns__input vpns__input--mono" aria-label={`${resource.name} address`} value={address} onChange={(e) => setAddress(e.target.value)} placeholder="10.20.0.0/24 or files.example.com" disabled={!canDraw} />
        {canDraw && (
          <span className="vpns__member-actions">
            <button type="button" disabled={name === resource.name && address === resource.address} onClick={() => attempt(() => apply(setResource(doc, resource.id, { name, address }, actorOpts())), setError)}>
              Save
            </button>
            <button type="button" onClick={() => apply(removeNetBirdItem(doc, resource.id, actorOpts()))}>
              Remove
            </button>
          </span>
        )}
      </div>
      <fieldset className="nb__picks">
        <legend>In groups</legend>
        {view.groups.length === 0 ? <span className="vpns__note">Add a group first.</span> : null}
        {view.groups.map((g) => (
          <label key={g.id} className="vpns__check">
            <input type="checkbox" checked={resource.groupIds.includes(g.id)} disabled={!canDraw} onChange={(e) => attempt(() => apply(setGroupMember(doc, g.id, resource.id, e.target.checked, actorOpts())), setError)} />
            {g.name}
          </label>
        ))}
      </fieldset>
      <div className="nb__peers">
        <span className="nb__legend">Routing peers</span>
        {resource.peers.length === 0 ? <span className="vpns__note">None yet. A trace cannot reach this resource until a device routes it.</span> : null}
        {resource.peers.map((p) => (
          <div key={`${p.edgeId}|${p.metric ?? ''}|${p.masquerade ?? ''}`} className="nb__line">
            <span className="vpns__member-name">{p.hostname || 'unnamed device'}</span>
            <input className="vpns__input vpns__input--mono nb__metric" aria-label={`${p.hostname} metric`} defaultValue={p.metric ?? ''} placeholder="metric" disabled={!canDraw} onBlur={(e) => { const v = e.target.value.trim(); const next = v === '' ? null : Number(v); if (next !== p.metric) attempt(() => apply(setRoutingPeer(doc, resource.id, p.deviceId, { metric: next }, actorOpts())), setError); }} />
            <select className="vpns__input" aria-label={`${p.hostname} masquerade`} value={p.masquerade === null ? '' : p.masquerade ? 'on' : 'off'} disabled={!canDraw} onChange={(e) => attempt(() => apply(setRoutingPeer(doc, resource.id, p.deviceId, { masquerade: e.target.value === '' ? null : e.target.value === 'on' }, actorOpts())), setError)}>
              <option value="">Masquerade: not entered</option>
              <option value="on">Masquerade on</option>
              <option value="off">Masquerade off</option>
            </select>
            {canDraw && (
              <button type="button" onClick={() => apply(removeRoutingPeer(doc, resource.id, p.deviceId, actorOpts()))}>
                Remove
              </button>
            )}
          </div>
        ))}
        {canDraw && spare.length > 0 && (
          <select className="vpns__input" aria-label={`Add a routing peer to ${resource.name}`} value={peer} onChange={(e) => { const v = e.target.value; setPeer(''); if (v !== '') attempt(() => apply(setRoutingPeer(doc, resource.id, v, {}, actorOpts())), setError); }}>
            <option value="">Add a routing peer…</option>
            {spare.map((d) => (
              <option key={d.id} value={d.id}>
                {d.hostname}
              </option>
            ))}
          </select>
        )}
      </div>
      {error != null && <p className="vpns__error">{error}</p>}
    </li>
  );
}

function ServiceRow({ doc, service, view, apply, canDraw }: { doc: Document; service: NbService; view: NetBirdView; apply: (d: Document) => void; canDraw: boolean }) {
  const [name, setName] = useState(service.name);
  const [domain, setDomain] = useState(service.domain);
  const [target, setTarget] = useState('');
  const [error, setError] = useState<string | null>(null);
  const tick = (key: 'sso' | 'password' | 'pin' | 'link' | 'header' | 'restricted', label: string) => (
    <label className="vpns__check">
      <input type="checkbox" checked={service[key]} disabled={!canDraw} onChange={(e) => attempt(() => apply(setService(doc, service.id, { [key]: e.target.checked }, actorOpts())), setError)} />
      {label}
    </label>
  );
  const none = !service.sso && !service.password && !service.pin && !service.link && !service.header && !service.restricted;
  const options = [...devices(doc).map((d) => ({ id: d.id, label: d.hostname })), ...view.resources.map((r) => ({ id: r.id, label: `${r.name} (resource)` }))].filter((o) => !service.targets.some((t) => t.targetId === o.id));
  const label = (id: string): string => view.resources.find((r) => r.id === id)?.name ?? devices(doc).find((d) => d.id === id)?.hostname ?? 'unnamed';
  return (
    <li className="nb__row nb__row--block" data-service-id={service.id}>
      <div className="nb__line">
        <input className="vpns__input" aria-label="Service name" value={name} onChange={(e) => setName(e.target.value)} disabled={!canDraw} />
        <input className="vpns__input vpns__input--mono" aria-label={`${service.name} domain`} value={domain} onChange={(e) => setDomain(e.target.value)} disabled={!canDraw} />
        <select className="vpns__input" aria-label={`${service.name} mode`} value={service.mode} disabled={!canDraw} onChange={(e) => attempt(() => apply(setService(doc, service.id, { mode: e.target.value as ServiceMode }, actorOpts())), setError)}>
          {SERVICE_MODES.map((m) => (
            <option key={m} value={m}>
              {MODE_LABEL[m]}
            </option>
          ))}
        </select>
        {canDraw && (
          <span className="vpns__member-actions">
            <button type="button" disabled={name === service.name && domain === service.domain} onClick={() => attempt(() => apply(setService(doc, service.id, { name, domain }, actorOpts())), setError)}>
              Save
            </button>
            <button type="button" onClick={() => apply(removeNetBirdItem(doc, service.id, actorOpts()))}>
              Remove
            </button>
          </span>
        )}
      </div>
      <div className="nb__line">
        <span className="nb__legend">Sign-in on</span>
        {tick('sso', 'SSO')}
        {tick('password', 'Password')}
        {tick('pin', 'PIN')}
        {tick('link', 'Shared link')}
        {tick('header', 'Header value')}
        {tick('restricted', 'Restricted access')}
        {none ? <span className="nb__public">No sign-in: public</span> : null}
      </div>
      <p className="vpns__note">Only whether each is on is kept, never the password, PIN, link or header value itself. Restricted access means addresses, countries or NetBird only.</p>
      <div className="nb__line">
        <span className="nb__legend">Points at</span>
        {service.targets.map((t) => (
          <span key={t.edgeId} className="nb__chip">
            {label(t.targetId)}
            {t.port !== null ? `:${t.port}` : ''}
            {canDraw ? (
              <button type="button" aria-label={`Stop pointing ${service.name} at ${label(t.targetId)}`} onClick={() => apply(removeServiceTarget(doc, service.id, t.targetId, actorOpts()))}>
                ×
              </button>
            ) : null}
          </span>
        ))}
        {canDraw && options.length > 0 && (
          <select className="vpns__input" aria-label={`Point ${service.name} at`} value={target} onChange={(e) => { const v = e.target.value; setTarget(''); if (v !== '') attempt(() => apply(setServiceTarget(doc, service.id, v, null, actorOpts())), setError); }}>
            <option value="">Point at…</option>
            {options.map((o) => (
              <option key={o.id} value={o.id}>
                {o.label}
              </option>
            ))}
          </select>
        )}
      </div>
      {error != null && <p className="vpns__error">{error}</p>}
    </li>
  );
}

/** A one-line add form: a name, a second box where the kind needs one, and Add. */
function AddOne({ label, second, placeholder2, onAdd }: { label: string; second?: boolean; placeholder2?: string; onAdd: (a: string, b: string) => void }) {
  const [a, setA] = useState('');
  const [b, setB] = useState('');
  const [error, setError] = useState<string | null>(null);
  return (
    <form
      className="vpns__add-member"
      aria-label={`Add a ${label}`}
      onSubmit={(e) => {
        e.preventDefault();
        if (attempt(() => onAdd(a, b), setError)) {
          setA('');
          setB('');
        }
      }}
    >
      <input className="vpns__input" aria-label={`${label} name`} value={a} onChange={(e) => setA(e.target.value)} placeholder={`${label} name`} />
      {second ? <input className="vpns__input vpns__input--mono" aria-label={`${label} ${placeholder2}`} value={b} onChange={(e) => setB(e.target.value)} placeholder={placeholder2} /> : null}
      <button type="submit">Add {label}</button>
      {error != null && <p className="vpns__error">{error}</p>}
    </form>
  );
}

export function NetBirdSection({ doc, overlayId, applyDocChange, canDraw }: Props) {
  const view = useMemo(() => readNetBird(doc, overlayId), [doc, overlayId]);
  const apply = applyDocChange;
  const sig = (parts: unknown[]): string => JSON.stringify(parts);
  return (
    <section className="nb" aria-label="NetBird access">
      <h4 className="vpns__sub">NetBird access</h4>
      <p className="vpns__note">
        {hasNetBird(view)
          ? 'A path trace over this network says which policy lets a flow cross. You can enter it here, or have a Steward read it from NetBird and choose what goes in.'
          : 'Optional. Add groups and policies and a path trace will say which policy lets a flow cross, or that none does. With no policy here the trace does not judge this network.'}
      </p>
      <NetBirdRead doc={doc} overlayId={overlayId} applyDocChange={applyDocChange} canDraw={canDraw} />

      <h5 className="nb__h">Groups</h5>
      <ul className="vpns__members">
        {view.groups.map((g) => (
          <GroupRow key={sig([g.id, g.name, g.memberIds])} doc={doc} group={g} view={view} apply={apply} canDraw={canDraw} />
        ))}
      </ul>
      {canDraw && <AddOne label="group" onAdd={(a) => apply(addGroup(doc, overlayId, a, actorOpts()).doc)} />}

      <h5 className="nb__h">Policies</h5>
      <p className="vpns__note">NetBird allows nothing until a policy does. A policy lets the groups in From reach the groups in To.</p>
      <ul className="vpns__members">
        {view.policies.map((p) => (
          <PolicyRow key={sig([p.id, p.name, p.protocol, p.ports, p.bidirectional, p.fromIds, p.toIds])} doc={doc} policy={p} view={view} apply={apply} canDraw={canDraw} />
        ))}
      </ul>
      {canDraw && <AddOne label="policy" onAdd={(a) => apply(addPolicy(doc, overlayId, { name: a, protocol: 'all' }, actorOpts()).doc)} />}

      <h5 className="nb__h">Resources</h5>
      <ul className="vpns__members">
        {view.resources.map((r) => (
          <ResourceRow key={sig([r.id, r.name, r.address, r.groupIds, r.peers])} doc={doc} resource={r} view={view} apply={apply} canDraw={canDraw} />
        ))}
      </ul>
      {canDraw && <AddOne label="resource" second placeholder2="10.20.0.0/24 or a domain" onAdd={(a, b) => apply(addResource(doc, overlayId, { name: a, address: b }, actorOpts()).doc)} />}

      <h5 className="nb__h">Reverse-proxy services</h5>
      <ul className="vpns__members">
        {view.services.map((s) => (
          <ServiceRow key={sig([s.id, s.name, s.domain, s.mode, s.sso, s.password, s.pin, s.link, s.header, s.restricted, s.targets])} doc={doc} service={s} view={view} apply={apply} canDraw={canDraw} />
        ))}
      </ul>
      {canDraw && <AddOne label="service" second placeholder2="wiki.example.com" onAdd={(a, b) => apply(addService(doc, overlayId, { name: a, domain: b, mode: 'http' }, actorOpts()).doc)} />}
    </section>
  );
}
