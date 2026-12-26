// Receive a slip, on a purchase or starting one (mockups inv-2 and inv-2p; ADR-0111 decisions 1.2,
// 1.3 and 8). Lines are taken as the receiver's type, whoever is looking, so there is no price on
// this page for anyone. What is typed is kept until the slip is recorded or thrown away, and the
// send goes on when the page is left.

import { useEffect, useState, type FormEvent } from 'react';

import {
  addFile,
  fetchPurchase,
  fetchSuppliers,
  mayEdit,
  recordSlip,
  startFromSlip,
  type Answered,
  type Purchase,
  type ReceiveBody,
  type ReceiverLine,
  type Recorded,
  type StartBody,
  type Supplier,
} from '../../api/purchases';
import { newUlid } from '../../document/ulid';
import { usePhone } from '../phone/usePhone';
import { BackButton } from '../ui/NavButtons';
import { ModelAsk, SerialBox } from './Boxes';
import { fitName } from './Files';
import { slipKey, type KeptSlip, type PurchasesMemory } from './memory';
import { PasteLines } from './PasteLines';
import { applyPlan } from './pasteLines';
import { isoDay, looksLikeMoney, purchaseName, supplierWords } from './model';
import { MoneyNote, recordedWords, refusalWords, Words } from './problems';
import {
  boxes,
  buildSlip,
  countLine,
  modelChoices,
  newItem,
  newSlipDraft,
  newTally,
  picked,
  receiveBody,
  receiveWords,
  serialState,
  startBody,
  whatHappens,
  type Item,
  type SlipDraft,
  type Tally,
} from './receiving';
import { ScanLine } from './ScanLine';
import { SlipPhoto } from './SlipPhoto';
import { answerLost, sendSlip, type Made, type Outcome } from './slipSend';
import './receiving.css';

const CONDITION_WORDS = { '': 'Not said', new: 'New', refurbished: 'Refurbished', used: 'Used' } as const;

export interface ReceivePageProps {
  organisation: string;
  /** `null` starts a purchase from the slip. */
  purchase: string | null;
  memory: PurchasesMemory;
  onBack: () => void;
  /** The slip is in: show it on its purchase. */
  onRecorded: (purchase: string, slip: string) => void;
  /** Look at a slip already recorded, keeping what is typed here. */
  onOpen: (purchase: string, slip: string) => void;
}

const fresh = (starting: boolean, name: string): KeptSlip => ({
  name,
  draft: newSlipDraft(newUlid(), isoDay(Date.now() / 1000), starting),
  shown: [],
  lost: [],
  pending: null,
  outcome: null,
  photo: '',
});

export function ReceivePage(props: ReceivePageProps) {
  const { organisation, purchase: id, onBack } = props;
  const [loaded, setLoaded] = useState<{ purchase: Answered<Purchase> | null; suppliers: Answered<Supplier[]> | null } | null>(null);
  const [failed, setFailed] = useState<string | null>(null);
  const [turn, setTurn] = useState(0);
  useEffect(() => {
    let cancelled = false;
    const load =
      id === null
        ? fetchSuppliers(organisation).then((suppliers) => ({ purchase: null, suppliers }))
        : fetchPurchase(organisation, id).then((purchase) => ({ purchase, suppliers: null }));
    load.then(
      (value) => !cancelled && (setLoaded(value), setFailed(null)),
      (e: unknown) => !cancelled && setFailed(refusalWords(e)),
    );
    return () => {
      cancelled = true;
    };
  }, [organisation, id, turn]);

  if (loaded === null) {
    return (
      <section className="org-page" data-testid="receive-page">
        <div>
          <BackButton to="Purchases" onClick={onBack} />
        </div>
        <Words text={failed} />
        {failed === null && <p className="home__muted">Loading…</p>}
      </section>
    );
  }
  const answer = loaded.purchase;
  return (
    <SlipForm
      {...props}
      // Only the receiver's part of a line is passed on.
      lines={answer?.body.lines ?? []}
      supplier={answer ? supplierWords(answer.body) : null}
      name={answer ? purchaseName(answer.body.poNumber) : ''}
      version={answer?.body.version ?? 0}
      edit={mayEdit((answer ?? loaded.suppliers)!.levels)}
      supplierNames={loaded.suppliers?.body.map((s) => s.name) ?? []}
      onReload={() => setTurn((n) => n + 1)}
    />
  );
}

