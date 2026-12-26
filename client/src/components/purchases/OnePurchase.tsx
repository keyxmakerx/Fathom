// One purchase with its forms: loading, the acts on it, and what each says first.

import { useCallback, useEffect, useState } from 'react';

import { changePurchase, fetchPurchase, hasMoved, turnPurchase, type Answered, type Purchase } from '../../api/purchases';
import { BackButton } from '../ui/NavButtons';
import { Confirm } from './Confirm';
import { Files } from './Files';
import { LineEditor } from './LineEditor';
import type { PurchasesMemory } from './memory';
import { refusalWords, Words } from './problems';
import { draftOf, PurchaseEditor } from './PurchaseEditor';
import { PurchaseDetail, purchaseTitle } from './PurchaseDetail';

const CLOSE_WORDS = 'Closing says this purchase is finished. No more lines or slips can be added to it. What has arrived is not touched. Someone with Edit can open it again.';
const VOID_WORDS =
  'Voiding says this purchase should not count, for example one entered twice. It cannot be undone. The purchase stays in the list under All, marked Void. A purchase cannot be voided once something received on it has been put into a design.';

export interface OnePurchaseProps {
  organisation: string;
  id: string;
  memory: PurchasesMemory;
  onBack: () => void;
  onOpen: (purchase: string) => void;
  onReceive?: (purchase: string) => void;
}

/** The line form a person left open, if any. */
function keptLine(memory: PurchasesMemory, id: string): string | null {
  const key = [...memory.drafts.keys()].find((k) => k.startsWith(`line:${id}:`));
  return key === undefined ? null : key.slice(`line:${id}:`.length);
}

export function OnePurchase({ organisation, id, memory, onBack, onOpen, onReceive }: OnePurchaseProps) {
  const [data, setData] = useState<Answered<Purchase> | null>(null);
  const [failed, setFailed] = useState<string | null>(null);
  const [editing, setEditing] = useState(() => memory.drafts.has(`edit:${id}`));
  const [line, setLine] = useState<string | null>(() => keptLine(memory, id));
  const [asking, setAsking] = useState<'close' | 'void' | null>(null);
  const [busy, setBusy] = useState(false);
  const [words, setWords] = useState<string | null>(null);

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
        levels={levels}
        busy={busy}
        onBack={onBack}
        onEdit={() => setEditing(true)}
        onReceive={onReceive && (() => onReceive(id))}
        onLine={(l) => setLine(l)}
        onTurn={(to) => (to === 'reopen' ? turn('reopen') : setAsking(to))}
        onEmptyContact={() => {
          const d = draftOf(purchase);
          const { supplier, newSupplier: _n, ...header } = d;
          void act(() => changePurchase(organisation, id, purchase.version, supplier, { ...header, contact: '' }));
        }}
        notes={<Words text={words ?? failed} />}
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
