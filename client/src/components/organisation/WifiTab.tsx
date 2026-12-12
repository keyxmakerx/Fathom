// Steward › IP plan › Wi-Fi (MOD-10, sign-off r-model-gaps-after, approved 2026-12-11): every Wi-Fi network in every
// design this person may read, grouped by VLAN, from the estate index. Read-only: a network is added on an access point's
// panel in its design, and the passphrase is never stored anywhere in Fathom's designs (ADR-0042).

import { useEffect, useState } from 'react';

import { openElsewhere } from '../../api/estate';
import { fetchPlanVlanNames } from '../../api/ipPlan';
import { fetchWifi, type WifiList, type WifiRow } from '../../api/wifi';
import { describeError } from '../../api/invitations';
import { bandsWords, WIFI_SECURITY_WORDS, type WifiSecurity } from '../../document/wifi';
import { coverageSentence } from '../inventory/EverywherePanel';
import { EmptyState } from '../ui/EmptyState';
import { groupByVlan, groupWords } from './wifiModel';
import './wifiTab.css';

export type WifiLoad = { status: 'loading' } | { status: 'error'; message: string } | { status: 'ready'; value: WifiList };

const securityWords = (s: string): string => WIFI_SECURITY_WORDS[s as WifiSecurity] ?? s;

function Row({ row }: { row: WifiRow }) {
  const facts = [bandsWords(row.bands), securityWords(row.security), row.hidden ? 'hidden' : ''].filter(Boolean).join(' · ');
  return (
    <li className="wifi-tab__row" data-testid="wifi-tab-row">
      <span className="wifi-tab__ssid">{row.ssid || 'unnamed'}</span>
      <span className="wifi-tab__facts">{facts || 'bands and security not stated'}</span>
      <span className="wifi-tab__aps" title={row.apNames || undefined}>
        {row.aps === 0 ? 'no AP yet' : `${row.aps} ${row.aps === 1 ? 'AP' : 'APs'}`}
      </span>
      <button type="button" className="btn-link wifi-tab__design" onClick={() => openElsewhere(row.design, row.open)} aria-label={`Open ${row.designName ?? 'the unnamed design'} at ${row.ssid}`}>
        {row.designName ?? 'Unnamed design'}
      </button>
    </li>
  );
}

export function WifiTabView({ load, vlanNames }: { load: WifiLoad; vlanNames?: ReadonlyMap<number, string> }) {
  if (load.status === 'loading') return <p className="home__muted">Loading…</p>;
  if (load.status === 'error') {
    return (
      <p className="home__error" role="alert">
        {load.message}
      </p>
    );
  }
  const { rows } = load.value;
  const groups = groupByVlan(rows);
  return (
    <div className="wifi-tab" data-testid="ip-plan-wifi">
      <p className="org-field__hint">
        Every Wi-Fi network in the designs you can open, by the VLAN its clients land on. Nothing is added here: a network is added on an access point’s panel, in its design. The passphrase is never
        stored here. Keep it in the vault.
      </p>
      {rows.length === 0 ? (
        <EmptyState title="No Wi-Fi networks yet." compact>
          Open an access point in a design and use the Wi-Fi section of its panel to add one. It is listed here, with the other access points that broadcast it.
        </EmptyState>
      ) : (
        groups.map((g) => (
          <section key={g.vlan ?? 'none'} className="wifi-tab__group" aria-label={groupWords(g.vlan, vlanNames)} data-testid="wifi-tab-group">
            <h3 className="ipplan__group-name">
              {groupWords(g.vlan, vlanNames)} <span className="org-sub">{g.rows.length === 1 ? '1 network' : `${g.rows.length} networks`}</span>
            </h3>
            <ul className="wifi-tab__list">
              {g.rows.map((r) => (
                <Row key={`${r.design}:${r.element}`} row={r} />
              ))}
            </ul>
          </section>
        ))
      )}
      <p className="org-sub">{coverageSentence(load.value)}</p>
      {load.value.truncated ? <p className="org-sub">There are more networks than are listed here.</p> : null}
    </div>
  );
}

export function WifiTab({ organisationId }: { organisationId: string }) {
  const [load, setLoad] = useState<WifiLoad>({ status: 'loading' });
  const [vlanNames, setVlanNames] = useState<ReadonlyMap<number, string>>();
  useEffect(() => {
    let current = true;
    setLoad({ status: 'loading' });
    fetchWifi(organisationId).then(
      (value) => current && setLoad({ status: 'ready', value }),
      (e: unknown) => current && setLoad({ status: 'error', message: describeError(e) }),
    );
    void fetchPlanVlanNames(organisationId).then((names) => current && setVlanNames(names));
    return () => {
      current = false;
    };
  }, [organisationId]);
  return <WifiTabView load={load} vlanNames={vlanNames} />;
}
