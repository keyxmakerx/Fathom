import { describe, expect, it } from 'vitest';

import { ApiRefusal } from '../../api/errors';
import { PurchaseConflict } from '../../api/purchases';
import { sendSlip, type Made } from './slipSend';

/** The server's rule for a receive id (decision 8.1): the same id and contents answer the same
 * slip, and the same id with other contents is refused. */
function server() {
  const slips = new Map<string, { contents: string; made: Made }>();
  const asked: string[] = [];
  let lose = 0;
  return {
    slips,
    asked,
    loseNext: () => (lose += 1),
    send: async (body: { receiveId: string; count: number }): Promise<Made> => {
      asked.push(body.receiveId);
      const contents = JSON.stringify(body);
      const held = slips.get(body.receiveId);
      if (held && held.contents !== contents) throw new ApiRefusal(409, 'that receive id was already used for something else', null);
      const made = held?.made ?? { purchase: 'P1', slip: `S${slips.size + 1}` };
      slips.set(body.receiveId, { contents, made });
      if (lose > 0) {
        lose -= 1;
        throw new TypeError('Failed to fetch');
      }
      return made;
    },
  };
}

const body = { receiveId: 'R1', count: 3 };

describe('sending a slip', () => {
  it('records it once when the answer is lost and it is sent again', async () => {
    const s = server();
    s.loseNext();
    const first = await sendSlip(body, [], s.send);
    expect(first.outcome).toEqual({ kind: 'unknown' });
    const again = await sendSlip(body, first.lost, s.send);
    expect(again.outcome).toEqual({ kind: 'recorded', earlier: false, purchase: 'P1', slip: 'S1' });
    expect(s.slips.size).toBe(1);
    expect(s.asked).toEqual(['R1', 'R1']);
  });

  it('finds the slip the first try made when the form was changed since', async () => {
    const s = server();
    s.loseNext();
    const first = await sendSlip(body, [], s.send);
    const changed = await sendSlip({ ...body, count: 4 }, first.lost, s.send);
    expect(changed.outcome).toEqual({ kind: 'recorded', earlier: true, purchase: 'P1', slip: 'S1' });
    expect(s.slips.size).toBe(1);
  });

  it('keeps nothing of a send the server refused', async () => {
    const refuse = async (): Promise<Made> => {
      throw new ApiRefusal(422, 'that shipped date is not in a form Purchases takes', null);
    };
    expect(await sendSlip(body, [], refuse)).toEqual({ outcome: { kind: 'refused', words: 'That shipped date is not in a form Purchases takes.' }, lost: [] });
  });

  it('treats a failed server as no answer', async () => {
    const failed = async (): Promise<Made> => {
      throw new ApiRefusal(502, 'refused', null);
    };
    expect((await sendSlip(body, [], failed)).outcome).toEqual({ kind: 'unknown' });
  });

  it('passes on the question, the clash and a moved purchase', async () => {
    const recorded = { slip: 'S', purchase: 'P', supplier: 'Example Supply', number: '77310', units: 1, byName: 'Ann', at: 0 };
    const throwing = (error: Error) => async (): Promise<Made> => {
      throw error;
    };
    expect((await sendSlip(body, [], throwing(new PurchaseConflict({ kind: 'question', slips: [recorded] }, 'q')))).outcome).toEqual({ kind: 'question', slips: [recorded] });
    expect((await sendSlip(body, [], throwing(new PurchaseConflict({ kind: 'slip', recorded }, 's')))).outcome).toEqual({ kind: 'clash', recorded });
    expect((await sendSlip(body, [], throwing(new ApiRefusal(409, 'changed since you opened it; it is now version 3', null)))).outcome).toEqual({ kind: 'moved' });
  });
});