interface SlipFormProps extends ReceivePageProps {
  lines: readonly ReceiverLine[];
  /** The purchase's supplier; `null` when the slip starts a purchase. */
  supplier: string | null;
  name: string;
  version: number;
  edit: boolean;
  supplierNames: string[];
  onReload: () => void;
}

export function SlipForm({ organisation, purchase, memory, onBack, onRecorded, onOpen, lines, supplier, name, version, edit, supplierNames, onReload }: SlipFormProps) {
  const starting = supplier === null;
  const key = slipKey(purchase);
  const phone = usePhone();
  const [, setDrawn] = useState(0);
  const redraw = () => setDrawn((n) => n + 1);
  const [first] = useState(() => {
    const held = memory.drafts.get(key) as KeptSlip | undefined;
    const kept = held ?? fresh(starting, name);
    if (!held) memory.drafts.set(key, kept);
    return kept;
  });
  const [attempted, setAttempted] = useState(false);
  const [reason, setReason] = useState('');
  const [scanning, setScanning] = useState<string | null>(null);
  const [pasting, setPasting] = useState(false);
  const kept = (memory.drafts.get(key) as KeptSlip | undefined) ?? first;
  const { draft, outcome } = kept;
  const busy = kept.pending !== null;
  // The first try was recorded and what is here has changed since: nothing more can be sent.
  const spent = outcome?.kind === 'recorded' && outcome.earlier;

  function keep(change: (k: KeptSlip) => KeptSlip) {
    const now = memory.drafts.get(key) as KeptSlip | undefined;
    if (!now) return;
    memory.drafts.set(key, change(now));
    redraw();
  }
  const setDraft = (change: (d: SlipDraft) => Partial<SlipDraft>) => keep((k) => ({ ...k, draft: { ...k.draft, ...change(k.draft) } }));
  /** A word that the server compares: a question or clash about the old one no longer stands. */
  const setCompared = (patch: Partial<SlipDraft>) =>
    keep((k) => ({ ...k, draft: { ...k.draft, ...patch }, outcome: k.outcome?.kind === 'question' || k.outcome?.kind === 'clash' ? null : k.outcome }));

  // A send that was on its way when this page was left is waited for here too.
  const pending = kept.pending;
  useEffect(() => {
    let cancelled = false;
    void pending?.then(() => {
      if (cancelled) return;
      redraw();
      // The purchase has moved under what is typed: its counts and version are read again.
      if ((memory.drafts.get(key) as KeptSlip | undefined)?.outcome?.kind === 'moved') onReload();
    });
    return () => {
      cancelled = true;
    };
  }, [pending, onReload, memory, key]);

  const done = outcome?.kind === 'recorded' && !outcome.earlier ? outcome : null;
  // `finish` does nothing once the draft is gone, so it may run again.
  useEffect(() => {
    if (done) finish(done);
  });

  function finish(made: Made & { earlier: boolean }) {
    const now = memory.drafts.get(key) as KeptSlip | undefined;
    if (!now) return;
    const number = now.draft.noNumber ? '' : now.draft.number.trim();
    const words = made.earlier
      ? 'This is the slip your first try recorded. What you changed after that try was not saved.'
      : `${number === '' ? 'The slip is recorded' : `Slip ${number} is recorded`}. What came waits on this purchase.`;
    memory.said = { purchase: made.purchase, words: [words, now.photo].filter(Boolean).join(' '), slip: made.slip };
    memory.drafts.delete(key);
    onRecorded(made.purchase, made.slip);
  }

  const built = buildSlip(draft, lines, starting);

  function send(also: { shown?: string[]; reason?: string } = {}) {
    const now = memory.drafts.get(key) as KeptSlip | undefined;
    if (!now || now.pending !== null) return;
    setAttempted(true);
    const slip = buildSlip(now.draft, lines, starting);
    if (slip.problems.length > 0) return;
    const shown = also.shown ?? now.shown;
    const extra = { shown, ...(also.reason === undefined ? {} : { reason: also.reason }) };
    const body: ReceiveBody | StartBody = starting ? startBody(now.draft, slip, extra) : receiveBody(now.draft, slip, version, extra);
    const { photo, priced } = now.draft;
    const post = async (sent: ReceiveBody | StartBody): Promise<Made> => {
      const answer = starting ? await startFromSlip(organisation, sent as StartBody) : await recordSlip(organisation, purchase!, sent as ReceiveBody);
      return { purchase: answer.body.purchase.id, slip: answer.body.slip };
    };
    const run = (async () => {
      const { outcome: got, lost } = await sendSlip(body, now.lost, post);
      let said = '';
      if (got.kind === 'recorded' && photo !== null && priced !== null) {
        try {
          await addFile(organisation, got.purchase, priced ? 'slip_priced' : 'slip', fitName(photo.name), new Uint8Array(await photo.arrayBuffer()));
          if (priced && !edit) said = 'The photo shows prices, so only people with Purchases access can open it.';
        } catch (error) {
          said = answerLost(error) ? 'The photo may not have been added: look under Slips and files.' : `The photo was not added. ${refusalWords(error)} Add it under Slips and files.`;
        }
      }
      const after = memory.drafts.get(key) as KeptSlip | undefined;
      // Thrown away while it was on its way: there is nothing to report to.
      if (after) memory.drafts.set(key, { ...after, pending: null, lost, outcome: got, photo: said });
    })();
    keep((k) => ({ ...k, shown, pending: run, outcome: null }));
  }

  function discard() {
    memory.drafts.delete(key);
    onBack();
  }

  // ---- lines and items --------------------------------------------------------------------

  const tallyOf = (line: string): Tally => draft.lines[line] ?? newTally();

  /** A count opens its line, and shuts the others that have nothing left to say. */
  function patched(d: SlipDraft, at: string, patch: Partial<Tally>): Partial<SlipDraft> {
    const counted = patch.count !== undefined && patch.count.trim() !== '' && patch.count.trim() !== '0';
    const lineTallies = { ...d.lines };
    if (counted) {
      for (const l of lines) {
        const t = lineTallies[l.id];
        if (l.id === at || !t || t.open !== true) continue;
        const b = boxes(t);
        const asking = modelChoices(l).length > 0 && !picked(l, t.box);
        if (b.missing === 0 && b.extra.length === 0 && !asking) lineTallies[l.id] = { ...t, open: null };
      }
    }
    const before = lineTallies[at] ?? newTally();
    lineTallies[at] = { ...before, ...patch, ...(counted && before.open === null ? { open: true } : {}) };
    return { lines: lineTallies };
  }
  const setLine = (line: string, patch: Partial<Tally>) => setDraft((d) => patched(d, line, patch));
  const setItem = (at: string, patch: Partial<Item>) => setDraft((d) => ({ items: d.items.map((i) => (i.key === at ? { ...i, ...patch } : i)) }));
  const addItem = () => setDraft((d) => ({ items: [...d.items, newItem(String(Math.max(0, ...d.items.map((i) => Number(i.key))) + 1))] }));
  const removeItem = (at: string) => setDraft((d) => ({ items: d.items.filter((i) => i.key !== at) }));

  const lineName = (l: ReceiverLine) => (l.number !== '' ? `line ${l.number}` : l.part || l.model || l.description);
  const itemName = (i: Item, n: number) => (i.number !== '' ? `line ${i.number}` : `item ${n + 1}`);

  // ---- the parts of the page --------------------------------------------------------------

  const field = (label: string, value: string, set: (v: string) => void, max: number, opts: { mono?: boolean; money?: boolean; disabled?: boolean; list?: string } = {}) => (
    <label className="org-field">
      <span className="org-field__label">{label}</span>
      <input className={opts.mono ? 'org-input org-mono' : 'org-input'} type="text" value={value} maxLength={max} disabled={opts.disabled} list={opts.list} onChange={(e) => set(e.target.value)} />
      <MoneyNote show={(opts.money ?? false) && looksLikeMoney(value)} />
    </label>
  );

  const head = (
    <div className="receive__fields">
      {starting && (
        <div className="receive__supplier">
          {field('Supplier, as on the slip', draft.supplierName, (v) => setCompared({ supplierName: v }), 120, { money: true, list: 'receive-suppliers' })}
          <datalist id="receive-suppliers">
            {supplierNames.map((n) => (
              <option key={n} value={n} />
            ))}
          </datalist>
        </div>
      )}
      <div>
        {field('Slip number', draft.noNumber ? '' : draft.number, (v) => setCompared({ number: v }), 64, { mono: true, disabled: draft.noNumber })}
        <label className="org-radio receive__tick">
          <input type="checkbox" checked={draft.noNumber} onChange={(e) => setCompared({ noNumber: e.target.checked })} /> Not on the box
        </label>
      </div>
      {(['shippedOn', 'receivedOn'] as const).map((f) => (
        <label key={f} className="org-field">
          <span className="org-field__label">{f === 'shippedOn' ? 'Shipped' : 'Received'}</span>
          <input className="org-input" type="date" value={draft[f]} onChange={(e) => setDraft(() => ({ [f]: e.target.value }))} />
        </label>
      ))}
      {field('Carrier', draft.carrier, (v) => setDraft(() => ({ carrier: v })), 80, { money: true })}
    </div>
  );

  const countBox = (tally: Tally, label: string, set: (count: string) => void) => {
    const b = boxes(tally);
    const shown = tally.count !== '' ? tally.count : b.count ? String(b.count) : '';
    return <input className="org-input receive__count" type="text" inputMode="numeric" maxLength={4} aria-label={label} placeholder="0" value={shown} onChange={(e) => set(e.target.value)} />;
  };

  const lineRows = lines.map((l) => {
    const t = tallyOf(l.id);
    const c = countLine(l, t);
    const state = serialState(c.boxes);
    const asking = (c.boxes.count ?? 0) > 0 && modelChoices(l).length > 0 && !picked(l, t.box);
    const open = asking || t.open === true;
    const [what, ...rest] = [l.part, l.model, l.description].filter((x) => x !== '');
    const after = c.owed;
    return (
      <tbody key={l.id} className="receive-line" data-testid="receive-line">
        <tr className={open ? 'receive-line__row receive-line__row--open' : 'receive-line__row'}>
          <td className="org-mono receive-line__number" data-label="Line">
            {l.number}
          </td>
          <td className="receive-line__part">
            <div>
              <strong>{what}</strong>
              {rest.map((x, n) => (
                <div key={n} className="org-sub">
                  {x}
                </div>
              ))}
            </div>
          </td>
          <td data-label="Condition">{CONDITION_WORDS[l.condition]}</td>
          <td className="purchase__num" data-label="Ordered">
            {l.quantity ?? 'Not said'}
          </td>
          <td className="purchase__num" data-label="This slip">
            {countBox(t, `This slip, ${lineName(l)}`, (count) => setLine(l.id, { count }))}
          </td>
          <td className="purchase__num" data-label="Still owed">
            {after === null ? '' : after > 0 ? <span className="purchase__standing purchase__standing--owed">{after}</span> : after < 0 ? `${-after} extra` : 0}
          </td>
          <td className="receive-line__serials" data-label="Serials">
            <button type="button" className={`receive-line__state receive-line__state--${state.tone}`} aria-expanded={open} aria-label={`Serials on ${lineName(l)}: ${state.words || 'none yet'}`} onClick={() => setLine(l.id, { open: !open })}>
              {state.words || 'Add serials'}
            </button>
            {phone && (
              <button type="button" className="btn btn-small" onClick={() => setScanning(l.id)}>
                Scan
              </button>
            )}
          </td>
        </tr>
        {open && (
          <tr className="receive-line__detail">
            <td colSpan={7}>
              <ModelAsk words={l} tally={t} name={lineName(l)} ordered={l.quantity !== null} onPick={(box) => setLine(l.id, { box })} />
              <SerialBox tally={t} name={lineName(l)} onChange={(patch) => setLine(l.id, patch)} />
              {l.quantity !== null && t.toCome.trim() !== '' && c.owed !== null && Number(t.toCome) !== Math.max(0, c.owed) && (
                <p className="org-note">
                  The slip says {t.toCome.trim()} still to come. The order leaves {Math.max(0, c.owed)} owed.
                </p>
              )}
            </td>
          </tr>
        )}
      </tbody>
    );
  });

  const itemBoxes = draft.items.map((item, n) => {
    const nameOf = itemName(item, n);
    return (
      <fieldset key={item.key} className="org-box receive-item" aria-label={`Item ${n + 1}`} data-testid="receive-item">
        <div className="receive-item__fields">
          {field('Line number', item.number, (v) => setItem(item.key, { number: v }), 20, { money: true })}
          {field('Part number', item.part, (v) => setItem(item.key, { part: v }), 80, { mono: true, money: true })}
          {field('Model', item.model, (v) => setItem(item.key, { model: v }), 80, { money: true })}
          {field('Description', item.description, (v) => setItem(item.key, { description: v }), 200, { money: true })}
          <label className="org-field">
            <span className="org-field__label">Condition</span>
            <select className="org-input" value={item.condition} onChange={(e) => setItem(item.key, { condition: e.target.value as Item['condition'] })}>
              {Object.entries(CONDITION_WORDS).map(([v, words]) => (
                <option key={v} value={v}>
                  {words}
                </option>
              ))}
            </select>
          </label>
          <label className="org-field">
            <span className="org-field__label">This slip</span>
            {countBox(item, `This slip, ${nameOf}`, (count) => setItem(item.key, { count }))}
          </label>
        </div>
        <ModelAsk words={item} tally={item} name={nameOf} ordered={false} onPick={(box) => setItem(item.key, { box })} />
        <SerialBox tally={item} name={nameOf} onChange={(patch) => setItem(item.key, patch)} onScan={phone ? () => setScanning(`item:${item.key}`) : undefined} />
        {(!starting || draft.items.length > 1) && (
          <div className="org-actions">
            <button type="button" className="btn btn-small btn-quiet" onClick={() => removeItem(item.key)}>
              Remove this item
            </button>
          </div>
        )}
      </fieldset>
    );
  });

  const recorded = (r: Recorded) => (
    <div key={r.slip} className="receive__recorded">
      <p className="org-note">
        {recordedWords(r)} {r.units} {r.units === 1 ? 'item' : 'items'}.
      </p>
      <button type="button" className="btn btn-small" onClick={() => onOpen(r.purchase, r.slip)}>
        Open it
      </button>
    </div>
  );

  const answered = (o: Outcome) => {
    switch (o.kind) {
      case 'refused':
        return <Words text={o.words} />;
      case 'moved':
        return (
          <p className="org-box org-note" role="alert">
            Someone else changed this purchase, so nothing was recorded. It is loaded again and what you typed is still here. Check the counts, then send it again.
          </p>
        );
      case 'unknown':
        return (
          <p className="org-box org-note" role="alert">
            No answer arrived, so we do not know whether the slip was recorded. Try again: it is recorded once, however many times it is sent.
          </p>
        );
      case 'question':
        return (
          <div className="org-box" role="alert" data-testid="slip-question">
            <strong>Is it one of these?</strong>
            {o.slips.map(recorded)}
            <p className="org-note">Nothing has been saved yet.</p>
            <button type="button" className="btn" disabled={busy} onClick={() => send({ shown: [...new Set([...kept.shown, ...o.slips.map((s) => s.slip)])] })}>
              No, record this one
            </button>
          </div>
        );
      case 'clash':
        return (
          <div className="org-box" role="alert" data-testid="slip-clash">
            {recorded(o.recorded)}
            <p className="org-note">Nothing was saved. What you typed is kept while you look.</p>
            {edit ? (
              <>
                <label className="org-field">
                  <span className="org-field__label">Why record it anyway</span>
                  <input className="org-input" type="text" value={reason} maxLength={200} placeholder="The supplier used the number twice" onChange={(e) => setReason(e.target.value)} />
                  <MoneyNote show={looksLikeMoney(reason)} />
                </label>
                <button type="button" className="btn" disabled={busy || reason.trim() === ''} onClick={() => send({ reason: reason.trim() })}>
                  Record anyway
                </button>
              </>
            ) : (
              <p className="org-note">If this is another delivery, someone with Edit can record it.</p>
            )}
          </div>
        );
      case 'recorded':
        return o.earlier ? (
          <div className="org-box" role="alert" data-testid="slip-earlier">
            <p className="org-note">Your first try was recorded, as it was then. What you have changed since has not been saved.</p>
            <button type="button" className="btn btn-main" onClick={() => finish(o)}>
              Open the recorded slip
            </button>
          </div>
        ) : null;
    }
  };

  const scanned = scanning === null ? null : scanning.startsWith('item:') ? (draft.items.find((i) => `item:${i.key}` === scanning) ?? null) : (lines.find((l) => l.id === scanning) ?? null);
  const scannedTally = scanned === null ? null : 'key' in scanned ? scanned : tallyOf(scanned.id);

  const submit = (e: FormEvent) => e.preventDefault();

  const page = (
    <section className="org-page receive" data-testid="receive-page">
      <header className="page-head">
        <div className="page-head__row">
          <BackButton to={starting ? 'Purchases' : 'the purchase'} onClick={onBack} />
          <h2 className="page-head__title">{starting ? 'Start a purchase from a slip' : `Receive a slip · ${name}`}</h2>
          <div className="page-head__actions">
            {!spent && (
              <button type="button" className="btn" disabled={busy} onClick={() => setPasting(true)}>
                Paste the lines
              </button>
            )}
            <button type="button" className="btn btn-quiet" onClick={discard}>
              Discard
            </button>
          </div>
        </div>
        {!starting && <p className="page-head__lede">From {supplier}</p>}
      </header>
      {/* Enter in a box does not send a slip: only the button does. */}
      <form className="receive__columns" noValidate onSubmit={submit}>
        <div className="receive__main">
          {head}
          <div className="home__label">What came</div>
          {lines.length > 0 && (
            <table className="org-table receive-table">
              <thead>
                <tr>
                  <th>Line</th>
                  <th>Part</th>
                  <th>Condition</th>
                  <th className="purchase__num">Ordered</th>
                  <th className="purchase__num">This slip</th>
                  <th className="purchase__num">Still owed</th>
                  <th>Serials</th>
                </tr>
              </thead>
              {lineRows}
            </table>
          )}
          {!starting && draft.items.length > 0 && <div className="home__label">Not on the order</div>}
          {itemBoxes}
          <div className="org-actions">
            <button type="button" className="btn" onClick={addItem}>
              {starting ? 'Another item' : 'An item not on the order'}
            </button>
          </div>
        </div>
        <aside className="receive__side">
          <SlipPhoto draft={draft} edit={edit} onChange={(patch) => setDraft(() => patch)} group="receive-priced" />
          <div className="org-field__label">What happens</div>
          <div className="receive__happens" data-testid="what-happens">
            {whatHappens(draft, lines, starting ? null : name).map((w) => (
              <p key={w}>{w}</p>
            ))}
          </div>
          {attempted && built.problems.length > 0 && (
            <ul className="receive__problems" role="alert">
              {built.problems.map((p) => (
                <li key={p}>{p}</li>
              ))}
            </ul>
          )}
          {outcome && answered(outcome)}
          {!spent && (
            <button type="button" className="btn btn-main receive__send" disabled={busy} onClick={() => send()}>
              {busy ? 'Sending…' : outcome?.kind === 'unknown' ? 'Try again' : receiveWords(built.units.length)}
            </button>
          )}
        </aside>
      </form>
      {scanned !== null && scannedTally !== null && (
        <ScanLine
          purchase={starting ? 'From a slip' : name}
          words={scanned}
          title={scanned.part || scanned.model || scanned.description || 'New item'}
          name={'key' in scanned ? itemName(scanned, draft.items.indexOf(scanned)) : lineName(scanned)}
          condition={scanned.condition}
          ordered={!('key' in scanned) && scanned.quantity !== null}
          owed={'key' in scanned ? null : scanned.owed}
          tally={scannedTally}
          draft={draft}
          edit={edit}
          onTally={(change) =>
            setDraft((d) => {
              if ('key' in scanned) return { items: d.items.map((i) => (i.key === scanned.key ? { ...i, ...change(i) } : i)) };
              const now = d.lines[scanned.id] ?? newTally();
              return { lines: { ...d.lines, [scanned.id]: { ...now, ...change(now) } } };
            })
          }
          onPhoto={(patch) => setDraft(() => patch)}
          onClose={() => setScanning(null)}
        />
      )}
    </section>
  );
  return (
    <>
      {page}
      {/* Outside the page: it is a size container, which would hold a fixed wash inside itself. */}
      {pasting && (
        <PasteLines
          draft={draft}
          lines={lines}
          onCancel={() => setPasting(false)}
          onApply={(plan) => {
            setDraft((d) => applyPlan(d, plan));
            setPasting(false);
          }}
        />
      )}
    </>
  );
}
