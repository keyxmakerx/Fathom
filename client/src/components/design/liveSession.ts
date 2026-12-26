// A design open for live co-editing (ADR-0063), without React: the live
// document, the stream, the queue of changes waiting to be sent, presence and
// the sentences the person is shown. `useDesignSession` wires it to the page.
//
// Modes. `connecting`: the stream has not answered yet; edits wait as pending
// changes. `live`: it has; edits are sent as changes. `legacy`: the very first
// open was refused, so the server has no live feed for this design and edits
// are whole-document saves exactly as before.

import { ApiRefusal } from '../../api/errors';
import {
  FRAME_AUTHOR,
  FRAME_CHANGE,
  FRAME_PRESENCE,
  FRAME_RELOAD,
  FRAME_RESYNC,
  isRefusal,
  parseAuthor,
  parsePresence,
  presenceInView,
  serverAnswered,
  type FeedEvents,
  type FeedStatus,
  type LiveFrame,
  type Person,
  type PresenceBody,
} from '../../api/live';
import { ChangeError, readChange, type Change } from '../../document/change';
import {
  applyRefusal,
  applyReload,
  applyRemote,
  documentWith,
  droppedSentence,
  keepLabel,
  localEdit,
  mergedSentence,
  openLive,
  overwriteLines,
  overwriteParts,
  overwriteStands,
  panelLabel,
  putMineBack,
  replacePending,
  yoursLine,
  type LiveState,
  type Overwrite,
  type OverwritePart,
} from '../../document/liveDoc';
import type { Document } from '../../document/model';
import { leftWholeSentence, namedRefusals, refusedAgainSentence, resentSentence, restoreQuestion, splitRefused, tiedNames } from '../../document/refused';
import { PointerThrottle, pointerGapMs, type Point, type PointerInfo } from '../collab/pointers';

export type LiveMode = 'connecting' | 'live' | 'legacy';

export interface LiveView {
  doc: Document;
  mode: LiveMode;
  /** The stream is up. */
  connected: boolean;
  /** The stream dropped and is being reopened. */
  reconnecting: boolean;
  /** Reconnecting has gone on for a while: what the last attempt ran into. */
  stuck: string | null;
  /** Changes made here the server has not yet confirmed. */
  pendingCount: number;
  /** A sentence about a change that was dropped or refused. */
  note: string | null;
  /** "<who> changed <field> on <device> just after you": one notice, a line and a Put mine back for each field. */
  overwrite: {
    lines: string[];
    /** The same lines in parts, so the device name can be kept whole. */
    parts: OverwritePart[];
    items: Array<{ id: string; yours: string; field: string }>;
    keep: string;
    /** The panel label and element of the first overwrite: where the notice belongs. */
    anchor: string;
    element: string;
  } | null;
  /** Said once when this person's change merged with someone else's. */
  merged: string | null;
  /** A restore the server would not take whole: what cannot come back, and "Restore the rest?". */
  ask?: string | null;
  /** This person, as the server names them. */
  self: Person | null;
  /** The others in this view, with what each has selected. */
  people: Person[];
}

/** What a change that was to be confirmed came to: nothing when the server has it, else why not. */
export type Outcome = { refused: string } | void;

/** What the server would not take of a change (ADR-0111 7.4). */
export interface RefusedReport {
  /** The items it named, and why. */
  items: readonly { node: string; why: string }[];
  /** Everything of the change that was left out, those and what went with them. `null`: all of it. */
  leftOut: readonly string[] | null;
}

const NO_FIT = 'That edit no longer fits what others just changed, so nothing was changed.';
const CLOSED_UNCONFIRMED = 'The design was closed before this was confirmed, so it may not have been saved.';

export interface FeedLike {
  start(): void;
  stop(): void;
  restart(): boolean;
}

