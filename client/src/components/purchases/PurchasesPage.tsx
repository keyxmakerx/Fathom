// The Purchases tab (ADR-0111): the list, one purchase, a new one, and who can see them. Home
// shows the tab only to someone the server answers with a level.

import { useEffect, useState } from 'react';

import { fetchList, mayEdit, type PurchaseList as List } from '../../api/purchases';
import { fetchTeams } from '../../api/teams';
import { ACCOUNT_PLANE, getSessionOn } from '../../state/sessionState';
import '../organisation/organisation.css';
import '../work/work.css';
import { initialPageLink, leavePageLink, showPageLink } from '../home/pageLink';
import { PasteGateBoundary } from '../paste/PasteGateBoundary';
import { PageHeader } from '../ui/PageHeader';
import { AccessPage } from './AccessPage';
import type { PurchasesMemory, View } from './memory';
import type { Chip } from './model';
import { OnePurchase } from './OnePurchase';
import type { PlaceWays } from './PlaceItems';
import { redact, refusalWords, Words } from './problems';
import { orderDraft, PurchaseEditor } from './PurchaseEditor';
import { PurchaseList } from './PurchaseList';
import { ReceivePage } from './ReceivePage';
import { orderStarted, orderToStart, purchaseOpened, purchaseToOpen } from './placeRequest';
import './purchases.css';

export interface PurchasesPageProps {
  organisation: string;
  organisationName: string;
  memory: PurchasesMemory;
  /** The designs items can be put into (ADR-0111). */
  ways?: PlaceWays;
}

function viewFromLink(): View | null {
  const link = initialPageLink();
  if (link?.tab !== 'purchases') return null;
  if (link.page === 'list') return null;
  if (link.page === 'access') return { kind: 'access' };
  return { kind: 'one', id: link.page };
}

export function PurchasesPage({ organisation, organisationName, memory, ways }: PurchasesPageProps) {
  // A purchase or an order asked for from a design's page comes before where this tab was left.
  const [view, setView] = useState<View>(() => {
    const order = orderToStart(organisation);
    if (order !== null) {
      memory.drafts.set('new', orderDraft(order.lines));
      return { kind: 'new' };
    }
    const asked = purchaseToOpen();
    return asked !== null ? { kind: 'one', id: asked } : (viewFromLink() ?? memory.view);
  });
  useEffect(() => {
    purchaseOpened();
    orderStarted();
  }, []);
  const [list, setList] = useState<List | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [steward, setSteward] = useState(false);
  const [chip, setChip] = useState<Chip>(memory.chip);

  const go = (next: View) => {
    memory.view = next;
    setView(next);
  };
  useEffect(() => {
    memory.view = view;
    // A form has no address of its own: its typing is kept here, not in a link.
    if (view.kind === 'one' || view.kind === 'list' || view.kind === 'access') showPageLink({ tab: 'purchases', page: view.kind === 'one' ? view.id : view.kind });
    else leavePageLink('purchases');
  }, [view, memory]);
  useEffect(() => () => leavePageLink('purchases'), []);

  // Fetched afresh whenever the list comes back into view.
  const onList = view.kind === 'list';
  useEffect(() => {
    let cancelled = false;
    if (!onList) return;
    fetchList(organisation).then(
      (value) => {
        if (cancelled) return;
        setList(value);
        setError(null);
        // Only a Steward of the whole organisation may grant; the teams answer says who is one.
        if (mayEdit(value.levels)) {
          fetchTeams(organisation).then(
            (t) => !cancelled && setSteward(t.steward),
            () => undefined,
          );
        }
      },
      (e: unknown) => !cancelled && setError(refusalWords(e)),
    );
    return () => {
      cancelled = true;
    };
  }, [organisation, onList]);

  const back = () => go({ kind: 'list' });
  const open = (id: string, slip?: string) => go({ kind: 'one', id, slip });
  const receive = (purchase: string | null) => go(purchase === null ? { kind: 'start' } : { kind: 'receive', id: purchase });
  const me = getSessionOn(ACCOUNT_PLANE)?.accountId ?? '';

  return (
    <PasteGateBoundary redact={redact}>
      {view.kind === 'one' ? (
        <OnePurchase key={`${view.id}:${view.slip ?? ''}`} organisation={organisation} organisationName={organisationName} id={view.id} slip={view.slip} me={me} memory={memory} ways={ways} onBack={back} onOpen={open} onReceive={receive} />
      ) : view.kind === 'receive' || view.kind === 'start' ? (
        <ReceivePage
          key={view.kind === 'receive' ? view.id : 'start'}
          organisation={organisation}
          purchase={view.kind === 'receive' ? view.id : null}
          memory={memory}
          onBack={view.kind === 'receive' ? () => open(view.id) : back}
          onRecorded={open}
          onOpen={open}
        />
      ) : view.kind === 'access' ? (
        <AccessPage organisation={organisation} onBack={back} />
      ) : view.kind === 'new' ? (
        <section className="org-page" data-testid="purchase-new">
          <PageHeader title="New purchase" />
          <PurchaseEditor
            organisation={organisation}
            purchase={null}
            memory={memory}
            onSaved={(saved) => open(saved.body.id)}
            onCancel={back}
            onOpen={open}
          />
        </section>
      ) : list === null ? (
        <section className="org-page" data-testid="purchase-list">
          <PageHeader title="Purchases" />
          <Words text={error} />
          {error === null && <p className="home__muted">Loading…</p>}
        </section>
      ) : (
        <>
          <Words text={error} />
          <PurchaseList
            list={list}
            chip={chip}
            mayGrant={steward}
            onChip={(c) => {
              memory.chip = c;
              setChip(c);
            }}
            onOpen={open}
            onNew={() => go({ kind: 'new' })}
            onStart={() => receive(null)}
            onAccess={() => go({ kind: 'access' })}
          />
        </>
      )}
    </PasteGateBoundary>
  );
}
