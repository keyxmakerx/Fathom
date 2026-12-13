// Checks' own worker (#72), driven through a stand-in `Worker` that copies every message the way a real one
// does (`structuredClone`) and answers with the REAL module (`bash scripts/build-wasm.sh` first). The oracle is
// the page's own path: a `Mirror` loaded with the same document, asked for its checks.
import { existsSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

import { beforeAll, describe, expect, it } from 'vitest';

import { Engine } from './engine';
import { Mirror } from './mirror';
import { answerChecks } from './checksWorkerAnswer';
import { ChecksWorkerClient, WorkerRunFailed, WorkerUnavailable, type ChecksReply, type ChecksRequest, type WorkerLike } from './checksWorkerClient';
import { EDITS, buildDesign } from './syncDesign';
import { fileLoader } from './wasm';
import type { Document } from '../document/model';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const WASM_PATH = path.resolve(__dirname, '../../public/engine/fathom_wasm.wasm');
if (!existsSync(WASM_PATH)) {
  throw new Error(`client/src/engine/checksWorkerClient.test.ts: ${WASM_PATH} does not exist. Run \`bash scripts/build-wasm.sh\` first.`);
}

let boot: () => Promise<Engine>;
beforeAll(() => {
  boot = () => Engine.init(fileLoader(WASM_PATH));
});

/** A stand-in for `new Worker(...)`: the worker's own engine, messages copied both ways, answers a turn later. */
class FakeWorker implements WorkerLike {
  engine: Engine;
  sent: ChecksRequest['load']['kind'][] = [];
  private onMessage: ((e: MessageEvent<ChecksReply>) => void)[] = [];
  private onError: (() => void)[] = [];
  silent = false;
  terminated = false;
  constructor(engine: Engine) {
    this.engine = engine;
  }
  postMessage(message: ChecksRequest): void {
    const req = structuredClone(message);
    this.sent.push(req.load.kind);
    if (this.silent) return;
    setTimeout(() => {
      const reply = structuredClone(answerChecks(this.engine, req));
      for (const f of this.onMessage) f({ data: reply } as MessageEvent<ChecksReply>);
    }, 0);
  }
  addEventListener(type: 'message' | 'error' | 'messageerror', listener: (e: MessageEvent<ChecksReply>) => void): void {
    if (type === 'message') this.onMessage.push(listener);
    else this.onError.push(listener as () => void);
  }
  terminate(): void {
    this.terminated = true;
  }
  fail(): void {
    for (const f of this.onError) f();
  }
}

async function onPage(doc: Document) {
  const mirror = new Mirror(await boot());
  mirror.sync(doc);
  return mirror.checks();
}

const edit = (name: string, d: ReturnType<typeof buildDesign>): Document => {
  EDITS.find((e) => e.name === name)!.apply(d, 0);
  return d.doc;
};

describe("Checks' own worker", () => {
  it('sends the design whole first, then nothing, then only the new batches, and finds what the page finds', async () => {
    const worker = new FakeWorker(await boot());
    const client = new ChecksWorkerClient(worker);
    const d = buildDesign(3);

    const first = await client.run(d.doc);
    expect(first.kind).toBe('full');
    expect(first.result).toEqual(await onPage(d.doc));

    expect((await client.run(d.doc)).kind).toBe('none');

    const next = edit('set a field', d);
    const third = await client.run(next);
    expect(third.kind).toBe('delta');
    expect(third.result).toEqual(await onPage(next));
    expect(worker.sent).toEqual(['full', 'none', 'delta']);
  });

  it('runs one request at a time, in the order asked', async () => {
    const worker = new FakeWorker(await boot());
    const client = new ChecksWorkerClient(worker);
    const d = buildDesign(2);
    const a = d.doc;
    const b = edit('move a box', d);
    const [ra, rb] = await Promise.all([client.run(a), client.run(b)]);
    expect([ra.kind, rb.kind]).toEqual(['full', 'delta']);
    expect(rb.result).toEqual(await onPage(b));
  });

  it('a module that does not hold what the page thinks it does gets the design whole', async () => {
    const worker = new FakeWorker(await boot());
    const client = new ChecksWorkerClient(worker);
    const d = buildDesign(3);
    await client.run(d.doc);
    // The worker's module is replaced behind the page's back: it holds nothing, so it refuses the delta.
    worker.engine = await boot();
    const next = edit('tag a box', d);
    const r = await client.run(next);
    expect(r.kind).toBe('full');
    expect(worker.sent).toEqual(['full', 'delta', 'full']);
    expect(r.result).toEqual(await onPage(next));
  });

  it('a failed run is said, and the next run starts whole', async () => {
    const worker = new FakeWorker(await boot());
    const client = new ChecksWorkerClient(worker);
    const d = buildDesign(2);
    await client.run(d.doc);
    const real = worker.engine;
    worker.engine = new Proxy(real, {
      get(target, key, recv) {
        if (key === 'checks') return () => { throw new Error('boom'); };
        return Reflect.get(target, key, recv) as unknown;
      },
    });
    const next = edit('set a field', d);
    await expect(client.run(next)).rejects.toBeInstanceOf(WorkerRunFailed);
    worker.engine = real;
    const after = await client.run(next);
    expect(after.kind).toBe('full');
    expect(after.result).toEqual(await onPage(next));
  });

  it('a worker that stops (it would not load, or a policy refused it) hands the run back to the page', async () => {
    const worker = new FakeWorker(await boot());
    worker.silent = true;
    const client = new ChecksWorkerClient(worker);
    const pending = client.run(buildDesign(1).doc);
    worker.fail();
    await expect(pending).rejects.toBeInstanceOf(WorkerUnavailable);
    expect(client.broken).toBe(true);
    expect(worker.terminated).toBe(true);
    await expect(client.run(buildDesign(1).doc)).rejects.toBeInstanceOf(WorkerUnavailable);
  });
});