export interface LiveDeps {
  /** The signed-in account, which wrote what is "mine". */
  me: string | undefined;
  canDraw: boolean;
  reopen(): Promise<{ doc: Document; version: number }>;
  post(change: Change, after: number): Promise<number>;
  postView(body: PresenceBody): Promise<void>;
  /** Tells the others where this person's pointer is (`null`: it left). Absent: pointers are not shared. */
  postPointer?(pointer: Point | null): Promise<void>;
  /** Everyone else's pointer on the canvas, whenever a presence frame brings news. */
  onPointers?(pointers: PointerInfo[]): void;
  /** A person the server named (presence or an author frame). */
  onPerson?(person: Person): void;
  makeFeed(since: () => number, events: FeedEvents, view: () => string): FeedLike;
  /** Legacy mode: save the whole document. `done` hears how the save that carries it went: `null`, or the error. */
  save(doc: Document, done?: (error: unknown) => void): void;
  onView(view: LiveView): void;
  now?: () => number;
}

const RETRY_MS = [1000, 2000, 4000, 8000, 15000];
/** How long reconnecting goes on before the page says what it keeps running into. */
const STUCK_MS = 20_000;
/** Failed sends of one change before the page says why (1 + 2 + 4 s of retries). */
const STUCK_RETRIES = 3;

function sendWhy(e: unknown): string {
  if (e instanceof ApiRefusal) return `Sending a change failed: the ${serverAnswered(e)}`;
  if (e instanceof TypeError) return 'Sending a change failed: the server could not be reached.';
  return 'Sending a change failed.';
}
const PRESENCE_GAP_MS = 500;
const MERGED_MS = 20_000;

/** The view this person is looking at. A rack is never a view of its own: the canvas holds them all. */
export function presenceViewOf(place: 'racks' | 'inventory'): string {
  return place === 'inventory' ? 'inventory' : 'canvas';
}

/** The same people, selecting the same things: a pointer moving is not news to the bar and the dots. */
function sameCrowd(a: readonly Person[], b: readonly Person[]): boolean {
  return a.length === b.length && a.every((p, i) => p.account === b[i]!.account && p.name === b[i]!.name && p.initials === b[i]!.initials && p.selected === b[i]!.selected);
}

export class LiveEditing {
  private readonly d: LiveDeps;
  private readonly pointer: PointerThrottle;
  private pointerShown = false;
  private pointerInFlight = false;
  private pointerQueued: { point: Point | null } | undefined;
  private readonly now: () => number;
  private readonly sittingStart: number;
  private state: LiveState;
  private mode: LiveMode = 'connecting';
  private connected = false;
  private down = false;
  private sendFailed = false;
  /** Since when the feed has failed without a frame getting through, and why. Only a frame clears it,
   * so a stream that opens but carries nothing (a buffering proxy) still counts as failing. */
  private trouble: { since: number; why: string } | null = null;
  private sendWhy: string | null = null;
  private note: string | null = null;
  private overwrites: Overwrite[] = [];
  private merged: string | null = null;
  private mergedTimer: ReturnType<typeof setTimeout> | undefined;
  private self: Person | null = null;
  private people: Person[] = [];
  private heard: { people: Person[]; ownerView: string | undefined } = { people: [], ownerView: undefined };
  private directory = new Map<string, Person>();
  private readonly sent = new Set<string>();
  /** Batches sent again with items left out: a second refusal drops them. */
  private readonly resent = new Set<string>();
  private readonly restores = new Set<string>();
  /** A refused restore waiting for the person: the rest of it, pending under `batch` and not sent. */
  private asking: { batch: string; words: string } | null = null;
  /** Batches left out, and why. */
  private readonly lost = new Map<string, string>();
  private waiters: Array<{ ids: readonly string[]; done: (outcome: Outcome) => void }> = [];
  private readonly watchers = new Map<string, (report: RefusedReport) => void>();
  private sending = false;
  private retries = 0;
  private retryTimer: ReturnType<typeof setTimeout> | undefined;
  private reloading = false;
  private disposed = false;
  private readonly feed: FeedLike;

