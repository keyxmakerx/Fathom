// The page's side of Checks' own worker (`checksWorker.ts`, #72). `checksInWorker()` gives the one shared
// client, or null where a worker cannot run (no `Worker`, as under vitest; a policy that refuses one, as the
// single-file artefact's `worker-src 'none'`): the caller then runs Checks on the page's engine as before.
//
// One request at a time, in order. The client remembers which document the worker's module holds, so an edit
// sends only the batches it has not seen (`planSync`, the same plan `Mirror.sync` follows); the first run, a
// different design, or a module that refuses the delta sends the document whole.
import type { Document } from '../document/model';
import type { ChecksResult } from './engine';
import { continues, planSync, type SyncKind } from './mirror';

export type ChecksRequest = {
  id: number;
  load: { kind: 'none' } | { kind: 'delta'; bytes: Uint8Array; nodes: number; edges: number } | { kind: 'full'; doc: Document };
};

export type ChecksReply =
  | { id: number; outcome: 'checked'; result: ChecksResult; loadMs: number }
  | { id: number; outcome: 'resync' }
  | { id: number; outcome: 'failed'; trapped: boolean; message: string };

export interface WorkerRun {
  result: ChecksResult;
  /** What went to the worker: nothing new, the batches it had not seen, or the whole design. */
  kind: SyncKind;
  /** How long the worker's module took to take it, ms. */
  loadMs: number;
}

/** The worker could not start or stopped answering: run Checks on the page from now on. */
export class WorkerUnavailable extends Error {}

/** The worker's module failed the run (a trap, or the checks threw). The next run starts whole. */
export class WorkerRunFailed extends Error {}

/** What the client needs of a `Worker`; tests pass a fake. */
export interface WorkerLike {
  postMessage(message: ChecksRequest): void;
  addEventListener(type: 'message', listener: (e: MessageEvent<ChecksReply>) => void): void;
  addEventListener(type: 'error' | 'messageerror', listener: () => void): void;
  terminate(): void;
}

export class ChecksWorkerClient {
  private readonly worker: WorkerLike;
  /** The document the worker's module holds, as far as the page knows; null when unknown. */
  private held: Document | null = null;
  private nextId = 1;
  private waiting: { id: number; resolve: (r: ChecksReply) => void; reject: (e: Error) => void } | null = null;
  private queue: Promise<unknown> = Promise.resolve();
  /** The worker's last whole load, ms: of `held`'s design. */
  private wholeMs: number | null = null;
  broken = false;

  constructor(worker: WorkerLike) {
    this.worker = worker;
    worker.addEventListener('message', (e) => {
      const w = this.waiting;
      if (w != null && e.data.id === w.id) {
        this.waiting = null;
        w.resolve(e.data);
      }
    });
    const fail = () => {
      this.broken = true;
      this.held = null;
      const w = this.waiting;
      this.waiting = null;
      w?.reject(new WorkerUnavailable('the checks worker stopped'));
      worker.terminate();
    };
    worker.addEventListener('error', fail);
    worker.addEventListener('messageerror', fail);
  }

  /** Run the standing checks over `doc`. Rejects with `WorkerUnavailable` (fall back to the page) or
   * `WorkerRunFailed` (the engine failed; the caller says Checks is unavailable, as it does on the page). */
  run(doc: Document): Promise<WorkerRun> {
    const turn = this.queue.then(() => this.runNow(doc));
    this.queue = turn.catch(() => undefined);
    return turn;
  }

  private async runNow(doc: Document): Promise<WorkerRun> {
    const plan = planSync(this.held, doc);
    let reply = await this.ask(plan.kind === 'full' ? { kind: 'full', doc } : plan);
    let kind: SyncKind = plan.kind;
    if (reply.outcome === 'resync') {
      this.held = null;
      kind = 'full';
      reply = await this.ask({ kind: 'full', doc });
    }
    if (reply.outcome === 'checked') {
      this.held = doc;
      if (kind === 'full') this.wholeMs = reply.loadMs;
      return { result: reply.result, kind, loadMs: reply.loadMs };
    }
    this.held = null;
    throw new WorkerRunFailed(reply.outcome === 'failed' ? reply.message : 'the worker refused the design whole');
  }

  /** What loading `doc`'s design whole cost the worker's module, ms; null if it has not loaded that design. */
  wholeLoadMsFor(doc: Document): number | null {
    const held = this.held;
    return held != null && (held === doc || continues(held, doc)) ? this.wholeMs : null;
  }

  private ask(load: ChecksRequest['load']): Promise<ChecksReply> {
    if (this.broken) return Promise.reject(new WorkerUnavailable('the checks worker stopped'));
    const id = this.nextId++;
    return new Promise<ChecksReply>((resolve, reject) => {
      this.waiting = { id, resolve, reject };
      try {
        this.worker.postMessage({ id, load });
      } catch (e) {
        // The document would not copy (DataCloneError): nothing was sent, so the page runs this one.
        this.waiting = null;
        reject(new WorkerUnavailable(e instanceof Error ? e.message : String(e)));
      }
    });
  }
}

let shared: ChecksWorkerClient | null | undefined;

/** The one client for this page, started on first need; null where a worker cannot run, or once it has failed. */
export function checksInWorker(): ChecksWorkerClient | null {
  if (shared === undefined) {
    shared = null;
    if (typeof Worker === 'function') {
      try {
        shared = new ChecksWorkerClient(new Worker(new URL('./checksWorker.ts', import.meta.url), { type: 'module' }));
      } catch {
        // A policy or a browser that refuses the worker: Checks runs on the page.
      }
    }
  }
  return shared?.broken ? null : shared;
}

/** `wholeLoadMsFor` on the shared client, without starting one: the cost, measured off the page, of loading this
 * design whole on the page. Callers that would load it only to be ready (the gesture guard, a select's warm-up)
 * skip that when it is dear; whatever truly needs the design here still loads it. */
export function wholeLoadMsFor(doc: Document): number | null {
  return shared?.wholeLoadMsFor(doc) ?? null;
}
