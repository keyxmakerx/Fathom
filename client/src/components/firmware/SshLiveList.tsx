// The SCP/SFTP grants still live in this maintenance, for a Steward, each with an End button: the way to
// free a place under the cap of ten, or to stop access that should not go on (review finding 8). Never a
// password or a hash: Fathom holds neither.
import { useCallback, useContext, useEffect, useState } from 'react';

import type { SshLiveGrant } from '../../api/firmware';
import { closesWords } from '../plans/PlanFirmwareWindow';
import { FirmwareContext } from './context';

/** The button's words: a grant whose access is still ending is tried again; any other is ended now. */
export function endButtonWords(g: Pick<SshLiveGrant, 'ending'>, busy: boolean): string {
  if (busy) return g.ending ? 'Trying…' : 'Ending…';
  return g.ending ? 'Try again' : 'End now';
}

/** How often the list reads again while some access is still ending: the server retries it too, on its own. */
export const STILL_ENDING_REFRESH_MS = 15_000;

export function SshLiveList({ planId, refreshKey }: { planId: string; refreshKey: number }) {
  const api = useContext(FirmwareContext);
  const [rows, setRows] = useState<SshLiveGrant[] | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  const [ending, setEnding] = useState<string | null>(null);
  const load = useCallback(() => {
    if (!api) return () => {};
    let live = true;
    void api.sshLive(planId).then((got) => {
      if (!live) return;
      if ('refused' in got) setProblem(got.refused);
      else {
        setRows(got);
        setProblem(null);
      }
    });
    return () => {
      live = false;
    };
  }, [api, planId]);
  useEffect(() => load(), [load, refreshKey]);
  // Access still ending (after Done, say) is read again now and then, so it clears without anyone pressing anything.
  const anyEnding = (rows ?? []).some((g) => g.ending);
  useEffect(() => {
    if (!anyEnding) return;
    let stop = () => {};
    const timer = setInterval(() => {
      stop();
      stop = load();
    }, STILL_ENDING_REFRESH_MS);
    return () => {
      clearInterval(timer);
      stop();
    };
  }, [anyEnding, load]);
  if (!api || !api.isSteward || !api.ssh?.enabled) return null;
  if (rows === null && problem === null) return null;
  if (rows !== null && rows.length === 0 && problem === null) return null;
  return (
    <div data-testid="fw-ssh-live">
      <h3 className="plans-label">SCP / SFTP access in use · {rows?.length ?? 0}</h3>
      {problem ? (
        <p className="plans-note" role="alert">
          {problem}
        </p>
      ) : null}
      <ul className="fw-plan__devices">
        {(rows ?? []).map((g) => (
          <li key={g.grant} className="fw-ssh__row">
            <span className="fw-mono">{g.sftpUser}</span>
            <span className="fw-muted">
              {' '}
              from {g.allowedSources.join(', ')} until {closesWords(g.expiresAtUnix)}{' '}
            </span>
            {g.failed ? (
              <span className="fw-ssh__state fw-ssh__state--failed" role="status">
                Failed, not live: {g.failed}{' '}
              </span>
            ) : g.ending ? (
              <span className="fw-ssh__state" role="status">
                SCP access still ending{' '}
              </span>
            ) : null}
            <button
              type="button"
              className="btn"
              disabled={ending !== null}
              onClick={() => {
                setEnding(g.grant);
                void api.endSsh(g.grant).then((got) => {
                  setEnding(null);
                  if ('refused' in got) setProblem(got.refused);
                  else load();
                });
              }}
            >
              {endButtonWords(g, ending === g.grant)}
            </button>
          </li>
        ))}
      </ul>
    </div>
  );
}