  private view = '';
  private selected: string | null = null;
  private viewSent: string | null = null;
  private viewAt = 0;
  private viewTimer: ReturnType<typeof setTimeout> | undefined;

  constructor(deps: LiveDeps, doc: Document, version: number) {
    this.d = deps;
    this.now = deps.now ?? Date.now;
    this.sittingStart = this.now();
    this.pointer = new PointerThrottle({
      send: (p) => this.sendPointer(p),
      now: this.now,
      gap: () => pointerGapMs(this.people.length),
      setTimer: (run, ms) => setTimeout(run, ms),
      clearTimer: (h) => clearTimeout(h as ReturnType<typeof setTimeout>),
    });
    this.state = openLive(doc, version);
    this.feed = deps.makeFeed(
      () => this.state.version,
      {
        frame: (f) => this.onFrame(f),
        status: (s, why) => this.onStatus(s, why),
      },
      () => this.view,
    );
  }

  start(): void {
    this.feed.start();
    this.emit();
  }

  dispose(): void {
    this.disposed = true;
    this.waiters.splice(0).forEach((w) => w.done({ refused: CLOSED_UNCONFIRMED }));
    this.feed.stop();
    clearTimeout(this.retryTimer);
    clearTimeout(this.viewTimer);
    clearTimeout(this.mergedTimer);
    this.pointer.dispose();
  }

  get doc(): Document {
    return this.state.visible;
  }

  get pendingCount(): number {
    return this.state.pending.length;
  }

  get currentMode(): LiveMode {
    return this.mode;
  }

  private emit(): void {
    if (this.disposed) return;
    // A notice about a field goes for good once that field is written again, by this person or anyone else.
    if (this.overwrites.length > 0) this.overwrites = this.overwrites.filter((o) => overwriteStands(this.state.visible, o));
    if (this.asking !== null && !this.state.pending.some((p) => p.batch.id === this.asking!.batch)) this.asking = null;
    this.settle();
    this.d.onView({
      doc: this.state.visible,
      mode: this.mode,
      connected: this.connected,
      reconnecting: this.down || (this.sendFailed && this.state.pending.length > 0),
      stuck: this.stuck(),
      pendingCount: this.state.pending.length,
      note: this.note,
      overwrite: this.overwriteView(),
      merged: this.merged,
      ask: this.asking?.words ?? null,
      self: this.self,
      people: this.people,
    });
  }

  private stuck(): string | null {
    if (this.down && this.trouble !== null && this.now() - this.trouble.since >= STUCK_MS) return this.trouble.why;
    if (this.sendFailed && this.state.pending.length > 0 && this.retries >= STUCK_RETRIES) return this.sendWhy;
    return null;
  }

  private nameOf = (account: string): string => this.directory.get(account)?.name ?? 'Someone';

  private overwriteView(): LiveView['overwrite'] {
    if (this.overwrites.length === 0) return null;
    return {
      lines: overwriteLines(this.overwrites, this.nameOf),
      parts: overwriteParts(this.overwrites, this.nameOf),
      items: this.overwrites.map((o) => ({ id: `${o.element}\n${o.key}`, yours: yoursLine(o, this.nameOf), field: panelLabel(o.key) })),
      keep: keepLabel(this.overwrites, this.nameOf),
      anchor: panelLabel(this.overwrites[0].key),
      element: this.overwrites[0].element,
    };
  }

  // ---- what the person does -------------------------------------------

