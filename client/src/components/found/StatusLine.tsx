// The monitor's status in the device panel, under the read line: "down, 4 min ago, from Zabbix". Nothing when the
// design reads no source or the monitor does not know this box. Never stored, never an alert.
import { useContext } from 'react';

import { dotWords } from './status';
import { StatusDotsContext } from './useFound';
import './found.css';

export function StatusLine({ chassisId, now }: { chassisId: string; now?: number }) {
  const dots = useContext(StatusDotsContext);
  const dot = dots?.get(chassisId);
  if (!dot) return null;
  const at = now ?? Date.now();
  const tone = dot.stale || dot.state === 'unknown' ? 'grey' : dot.state;
  return (
    <div className={`status-line${tone === 'down' ? ' status-line--down' : ''}`} data-testid="status-line" title={dot.error ?? undefined}>
      <span className="status-line__main">
        <span className={`status-line__dot status-line__dot--${tone}`} aria-hidden="true" />
        <span>
          {dotWords(dot, at)}
          {!dot.stale && dot.state === 'down' && dot.error !== null ? <span className="status-line__why">: {dot.error}</span> : null}
        </span>
      </span>
      {dot.notes?.map((n) => (
        <span key={n} className="status-line__note" data-testid="status-note">
          {n}
        </span>
      ))}
    </div>
  );
}
