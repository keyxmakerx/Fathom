// One purchase with its forms: loading, the acts on it, and what each says first.

import { useCallback, useEffect, useState } from 'react';

import { changePurchase, fetchPurchase, hasMoved, mayReceive, turnPurchase, type Answered, type Purchase } from '../../api/purchases';
import { BackButton } from '../ui/NavButtons';
import { Confirm } from './Confirm';
import { Files } from './Files';
import { LineEditor } from './LineEditor';
import { halfTyped, slipKey, type PurchasesMemory } from './memory';
import type { PlaceWays } from './PlaceItems';
import { refusalWords, Words } from './problems';
import { draftOf, PurchaseEditor } from './PurchaseEditor';
import { PurchaseDetail, purchaseTitle } from './PurchaseDetail';

const CLOSE_WORDS = 'Closing says this purchase is finished. No more lines or slips can be added to it. What has arrived is not touched. Someone with Edit can open it again.';
const VOID_WORDS =
  'Voiding says this purchase should not count, for example one entered twice. It cannot be undone. The purchase stays in the list under All, marked Void. A purchase cannot be voided once something received on it has been put into a design.';

export interface OnePurchaseProps {
  organisation: string;
  organisationName: string;
  id: string;
  memory: PurchasesMemory;
  onBack: () => void;
  onOpen: (purchase: string, slip?: string) => void;
  /** `null` starts a purchase from a slip. */
  onReceive: (purchase: string | null) => void;
  /** The signed-in account. */
  me: string;
  /** A slip to show open. */
  slip?: string;
  /** The designs items can be put into. */
  ways?: PlaceWays;
}

/** The line form a person left open, if any. */
function keptLine(memory: PurchasesMemory, id: string): string | null {
  const key = [...memory.drafts.keys()].find((k) => k.startsWith(`line:${id}:`));
  return key === undefined ? null : key.slice(`line:${id}:`.length);
}

export function OnePurchase({ organisation, organisationName, id, memory, onBack, onOpen, onReceive, me, slip, ways }: OnePurchaseProps) {
  const [data, setData] = useState<Answered<Purchase> | null>(null);
  const [failed, setFailed] = useState<string | null>(null);
  const [editing, setEditing] = useState(() => memory.drafts.has(`edit:${id}`));
  const [line, setLine] = useState<string | null>(() => keptLine(memory, id));
  const [asking, setAsking] = useState<'close' | 'void' | null>(null);
  const [busy, setBusy] = useState(false);
  const [words, setWords] = useState<string | null>(null);
  // Said once: taken from the memory as this page is first drawn.
  const [said] = useState(() => (memory.said?.purchase === id ? memory.said.words : null));
  const [justRecorded] = useState(() => (memory.said?.purchase === id ? (memory.said.slip ?? null) : null));
  const [choose, setChoose] = useState<string | null>(null);
  const [, setDrawn] = useState(0);
  useEffect(() => {
    if (memory.said?.purchase === id) memory.said = null;
  }, [memory, id]);

  const load = useCallback(
    () =>
      fetchPurchase(organisation, id).then(
        (a) => (setData(a), setFailed(null)),
        (e: unknown) => setFailed(refusalWords(e)),
      ),
    [organisation, id],
  );
  useEffect(() => void load(), [load]);

  if (data === null) {
    return (
      <section className="org-page" data-testid="purchase-page">
        <div>
          <BackButton to="Purchases" onClick={onBack} />
        </div>
        <Words text={failed} />
        {failed === null && <p className="home__muted">Loading…</p>}
      </section>
    );
  }
  const { body: purchase, levels } = data;

  async function act(run: () => Promise<Answered<Purchase>>) {
    setBusy(true);
    setWords(null);
    try {
      setData(await run());
    } catch (error) {
      if (hasMoved(error)) {
        setWords('Someone else changed this purchase, so nothing was done. It is loaded again; try once more if it is still right.');
        await load();
      } else setWords(refusalWords(error));
    }
    setBusy(false);
  }
  const turn = (to: 'close' | 'reopen' | 'void') => void act(() => turnPurchase(organisation, id, purchase.version, to));

  if (editing) {
    return (
      <section className="org-page" data-testid="purchase-edit">
        <header className="page-head">
          <div className="page-head__row">
            <h2 className="page-head__title">{purchaseTitle(purchase)}</h2>
          </div>
        </header>
        <PurchaseEditor
          organisation={organisation}
          purchase={purchase}
          memory={memory}
          onSaved={(saved) => {
            setData(saved);
            setEditing(false);
          }}
          onCancel={() => setEditing(false)}
          onOpen={onOpen}
        />
      </section>
    );
  }
  return (
    <>
      <PurchaseDetail
        purchase={purchase}
        organisationName={organisationName}
        levels={levels}
        busy={busy}
        onBack={onBack}
        onEdit={() => setEditing(true)}
        onReceive={mayReceive(levels) ? () => onReceive(id) : undefined}
        slipActs={{ organisation, organisationName, me, memory, onAnswered: setData, onOpen, show: slip, ways, choose }}
        onLine={(l) => setLine(l)}
        onTurn={(to) => (to === 'reopen' ? turn('reopen') : setAsking(to))}
        onEmptyContact={() => {
          const d = draftOf(purchase);
          const { supplier, newSupplier: _n, ...header } = d;
          void act(() => changePurchase(organisation, id, purchase.version, supplier, { ...header, contact: '' }));
        }}
        notes={
          <>
            {said && (
              <p className="org-note receive-said" role="status">
                {said}
              </p>
            )}
            {justRecorded && ways && mayReceive(levels) && choose === null && (
              <div className="org-actions">
                <button type="button" className="btn" onClick={() => setChoose(justRecorded)}>
                  Put what came into a design
                </button>
              </div>
            )}
            {halfTyped(memory).map((h) => (
              <div key={h.purchase ?? 'new'} className="org-box receive-resume" data-testid="slip-resume">
                <p className="org-note">{h.purchase === null ? 'A slip that starts a purchase is half typed.' : `A slip for ${h.name || 'a purchase'} is half typed.`}</p>
                <div className="org-actions">
                  <button type="button" className="btn btn-small" onClick={() => onReceive(h.purchase)}>
                    Go back to it
                  </button>
                  <button
                    type="button"
                    className="btn btn-small btn-quiet"
                    onClick={() => {
                      memory.drafts.delete(slipKey(h.purchase));
                      setDrawn((n) => n + 1);
                    }}
                  >
                    Discard it
                  </button>
                </div>
              </div>
            ))}
            <Words text={words ?? failed} />
          </>
        }
        lineForm={
          line !== null &&
          purchase.kind === 'full' && (
            <LineEditor
              key={line}
              organisation={organisation}
              purchase={purchase}
              line={line === 'new' ? null : line}
              memory={memory}
              onAnswered={setData}
              onDone={() => setLine(null)}
            />
          )
        }
        files={<Files organisation={organisation} purchase={purchase} levels={levels} onAnswered={setData} />}
      />
      {asking && (
        <Confirm
          title={asking === 'close' ? 'Close this purchase?' : 'Void this purchase?'}
          yes={asking === 'close' ? 'Close it' : 'Void it'}
          danger={asking === 'void'}
          busy={busy}
          onNo={() => setAsking(null)}
          onYes={() => {
            const to = asking;
            setAsking(null);
            turn(to);
          }}
        >
          <p>{asking === 'close' ? CLOSE_WORDS : VOID_WORDS}</p>
        </Confirm>
      )}
    </>
  );
}
