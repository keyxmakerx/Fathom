// The maintenance's firmware window, shown on the plan while it is under way (migration 0307). Start opens it and
// Done closes it; this line says which it is now, and lets a person close it early or open it again.
import { useCallback, useEffect, useRef, useState } from 'react';

import { newestAsk } from '../firmware/linkSources';
import type { PlansController } from './usePlansController';

/** "14:00", or "Tue 14:00" when it is not today: the time a window closes, in the person's own clock. */
export function closesWords(unix: number, now: Date = new Date()): string {
  const at = new Date(unix * 1000);
  const time = at.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' });
  const sameDay = at.toDateString() === now.toDateString();
  return sameDay ? time : `${at.toLocaleDateString([], { weekday: 'short' })} ${time}`;
}

export function FirmwareWindowLine({ controller }: { controller: PlansController }) {
  const calls = controller.firmwareWindow;
  const planId = controller.plan?.id ?? null;
  const [closesAt, setClosesAt] = useState<number | null | 'unknown' | undefined>(undefined);
  // Only the newest question, for the plan still shown, may answer: a slow reply for an earlier plan or an
  // earlier ask is dropped (audit of #546, finding B).
  const asks = useRef(newestAsk());
  const shown = useRef(planId);
  shown.current = planId;
  const refresh = useCallback(() => {
    if (calls == null || planId == null) return;
    const mine = asks.current.ask(planId);
    void calls.closesAt(planId).then((at) => {
      if (mine.accept(shown.current)) setClosesAt(at);
    });
  }, [calls, planId]);
  const tick = controller.firmwareWindowTick;
  // Asked again whenever Start, Done or call-off has changed the window.
  useEffect(refresh, [refresh, tick]);
  if (calls == null || planId == null || closesAt === undefined) return null;
  const unknown = closesAt === 'unknown';
  const open = closesAt !== null && !unknown;
  // Shown while the maintenance is under way, and whenever a window is (or may be) open, whatever the
  // stage: a Done refused for lack of `firmware`, or an undone Start, leaves one open that nobody
  // would otherwise see after a reload (audit of #532, finding 2).
  if (controller.plan?.stage !== 'doing' && !open && !unknown && controller.firmwareWindowNote == null) return null;
  return (
    <p className={`plans-fwwin${open ? ' plans-fwwin--open' : ''}`} data-testid="plans-firmware-window" data-open={open ? 'yes' : 'no'}>
      <span className="plans-fwwin__text">{unknown ? "Couldn't read the firmware window. It may still be open." : open ? `Firmware window open, closes ${closesWords(closesAt)}` : 'No firmware window open. A firmware link can only be given while one is.'}</span>
      {controller.canEdit && (
        <button
          type="button"
          className="plans-link"
          title={open || unknown ? 'Closing voids every link not yet used. A download already under way finishes.' : undefined}
          onClick={() =>
            void (open || unknown ? calls.close(planId) : calls.open(planId)).then((note) => {
              controller.setFirmwareWindowNote(planId, note);
              refresh();
            })
          }
        >
          {open || unknown ? 'Close it now' : 'Open for 24 hours'}
        </button>
      )}
      {controller.firmwareWindowNote != null && (
        <span className="plans-fwwin__note" role="status" data-testid="plans-firmware-window-note">
          {controller.firmwareWindowNote}
        </span>
      )}
    </p>
  );
}