  /** A command produced `next`; show it and send it. `restore` when it puts a past version back, which is asked
   * about before it is sent with anything left out. Returns the batches to be sent, or `null` when nothing of it
   * was taken. */
  edit(next: Document, restore = false): readonly string[] | null {
    if (this.disposed) return null;
    if (this.mode === 'legacy') {
      this.state = { ...this.state, visible: next, confirmed: next };
      if (this.d.canDraw) this.d.save(next);
      this.emit();
      return [];
    }
    if (!this.d.canDraw) return null;
    let changes: Change[];
    try {
      ({ state: this.state, changes } = localEdit(this.state, next));
    } catch (e) {
      if (!(e instanceof ChangeError)) throw e;
      this.note = NO_FIT;
      this.emit();
      return null;
    }
    if (restore) for (const c of changes) this.restores.add(c.batch.id);
    this.emit();
    void this.pump();
    return changes.map((c) => c.batch.id);
  }

  /** As `edit`, and resolves once the server has the change, or with why it was left out. A change sent with
   * some items left out counts as had: the note says which, and `onRefused` is told before this resolves. */
  confirm(next: Document, onRefused?: (report: RefusedReport) => void): Promise<Outcome> {
    const ids = this.edit(next);
    if (onRefused !== undefined) for (const id of ids ?? []) this.watchers.set(id, onRefused);
    const waiting = ids !== null && ids.length > 0 ? ids : this.state.pending.map((p) => p.batch.id);
    if (ids === null || waiting.length === 0) return Promise.resolve({ refused: NO_FIT });
    return new Promise((done) => {
      this.waiters.push({ ids: waiting, done });
      this.settle();
    });
  }

  private settle(): void {
    if (this.waiters.length === 0) return;
    const pending = new Set(this.state.pending.map((p) => p.batch.id));
    this.waiters = this.waiters.filter((w) => {
      const why = w.ids.map((id) => this.lost.get(id)).find((x) => x !== undefined);
      if (why === undefined && w.ids.some((id) => pending.has(id))) return true;
      w.done(why === undefined ? undefined : { refused: why });
      return false;
    });
  }

  /** "Restore the rest" or "Cancel". */
  answerRestore(rest: boolean): void {
    const asked = this.asking;
    if (asked === null) return;
    this.asking = null;
    if (!rest) {
      const r = applyRefusal(this.state, asked.batch);
      this.state = r.state;
      const also = droppedSentence(r.dropped.slice(1));
      if (also !== '') this.note = also;
      this.lose(r.dropped, 'The restore was cancelled.');
    }
    this.emit();
    void this.pump();
  }

  /** Put mine back: a new ordinary change restoring the earlier value of one field. */
  putBack(id: string): void {
    const o = this.overwrites.find((x) => `${x.element}\n${x.key}` === id);
    if (!o) return;
    this.overwrites = this.overwrites.filter((x) => x !== o);
    if (!this.d.me) return this.emit();
    const next = putMineBack(this.state.visible, o, { actor: this.d.me, now: this.now() });
    if (next === undefined) {
      this.note = 'That part is gone now, so there was nothing to put back.';
      return this.emit();
    }
    this.edit(next);
  }

  /** Keep theirs: all the overwrites stand. */
  dismissOverwrite(): void {
    this.overwrites = [];
    this.emit();
  }

  dismissNote(): void {
    this.note = null;
    this.emit();
  }

  /** Retry now: the feed starts again and anything waiting to be sent goes out, instead of waiting out the back-off. */
  retryNow(): void {
    if (this.disposed) return;
    this.retries = 0;
    clearTimeout(this.retryTimer);
    if (!this.feed.restart()) void this.reopen();
    void this.pump();
  }

  /** Tells the person something in one sentence, in the same place as the rest. */
  tell(sentence: string): void {
    this.note = sentence;
    this.emit();
  }

  reload(): void {
    if (this.mode === 'legacy') return;
    void this.reopen();
  }

  // ---- presence -------------------------------------------------------

  /** The view this person is in ("canvas" or "inventory") and what they have selected. At most twice a second. */
  setPresence(view: string, selected: string | null): void {
    if (view !== this.view) this.pointer.forget();
    this.view = view;
    this.selected = selected;
    const people = presenceInView(this.heard.people, this.heard.ownerView, view);
    if (people !== this.people && (people.length > 0 || this.people.length > 0)) {
      this.people = people;
      this.emit();
    }
    this.schedulePresence();
  }

