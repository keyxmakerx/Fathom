// One send of a slip, and what its answer means (ADR-0111 decision 8). A slip keeps one receive id
// for as long as it is being typed, so a send whose answer was lost can be sent again and is
// recorded once. The server refuses that id with other contents: then the earlier send is the one
// recorded, and sending it again, word for word, answers which slip it made.

import { ApiRefusal } from '../../api/errors';
import { hasMoved, PurchaseConflict, type Recorded } from '../../api/purchases';
import { refusalWords } from './problems';

export interface Made {
  purchase: string;
  slip: string;
}

export type Outcome =
  | ({ kind: 'recorded'; /** An earlier send's, not this one's. */ earlier: boolean } & Made)
  | { kind: 'question'; slips: Recorded[] }
  | { kind: 'clash'; recorded: Recorded }
  | { kind: 'moved' }
  | { kind: 'unknown' }
  | { kind: 'refused'; words: string };

/** No answer says whether it was recorded: the connection failed, or the server did. */
export const answerLost = (error: unknown): boolean => !(error instanceof PurchaseConflict) && !(error instanceof ApiRefusal && error.status < 500);

export const idUsed = (error: unknown): boolean => error instanceof ApiRefusal && error.status === 409 && error.message.startsWith('that receive id was already used');

/** `lost` is every earlier send of this slip that had no answer; it comes back with this one
 * added when its answer is lost too. */
export async function sendSlip<B>(body: B, lost: readonly B[], send: (body: B) => Promise<Made>): Promise<{ outcome: Outcome; lost: B[] }> {
  const answer = (outcome: Outcome, keep: B[] = [...lost]) => ({ outcome, lost: keep });
  try {
    return answer({ kind: 'recorded', earlier: false, ...(await send(body)) });
  } catch (error) {
    if (answerLost(error)) return answer({ kind: 'unknown' }, [...lost, body]);
    if (idUsed(error)) {
      for (const before of lost) {
        try {
          return answer({ kind: 'recorded', earlier: true, ...(await send(before)) });
        } catch (again) {
          if (answerLost(again)) return answer({ kind: 'unknown' });
        }
      }
    }
    if (error instanceof PurchaseConflict) {
      const c = error.conflict;
      if (c.kind === 'question') return answer({ kind: 'question', slips: c.slips });
      if (c.kind === 'slip') return answer({ kind: 'clash', recorded: c.recorded });
    }
    if (hasMoved(error)) return answer({ kind: 'moved' });
    return answer({ kind: 'refused', words: refusalWords(error) });
  }
}
