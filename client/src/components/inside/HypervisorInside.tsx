// The Inside stop of a hypervisor (ADR-0103, card d57, mockup d57-3): the jacks at the edge, a
// bond as a box with its jacks, a VLAN-aware bridge as a small switch, and each guest as a card
// with a jack per virtual NIC. Drawn from the design, from `hypervisorLayout`; every line starts
// and ends on the boxes it joins. Virtual links have no sheath colour.

import type { JSX } from 'react';

import type { Document } from '../../document/model';
import type { ChassisView } from '../../document/view';
import { UNNAMED_HOSTNAME } from '../drawing/contract';
import { hypervisorLayout } from './hypervisor';
import './inside.css';

export interface HypervisorInsideProps {
  doc: Document;
  chassis: ChassisView;
  litPortLabel: string | null;
}

/** Cut to fit a box at the stop's small size; the whole text is in the title. */
function fit(s: string, chars: number): string {
  return s.length > chars ? `${s.slice(0, chars - 1)}…` : s;
}

const SWITCH_PORT = 7;

export function HypervisorInside({ doc, chassis, litPortLabel }: HypervisorInsideProps): JSX.Element {
  const l = hypervisorLayout(doc, chassis.deviceId, chassis.ports);
  const name = chassis.hostname.trim() !== '' ? chassis.hostname : UNNAMED_HOSTNAME;
  return (
    <div className="inside-stop" data-testid="hypervisor-inside">
      <div className="inside-stop__header">
        <span className="inside-stop__hostname">{name}</span>
        <span className="inside-stop__config-says">
          · {l.guests.length} guest{l.guests.length === 1 ? '' : 's'}, {l.bridges.length} bridge{l.bridges.length === 1 ? '' : 's'}
        </span>
      </div>
      <div className="inside-stop__body">
        <svg className="hv" width={l.width} height={l.height} viewBox={`0 0 ${l.width} ${l.height}`} role="img" aria-label={`Inside ${name}: its bridges and guests`}>
          <rect className="hv__strip" x={0} y={l.jacks[0]?.y ?? 0} width={28} height={Math.max(0, l.jacks.length * 26)} />
          {l.jacks.map((j) => (
            <g key={j.id} className={j.label === litPortLabel ? 'hv__jack hv__jack--lit' : 'hv__jack'}>
              <rect x={j.x + 4} y={j.y + 4} width={j.w - 8} height={j.h - 8} />
              <text x={j.x + j.w / 2} y={j.y + j.h / 2 + 4} textAnchor="middle">
                {fit(j.label, 3)}
              </text>
            </g>
          ))}
          {l.lines.map((line) => (
            <path key={line.id} className="hv__link" d={line.d} />
          ))}
          {l.ports.map((p) => (
            <g key={p.id} className="hv__box">
              <title>{`${p.name}: ${p.words}`}</title>
              <rect x={p.x} y={p.y} width={p.w} height={p.h} />
              <text className="hv__name" x={p.x + 8} y={p.y + 18}>
                {fit(p.name, 16)}
              </text>
              <text className="hv__sub" x={p.x + 8} y={p.y + 35}>
                {fit(p.words, 20)}
              </text>
            </g>
          ))}
          {l.bridges.map((b) => (
            <g key={b.id} className="hv__box">
              <title>{`${b.name}: ${b.vlanAware ? 'VLAN-aware bridge' : 'bridge'}`}</title>
              <rect x={b.x} y={b.y} width={b.w} height={b.h} />
              <text className="hv__name" x={b.x + 8} y={b.y + 18}>
                {fit(b.name, 18)}
              </text>
              <text className="hv__sub" x={b.x + 8} y={b.y + 34}>
                {b.vlanAware ? 'VLAN-aware bridge' : 'bridge'}
              </text>
              {b.vlanAware
                ? Array.from({ length: Math.min(8, Math.max(1, b.plugged)) }, (_, i) => (
                    <rect key={i} className="hv__switch-port" x={b.x + 8 + i * (SWITCH_PORT + 3)} y={b.y + b.h - SWITCH_PORT - 9} width={SWITCH_PORT} height={SWITCH_PORT} />
                  ))
                : null}
            </g>
          ))}
          {l.guests.map((g) => (
            <g key={g.id} className={g.quiet ? 'hv__box hv__guest hv__guest--quiet' : 'hv__box hv__guest'} data-testid="hv-guest">
              <title>{`${g.name} · ${g.sub}`}</title>
              <rect x={g.x} y={g.y} width={g.w} height={g.h} />
              <text x={g.x + 10} y={g.y + 17}>
                <tspan className="hv__name">{fit(g.name, 18)}</tspan>
                <tspan className="hv__sub" dx={6}>
                  {g.sub}
                </tspan>
              </text>
              {g.nics.map((n) => (
                <g key={n.id}>
                  {n.jack ? <rect className="hv__vnic" x={n.jack.x} y={n.jack.y} width={n.jack.w} height={n.jack.h} /> : null}
                  <text className="hv__nic" x={g.x + 10} y={n.y + 4}>
                    {fit(n.text, 30)}
                  </text>
                </g>
              ))}
            </g>
          ))}
        </svg>
      </div>
      <p className="hv__note">Guests live inside their host. A guest&apos;s virtual NIC plugs into a bridge; these links are virtual, so they carry no sheath colour.</p>
    </div>
  );
}