  /** The pointer over the canvas, in canvas coordinates; `null` once it has left or the tab is hidden. At most 8 a second. */
  setPointer(point: Point | null): void {
    if (point === null) this.pointer.leave();
    else this.pointer.move(point);
  }

  /** Sent only on the canvas, on a live stream, and while someone else is there to see it. */
  private sendPointer(point: Point | null): boolean {
    if (this.disposed || this.mode !== 'live' || !this.connected || this.view !== 'canvas' || this.d.postPointer === undefined) return false;
    if (point !== null && this.people.length === 0) return false;
    this.postPointerNow(point);
    return true;
  }

  /** One pointer post in flight at a time, so they cannot overtake each other; what came meanwhile is the latest only. */
  private postPointerNow(point: Point | null): void {
    if (this.pointerInFlight) {
      this.pointerQueued = { point };
      return;
    }
    this.pointerInFlight = true;
    this.d
      .postPointer?.(point)
      .catch((e: unknown) => {
        this.lostAccess(e);
      })
      .finally(() => {
        this.pointerInFlight = false;
        const next = this.pointerQueued;
        this.pointerQueued = undefined;
        if (next !== undefined && !this.disposed) this.postPointerNow(next.point);
      });
  }

  private firePointers(): void {
    if (this.d.onPointers === undefined) return;
    const list: PointerInfo[] = this.people
      .filter((p) => p.pointer !== undefined)
      .map((p) => ({ account: p.account, name: p.name, initials: p.initials, x: p.pointer!.x, y: p.pointer!.y }));
    if (list.length === 0 && !this.pointerShown) return;
    this.pointerShown = list.length > 0;
    this.d.onPointers(list);
  }

  private presenceKey(): string {
    return `${this.view}\n${this.selected ?? ''}`;
  }

  private schedulePresence(): void {
    if (this.mode !== 'live' || !this.connected || this.disposed) return;
    if (this.view === '' || this.presenceKey() === this.viewSent) return;
    clearTimeout(this.viewTimer);
    const wait = Math.max(0, this.viewAt + PRESENCE_GAP_MS - this.now());
    this.viewTimer = setTimeout(() => {
      const key = this.presenceKey();
      if (key === this.viewSent || !this.connected) return;
      const body = { view: this.view, selected: this.selected };
      this.viewSent = key;
      this.viewAt = this.now();
      this.d.postView(body).catch((e: unknown) => {
        if (this.lostAccess(e)) return;
        if (this.viewSent === key) this.viewSent = null;
      });
    }, wait);
  }

  // ---- the stream -----------------------------------------------------

  private onStatus(status: FeedStatus, why?: string): void {
    if (this.disposed) return;
    if (status === 'down') this.trouble = { since: this.trouble?.since ?? this.now(), why: why ?? 'The live connection was cut.' };
    else if (status === 'unavailable') this.trouble = null;
    if (status === 'up') {
      this.connected = true;
      this.down = false;
      this.mode = this.mode === 'legacy' ? 'legacy' : 'live';
      this.viewSent = null;
      this.pointer.forget();
      this.schedulePresence();
      void this.pump();
    } else if (status === 'down') {
      this.connected = false;
      this.down = true;
      this.people = [];
      this.heard = { people: [], ownerView: undefined };
      this.firePointers();
    } else if (status === 'unavailable') {
      this.connected = false;
      this.down = false;
      if (this.mode === 'connecting') {
        this.mode = 'legacy';
        const waiting = this.state.pending.length > 0;
        this.state = { ...this.state, confirmed: this.state.visible, pending: [] };
        if (waiting && this.d.canDraw) {
          // Whoever waits for these now waits for the whole save.
          const waiters = this.waiters.splice(0);
          this.d.save(this.state.visible, (error) => {
            const outcome: Outcome = error == null ? undefined : { refused: error instanceof Error ? error.message : 'The server refused that save.' };
            waiters.forEach((w) => w.done(outcome));
          });
        }
      }
    }
    this.emit();
  }

