// The Purchases tab (ADR-0111): the list, one purchase, a new one, and who can see them. Home
// shows the tab only to someone the server answers with a level.

import { useEffect, useState } from 'react';

import { fetchList, mayEdit, type PurchaseList as List } from '../../api/purchases';
import { fetchTeams } from '../../api/teams';
import '../organisation/organisation.css';
import '../work/work.css';
import { initialPageLink, leavePageLink, showPageLink } from '../home/pageLink';
import { PasteGateBoundary } from '../paste/PasteGateBoundary';
import { PageHeader } from '../ui/PageHeader';
import { AccessPage } from './AccessPage';
import type { PurchasesMemory, View } from './memory';
import type { Chip } from './model';
import { OnePurchase } from './OnePurchase';
import { redact, refusalWords, Words } from './problems';
import { PurchaseEditor } from './PurchaseEditor';
import { PurchaseList } from './PurchaseList';
import './purchases.css';

export interface PurchasesPageProps {
  organisation: string;
  memory: PurchasesMemory;
  /** Set by the part that records slips. */
  onReceive?: (purchase: string) => void;
}

function viewFromLink(): View | null {
  const link = initialPageLink();
  if (link?.tab !== 'purchases') return null;
  if (link.page === 'list') return null;
  if (link.page === 'access') return { kind: 'access' };
  return { kind: 'one', id: link.page };
}

export function PurchasesPage({ organisation, memory, onReceive }: PurchasesPageProps) {
  const [view, setView] = useState<View>(() => viewFromLink() ?? memory.view);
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
    if (view.kind !== 'new') showPageLink({ tab: 'purchases', page: view.kind === 'one' ? view.id : view.kind });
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
  const open = (id: string) => go({ kind: 'one', id });

  return (
    <PasteGateBoundary redact={redact}>
      {view.kind === 'one' ? (
        <OnePurchase key={view.id} organisation={organisation} id={view.id} memory={memory} onBack={back} onOpen={open} onReceive={onReceive} />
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
            onAccess={() => go({ kind: 'access' })}
          />
        </>
      )}
    </PasteGateBoundary>
  );
}
