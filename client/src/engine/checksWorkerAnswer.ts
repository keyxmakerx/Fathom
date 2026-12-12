// What Checks' worker (`checksWorker.ts`) does with one request, apart from the message plumbing, so a test can
// drive it with the real module: take the load (whole, or the delta with the live counts it must then answer),
// then run `OP_CHECKS`. The same steps as `Mirror.sync` and `Mirror.checks`, split across the message.
import { writePlain } from '../document/plain';
import { type Engine, EngineTrap } from './engine';
import { deltaTook } from './mirror';
import type { ChecksReply, ChecksRequest } from './checksWorkerClient';

export function answerChecks(engine: Engine, req: ChecksRequest): ChecksReply {
  try {
    const t0 = performance.now();
    if (req.load.kind === 'full') {
      engine.loadPlain(writePlain(req.load.doc));
    } else if (req.load.kind === 'delta') {
      let counts: { nodes: number; edges: number } | null = null;
      try {
        counts = engine.syncDelta(req.load.bytes);
      } catch (e) {
        if (e instanceof EngineTrap) throw e;
      }
      if (!deltaTook(req.load, counts)) return { id: req.id, outcome: 'resync' };
    }
    const loadMs = performance.now() - t0;
    return { id: req.id, outcome: 'checked', result: engine.checks(), loadMs };
  } catch (err) {
    const trapped = err instanceof EngineTrap || engine.trapped;
    return { id: req.id, outcome: 'failed', trapped, message: err instanceof Error ? err.message : String(err) };
  }
}