  private onFrame(frame: LiveFrame): void {
    if (this.disposed || this.mode === 'legacy') return;
    this.trouble = null;
    if (frame.type === FRAME_PRESENCE) {
      const heard = parsePresence(frame.bytes);
      this.heard = { people: heard.others, ownerView: frame.view };
      let selfNews = false;
      if (heard.self) {
        selfNews = this.self?.account !== heard.self.account || this.self.name !== heard.self.name || this.self.initials !== heard.self.initials;
        this.self = heard.self;
        this.directory.set(heard.self.account, heard.self);
        this.d.onPerson?.(heard.self);
      }
      for (const p of heard.others) {
        this.directory.set(p.account, p);
        this.d.onPerson?.(p);
      }
      const before = this.people;
      this.people = presenceInView(this.heard.people, this.heard.ownerView, this.view);
      this.firePointers();
      // A pointer moving is no news to the dots: only who is here, or what they hold, re-renders the page.
      if (selfNews || !sameCrowd(before, this.people)) this.emit();
    } else if (frame.type === FRAME_AUTHOR) {
      const person = parseAuthor(frame.bytes);
      if (person) {
        this.directory.set(person.account, person);
        this.d.onPerson?.(person);
      }
    } else if (frame.type === FRAME_CHANGE) {
      this.onChange(frame);
    } else if (frame.type === FRAME_RELOAD) {
      void this.reopen();
    } else if (frame.type === FRAME_RESYNC) {
      // Reopening the same `since` would be told to resync again: take the design as it is now.
      void this.reopen().then((ok) => {
        if (ok) this.feed.restart();
      });
    }
  }

  private onChange(frame: LiveFrame): void {
    if (this.reloading) return; // the next frame finds the gap and starts again
    try {
      const change = readChange(frame.bytes);
      const r = applyRemote(this.state, change, frame.version, {
        me: this.d.me ?? '',
        sittingStart: this.sittingStart,
        now: this.now(),
      });
      if (r.gap) {
        if (!this.feed.restart()) void this.reopen();
        return;
      }
      this.state = r.state;
      if (r.dropped.length > 0) {
        this.note = droppedSentence(r.dropped);
        this.lose(r.dropped, this.note);
      }
      for (const o of r.overwrites) {
        this.overwrites = [...this.overwrites.filter((x) => x.element !== o.element || x.key !== o.key), o];
      }
      if (r.merged) {
        this.merged = mergedSentence(r.merged.keys);
        clearTimeout(this.mergedTimer);
        this.mergedTimer = setTimeout(() => {
          this.merged = null;
          this.emit();
        }, MERGED_MS);
      }
      this.emit();
      if (r.echoed) void this.pump();
    } catch (e) {
      if (!(e instanceof ChangeError)) throw e;
      void this.reopen();
    }
  }

  /** This tab's own requests were refused for want of access: stop listening. */
  private lostAccess(e: unknown): boolean {
    if (!(e instanceof ApiRefusal) || (e.status !== 401 && e.status !== 403)) return false;
    this.feed.stop();
    this.connected = false;
    this.down = false;
    this.people = [];
    this.note = 'You no longer have access to this design here, so live updates have stopped.';
    this.emit();
    return true;
  }

  private async reopen(): Promise<boolean> {
    if (this.reloading) return false;
    this.reloading = true;
    try {
      const { doc, version } = await this.d.reopen();
      if (this.disposed) return false;
      const r = applyReload(this.state, doc, version);
      this.state = r.state;
      this.sent.clear();
      if (r.dropped.length > 0) {
        this.note = droppedSentence(r.dropped);
        this.lose(r.dropped, this.note);
      }
      this.emit();
      void this.pump();
      return true;
    } catch (e) {
      if (this.lostAccess(e)) return false;
      this.note = 'Could not reopen the design just now. Your changes are kept.';
      this.emit();
      return false;
    } finally {
      this.reloading = false;
    }
  }

