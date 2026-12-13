// Checks' standing run, in a worker of its own (#72). Loading a design the size of an estate into the module
// takes seconds (measured 2026-12-12: one 4.7 s task, `writePlain` about 1 s and `loadPlain` about 3 s, on the
// 1,992-device bench scene), and on the page that froze the canvas the first time Checks ran. Here it costs the
// page nothing but the copy of the document the message carries.
//
// This worker holds its own engine and runs one opcode family: load (whole or a delta) and `OP_CHECKS`. The
// redaction gate, pastes, traces and the gesture guard stay with the page's engine (`useDesignEngine`), which
// this file does not touch. What arrives here is a design the page already holds, past the gate.
//
// The steps are `Mirror.sync`'s (`planSync` decides them on the page, `checksWorkerClient.ts`), split across
// the message: the page sends the whole document or the delta bytes, and this side says whether the module
// took them.
import { Engine } from './engine';
import { answerChecks } from './checksWorkerAnswer';
import type { ChecksReply, ChecksRequest } from './checksWorkerClient';

interface Scope {
  onmessage: ((e: MessageEvent<ChecksRequest>) => void) | null;
  postMessage(message: ChecksReply): void;
}
const scope = self as unknown as Scope;

let booted: Promise<Engine> | null = null;

scope.onmessage = (e) => {
  const req = e.data;
  booted ??= Engine.init();
  booted.then(
    (engine) => {
      const reply = answerChecks(engine, req);
      // A trapped module is never reused: the next request boots another and loads the design whole.
      if (reply.outcome === 'failed' && reply.trapped) booted = null;
      scope.postMessage(reply);
    },
    (err: unknown) => {
      booted = null;
      scope.postMessage({ id: req.id, outcome: 'failed', trapped: false, message: String(err) });
    },
  );
};
