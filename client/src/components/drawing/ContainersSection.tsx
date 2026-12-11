// MOD-8: a host's Docker containers on the device panel, read-only: name, networks, published ports. Shown only for a
// device that has some; they arrive by pasting `docker ps` output or a compose file onto the canvas. (MOD-11 hangs
// public hostnames off each row.)

import { Fold } from './Fold';
import type { EditorActions } from './contract';

export function ContainersSection({ deviceId, actions }: { deviceId: string; actions: EditorActions }) {
  const rows = actions.containersOf?.(deviceId) ?? [];
  if (rows.length === 0) return null;
  return (
    <Fold title="Containers" summary={`${rows.length} ${rows.length === 1 ? 'container' : 'containers'}`} testId="containers-fold">
      <ul className="drawing-editor__containers" data-testid="containers-list">
        {rows.map((c) => (
          <li key={c.id}>
            <span className="drawing-editor__container-name">{c.name}</span>
            <span className="drawing-editor__container-meta">
              {c.networks.length === 0 ? 'no network' : c.networks.join(', ')}
              {' · '}
              {c.ports.length === 0 ? 'no published ports' : c.ports.join(', ')}
            </span>
          </li>
        ))}
      </ul>
    </Fold>
  );
}