  // ---- sending --------------------------------------------------------

  private lose(changes: readonly Change[], why: string): void {
    for (const c of changes) {
      this.lost.set(c.batch.id, why);
      this.sent.delete(c.batch.id);
    }
  }

  /** The server refused `change`. Where it names items and the change only adds, the rest is sent again, once
   * (ADR-0111 7.4); a restore is asked about first. Anything else is left out whole. */
  private refused(change: Change, e: unknown): void {
    const id = change.batch.id;
    const items = e instanceof ApiRefusal ? e.refused : null;
    let why = e instanceof ApiRefusal ? e.message : 'The server refused that change.';
    const doc = items === null ? undefined : documentWith(this.state, id);
    if (items !== null && doc !== undefined) {
      const named = namedRefusals(doc, items);
      if (this.resent.has(id)) {
        why = refusedAgainSentence(leftWholeSentence(named, false));
      } else {
        const split = splitRefused(doc, change, items.map((i) => i.node));
        const asks = this.restores.has(id);
        const rest = asks || split.addsOnly ? split.rest : null;
        why = leftWholeSentence(named, !asks && !split.addsOnly);
        if (rest !== null) {
          const r = replacePending(this.state, rest);
          // The rest may not stand without what was left out: then the whole change goes, below.
          if (!r.dropped.some((c) => c.batch.id === id)) {
            this.resent.add(id);
            this.state = r.state;
            const also = droppedSentence(r.dropped);
            this.lose(r.dropped, also);
            this.watchers.get(id)?.({ items, leftOut: split.leftOut });
            if (asks) this.asking = { batch: id, words: restoreQuestion(named) };
            const said = asks ? also : [resentSentence(named, tiedNames(doc, split, items)), also].filter(Boolean).join(' ');
            if (said !== '') this.note = said;
            return;
          }
        }
      }
    } else if (this.resent.has(id)) {
      why = refusedAgainSentence(why);
    }
    this.watchers.get(id)?.({ items: items ?? [], leftOut: null });
    const r = applyRefusal(this.state, id);
    this.state = r.state;
    this.note = [why, droppedSentence(r.dropped.slice(1))].filter(Boolean).join(' ');
    this.lose(r.dropped, this.note);
  }

  private async pump(): Promise<void> {
    if (this.sending || !this.d.canDraw || !this.connected || this.mode !== 'live' || this.disposed) return;
    this.sending = true;
    try {
      for (;;) {
        const next = this.state.pending.find((p) => !this.sent.has(p.batch.id));
        // A restore being asked about is not sent, nor anything made after it.
        if (!next || !this.connected || this.disposed || next.batch.id === this.asking?.batch) break;
        try {
          await this.d.post(next, this.state.version);
          this.sent.add(next.batch.id);
          this.retries = 0;
          if (this.sendFailed) {
            this.sendFailed = false;
            this.emit();
          }
        } catch (e) {
          if (isRefusal(e) && !(e instanceof ApiRefusal && e.status === 403)) {
            this.refused(next, e);
            this.emit();
            continue;
          }
          if (this.lostAccess(e)) break;
          this.sendFailed = true;
          this.sendWhy = sendWhy(e);
          this.emit();
          this.retryLater();
          break;
        }
      }
    } finally {
      this.sending = false;
    }
  }

  private retryLater(): void {
    clearTimeout(this.retryTimer);
    const wait = RETRY_MS[Math.min(this.retries, RETRY_MS.length - 1)];
    this.retries += 1;
    this.retryTimer = setTimeout(() => void this.pump(), wait);
  }
}
