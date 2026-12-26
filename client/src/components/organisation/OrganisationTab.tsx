import { useCallback, useEffect, useState, type ReactNode } from 'react';

import {
  cancelInvitation,
  describeError,
  fetchWaiting,
  addPerson,
  proposeConfirm,
  refuseInvitation,
  signAndConfirm,
  type Asked,
  type IssuedInvitation,
  type Waiting,
} from '../../api/invitations';
import type { Organisation } from '../../api/organisations';
import { fetchPeople, removeAccess, secondSteward, type AccessRow, type People } from '../../api/people';
import { fetchRules, setRule, type PlanRules } from '../../api/planApprovals';
import { endFreeze, setFreeze, setStop } from '../../api/planStops';
import { fetchTrailRules, saveTrailReading } from '../../api/logShipping';
import type { Place, Scope } from '../../api/scopes';
import { makeSteward, shareWith } from '../../api/share';
import { AiPanel } from '../ai/AiPanel';
import { canStewardFor } from '../home/capabilities';
import { FoldersPanel, type FoldersPanelProps, type Loadable } from './FoldersPanel';
import { InviteForm, LinkCard } from './InvitePanel';
import { BrowsersPage } from './BrowsersPage';
import { accessWords, dateTimeLabel, soleStewardAt, wholeSteward } from './model';
import { setTypeItYourself } from '../../api/organisations';
import { setTermixFetch, setTermixOff } from '../../api/termix';
import { PeopleList, PersonPage } from './PeoplePanel';
import { PersonPurchases } from '../purchases/PersonPurchases';
import { WaitingPanel } from './WaitingPanel';
import { PasswordsPage } from '../vault/Screens';
import { initialPageLink, showPageLink } from '../home/pageLink';
import { FirmwareSettingsPage } from './FirmwareSettingsPage';
import { DeviceReadingPage } from './DeviceReadingPage';
import { LogShippingPage } from './LogShippingPage';
import { MailPage } from './MailPage';
import { PicturesPage } from './PicturesPage';
import { isOrganisationOnly, shownRail, type StewardPage } from './stewardRail';
import { SideRail } from '../ui/SideRail';
import { OrgTagsPage } from './OrgTagsPage';
import { ViewLinksPage } from './ViewLinksPage';
import { NotFinishedMark } from '../ui/NotFinished';
import { IpPlanPage } from './IpPlanPage';
import { OrderTypesPage } from '../orders/OrderTypesPage';
import { TeamsPage, ThroughTeams } from '../teams/TeamsPage';
import './organisation.css';
import { PageHeader } from '../ui/PageHeader';

type Page =
  | { kind: 'people' }
  | { kind: 'person'; account: string }
  | { kind: 'invite' }
  | { kind: 'link'; issued: IssuedInvitation; name: string; access: string; added: boolean; notAddedBecause: string | null }
  | { kind: 'waiting' }
  // #50: every browser that opened the organisation, or one person's (`account`).
  | { kind: 'browsers'; account?: string }
  | { kind: 'view-links' }
  | { kind: 'folders' }
  | { kind: 'passwords' }
  | { kind: 'ai' }
  | { kind: 'ai-rules' }
  | { kind: 'firmware' }
  // ADR-0088: reserved for the build threads; hidden in the rail until built, and until then they show People.
  | { kind: 'teams' }
  | { kind: 'device-reading' }
  | { kind: 'tags' }
  | { kind: 'log-shipping' }
  | { kind: 'pictures' }
  | { kind: 'order-types' }
  | { kind: 'ip-plan' }
  | { kind: 'mail' };

export interface OrganisationTabProps {
  organisation: Organisation;
  scopes: Loadable<Scope[]>;
  onCreateScope: (parentId: string | null, parentLabel: string, child: string) => void;
  scopeForm: ReactNode;
  /** ADR-0074: a steward sets a folder's kind of place and role. */
  onSetPlace?: (scopeId: string, place: Place, servedBy?: string | null) => Promise<void>;
  /** ADR-0074 §8: what the NetBox import needs; absent, the Folders page has no import. */
  estate?: FoldersPanelProps['estate'];
  /** Someone a Steward named to connect AI apps, who is not an admin here: the tab is AI
   * alone (ADR-0072). */
  aiOnly?: boolean;
  /** Opens "Who can see purchases" (ADR-0111), from a person's page. */
  onOpenPurchaseAccess?: () => void;
}


/**
 * The Steward tab (ADR-0060 decision 7; called Organisation until 2026-10-27):
 * People, Waiting for you, Folders, Passwords, AI, AI rules and Firmware in a rail on
 * the left. Someone who may only connect AI apps gets the AI page alone, no rail. People and Waiting are for stewards: the
 * server refuses anyone else before it reads a row, and this tab then shows
 * that refusal in place of the list, with no Waiting entry and no emails.
 */
/** Opened from `#steward/firmware` (r71). */
const opensOnFirmware = (): boolean => {
  const link = initialPageLink();
  return link?.tab === 'steward' && link.page === 'firmware';
};

/** Folders for the IP plan's pickers, each named by its readable ancestors: "Northgate / Block A". */
export function planFolders(scopes: readonly Scope[]): { id: string; label: string }[] {
  const byId = new Map(scopes.map((s) => [s.scopeId, s]));
  const label = (s: Scope): string => {
    const names = [s.displayName];
    for (let up = s.parentScopeId ? byId.get(s.parentScopeId) : undefined; up && names.length < 16; up = up.parentScopeId ? byId.get(up.parentScopeId) : undefined) names.unshift(up.displayName);
    return names.join(' / ');
  };
  return scopes.map((s) => ({ id: s.scopeId, label: label(s) }));
}

export function OrganisationTab({ organisation, scopes, onCreateScope, scopeForm, onSetPlace, estate, aiOnly = false, onOpenPurchaseAccess }: OrganisationTabProps) {
  const org = organisation.organisationId;
  const [page, setPage] = useState<Page>(() => ({ kind: aiOnly ? 'ai' : opensOnFirmware() ? 'firmware' : 'people' }));
  const [people, setPeople] = useState<Loadable<People>>({ status: 'loading' });
  const [waiting, setWaiting] = useState<Loadable<Waiting>>({ status: 'loading' });
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  // Sign-off r102: which folders ask for plans to be approved, asked when Folders opens.
  const [planRules, setPlanRules] = useState<PlanRules | null>(null);
  useEffect(() => {
    if (page.kind !== 'folders' || aiOnly) return undefined;
    let cancelled = false;
    fetchRules(org).then(
      (r) => !cancelled && setPlanRules(r),
      () => undefined,
    );
    return () => {
      cancelled = true;
    };
  }, [org, page.kind, aiOnly]);

  // Sign-off d49: which folders keep their designs' trail to people who can draw.
  const [trailRules, setTrailRules] = useState<ReadonlySet<string> | null>(null);
  useEffect(() => {
    if (page.kind !== 'folders' || aiOnly) return undefined;
    let cancelled = false;
    fetchTrailRules(org).then(
      (r) => !cancelled && setTrailRules(r),
      () => undefined,
    );
    return () => {
      cancelled = true;
    };
  }, [org, page.kind, aiOnly]);

  const reload = useCallback(() => {
    if (aiOnly) return;
    fetchPeople(org).then(
      (value) => setPeople({ status: 'ready', value }),
      (e: unknown) => setPeople({ status: 'error', message: describeError(e) }),
    );
    fetchWaiting(org).then(
      (value) => setWaiting({ status: 'ready', value }),
      (e: unknown) => setWaiting({ status: 'error', message: describeError(e) }),
    );
  }, [org, aiOnly]);

  useEffect(() => {
    setPeople({ status: 'loading' });
    setWaiting({ status: 'loading' });
    setPage({ kind: aiOnly ? 'ai' : opensOnFirmware() ? 'firmware' : 'people' });
    reload();
  }, [reload, aiOnly]);

  const folders = scopes.status === 'ready' ? scopes.value.filter((s) => canStewardFor(s.capability)) : [];
  const waitingReady = waiting.status === 'ready';
  // The organisation's Steward, as People says: only they see the organisation-wide pages and
  // switches, which the server refuses a Steward of one folder. No until People has loaded.
  const organisationSteward = people.status === 'ready' && people.value.organisationSteward === true;
  const needs = waitingReady ? waiting.value.waitingCount + waiting.value.seconding.length : 0;

  async function act(work: () => Promise<void>) {
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      await work();
    } catch (e) {
      setError(describeError(e));
    } finally {
      setBusy(false);
    }
  }

  function go(next: Page) {
    setError(null);
    setNotice(null);
    setPage(next);
    // Steward › Firmware has an address of its own (r71); the other pages keep theirs as they were.
    if (next.kind === 'firmware') showPageLink({ tab: 'steward', page: 'firmware' });
  }

  const peopleView = () => {
    if (people.status === 'loading') return <p className="home__muted">Loading…</p>;
    if (people.status === 'error') {
      return (
        <section className="org-page">
          <PageHeader title="People" />
          <p className="home__error" role="alert" data-testid="people-refused">
            {people.message}
          </p>
          <p className="home__muted">
            Only Stewards see who is in an organisation and what they can do. A Steward can give you that.
          </p>
        </section>
      );
    }
    const joined = waitingReady
      ? waiting.value.invitations
          .filter((i) => i.canConfirm)
          .map((i) => ({ name: i.displayName, asked: accessWords(i.capabilityAsked, i.scopeId, i.scopeLabel) }))
      : [];
    const seconding = waitingReady
      ? waiting.value.seconding.map((s) => ({ granter: s.granterName, subject: s.subjectName, where: s.scopeId === null ? 'the whole organisation' : s.scopeLabel }))
      : [];
    return (
      <PeopleList
        people={people.value}
        needsYou={{ joined, seconding }}
        onOpenPerson={(account) => go({ kind: 'person', account })}
        onInvite={() => go({ kind: 'invite' })}
        onOpenWaiting={() => go({ kind: 'waiting' })}
        busy={busy}
        onSetTermixEveryone={
          organisationSteward
            ? (off) =>
                void act(async () => {
                  await setTermixOff(org, null, off);
                  reload();
                })
            : undefined
        }
        onSetTermixFetch={
          organisationSteward
            ? (on) =>
                void act(async () => {
                  await setTermixFetch(org, on);
                  reload();
                })
            : undefined
        }
      />
    );
  };

  function content() {
    // Reached by its own address (`#steward/firmware`) by a Steward of one folder: say so rather
    // than open a page whose every answer would be a refusal.
    if (people.status === 'ready' && !organisationSteward && isOrganisationOnly(page.kind)) {
      return (
        <section className="org-page">
          <p className="home__muted" data-testid="organisation-only">
            Only the organisation’s Steward sets this. It applies to the whole organisation, and you are a Steward of some folders.
          </p>
        </section>
      );
    }
    if (page.kind === 'firmware') return <FirmwareSettingsPage organisationId={org} />;
    if (page.kind === 'device-reading') return <DeviceReadingPage organisationId={org} />;
    if (page.kind === 'tags') return <OrgTagsPage organisationId={org} />;
    if (page.kind === 'log-shipping') return <LogShippingPage organisationId={org} />;
    if (page.kind === 'pictures') return <PicturesPage organisationId={org} />;
    if (page.kind === 'order-types') return <OrderTypesPage organisationId={org} />;
    if (page.kind === 'ip-plan') {
      const everyone = people.status === 'ready' ? people.value.people : [];
      return (
        <IpPlanPage
          organisationId={org}
          folders={planFolders(scopes.status === 'ready' ? scopes.value : [])}
          names={new Map(everyone.map((p) => [p.account, p.name]))}
          you={everyone.find((p) => p.you)?.account ?? null}
        />
      );
    }
    if (page.kind === 'mail') return <MailPage organisationId={org} />;
    if (page.kind === 'view-links') return <ViewLinksPage organisationId={org} organisationName={organisation.displayName} />;
    if (page.kind === 'teams') return <TeamsPage organisation={org} where="steward" scopes={scopes.status === 'ready' ? scopes.value : []} grantable={folders} />;
    if (page.kind === 'passwords') {
      return <PasswordsPage organisation={org} organisationName={organisation.displayName} mode="admin" />;
    }
    if (page.kind === 'ai' || page.kind === 'ai-rules') {
      return (
        <AiPanel
          key={page.kind}
          view={page.kind === 'ai' ? 'connections' : 'rules'}
          organisationId={org}
          organisationName={organisation.displayName}
          folders={scopes.status === 'ready' ? scopes.value : []}
          onOpenRules={aiOnly || !organisationSteward ? undefined : () => go({ kind: 'ai-rules' })}
          onOpenConnections={() => go({ kind: 'ai' })}
        />
      );
    }
    if (page.kind === 'folders') {
      return (
        <FoldersPanel
          organisationName={organisation.displayName}
          scopes={scopes}
          onCreateScope={onCreateScope}
          scopeForm={scopeForm}
          onSetPlace={onSetPlace}
          estate={estate}
          planApproval={{
            rules: planRules,
            onSet: async (scopeId, kind, required) => {
              await (kind === 'approval' ? setRule : setStop)(org, scopeId, required);
              setPlanRules(await fetchRules(org));
            },
            onFreeze: async (scopeId, freeze) => {
              await setFreeze(org, scopeId, freeze);
              setPlanRules(await fetchRules(org));
            },
            onEndFreeze: async (scopeId, id) => {
              await endFreeze(org, scopeId, id);
              setPlanRules(await fetchRules(org));
            },
          }}
          trailReading={{
            narrowed: trailRules,
            onSet: async (scopeId, on) => {
              await saveTrailReading(org, scopeId, on);
              setTrailRules(await fetchTrailRules(org));
            },
          }}
        />
      );
    }
    if (page.kind === 'invite') {
      return (
        <InviteForm
          folders={folders}
          organisationName={organisation.displayName}
          busy={busy}
          error={error}
          onCancel={() => go({ kind: 'people' })}
          onSubmit={(request) =>
            void act(async () => {
              const { issued, added, notAddedBecause } = await addPerson(org, request);
              const label = request.scopeId === null ? organisation.displayName : (folders.find((f) => f.scopeId === request.scopeId)?.displayName ?? '');
              setPage({
                kind: 'link',
                issued,
                name: request.name,
                access: accessWords(request.capability as Asked, request.scopeId, label),
                added,
                notAddedBecause,
              });
              reload();
            })
          }
        />
      );
    }
    if (page.kind === 'link') {
      return (
        <LinkCard
          invitation={page.issued}
          name={page.name}
          access={page.access}
          added={page.added}
          notAddedBecause={page.notAddedBecause}
          origin={typeof window === 'undefined' ? '' : window.location.origin}
          onDone={() => go({ kind: 'people' })}
          onAnother={() => go({ kind: 'invite' })}
        />
      );
    }
    if (page.kind === 'browsers') {
      const list = people.status === 'ready' ? people.value.people : [];
      return (
        <BrowsersPage
          key={page.account ?? 'all'}
          organisation={org}
          people={list}
          account={page.account ?? null}
          onBack={page.account ? () => go({ kind: 'person', account: page.account as string }) : undefined}
        />
      );
    }
    if (page.kind === 'waiting') {
      if (waiting.status === 'loading') return <p className="home__muted">Loading…</p>;
      if (waiting.status === 'error') {
        return (
          <section className="org-page">
            <PageHeader title="Waiting for you" />
            <p className="home__error" role="alert" data-testid="waiting-refused">
              {waiting.message}
            </p>
          </section>
        );
      }
      return (
        <WaitingPanel
          waiting={waiting.value}
          folders={folders}
          organisationName={organisation.displayName}
          describeError={describeError}
          onPropose={(rows, expiry) => proposeConfirm(org, rows, expiry)}
          onSign={signAndConfirm}
          onRefuse={(id) => refuseInvitation(org, id)}
          onApprove={(item) => secondSteward(org, item)}
          onChanged={reload}
        />
      );
    }
    if (page.kind === 'person') {
      if (people.status !== 'ready') return peopleView();
      const person = people.value.people.find((p) => p.account === page.account);
      if (!person) return peopleView();
      return (
        <PersonPage
          person={person}
          folders={folders}
          busy={busy}
          error={error}
          notice={notice}
          onBack={() => go({ kind: 'people' })}
          onOpenWaiting={() => go({ kind: 'waiting' })}
          purchases={
            person.state === 'active' && organisationSteward ? (
              <PersonPurchases
                key={person.account}
                organisation={org}
                account={person.account}
                name={person.name}
                steward={wholeSteward(person, Date.now() / 1000)}
                onOpenAccess={onOpenPurchaseAccess}
              />
            ) : undefined
          }
          throughTeams={person.state === 'active' ? <ThroughTeams organisation={org} account={person.account} scopes={scopes.status === 'ready' ? scopes.value : []} /> : undefined}
          browsers={
            person.state === 'active' && organisationSteward && !person.you ? (
              <div className="org-box" data-testid="person-browsers">
                <div className="home__label">Signed-in browsers</div>
                <p className="org-note">The browsers {person.name} has used here, and signing them out of one or all.</p>
                <div className="org-actions">
                  <button type="button" className="btn" onClick={() => go({ kind: 'browsers', account: person.account })}>
                    See their browsers
                  </button>
                </div>
              </div>
            ) : undefined
          }
          onRemove={(row: AccessRow) =>
            void act(async () => {
              const result = await removeAccess(org, row);
              setNotice(
                result.delayed && result.takesEffectAtUnix !== null
                  ? `Signed. This steward keeps their access until ${dateTimeLabel(result.takesEffectAtUnix)}, 24 hours after you signed.`
                  : 'Removed and signed. It is in the organisation’s history.',
              );
              reload();
            })
          }
          onSetTyping={
            organisationSteward
              ? (on) =>
                void act(async () => {
                  await setTypeItYourself(org, person.account, on);
                  setNotice(
                    on
                      ? `On. Commands are shown to ${person.name} to be typed. It is in the organisation’s history.`
                      : `Off. ${person.name} gets copy buttons on commands again. It is in the organisation’s history.`,
                  );
                  reload();
                })
              : undefined
          }
          termixOffForEveryone={people.value.termixOff}
          onSetTermix={
            organisationSteward && people.value.termix
              ? (off) =>
                  void act(async () => {
                    await setTermixOff(org, person.account, off);
                    setNotice(off ? `Termix is off for ${person.name}. It is in the organisation’s history.` : `Termix is on again for ${person.name}. It is in the organisation’s history.`);
                    reload();
                  })
              : undefined
          }
          organisationName={organisation.displayName}
          soleStewardAt={(scopeId) => soleStewardAt(people.value.people, scopeId)}
          wholeOrganisation={organisationSteward}
          onGive={(capability, scopeId, sole) =>
            void act(async () => {
              if (capability === 'steward') {
                const made = await makeSteward(org, scopeId, person.account, sole);
                setNotice(
                  made.needsSecond
                    ? `Signed. ${person.name} becomes a Steward once another Steward approves it in Waiting for you.`
                    : `Signed. ${person.name} becomes a Steward on ${dateTimeLabel(made.effectiveFromUnix)}, 24 hours from now.`,
                );
              } else if (scopeId !== null) {
                await shareWith(org, scopeId, person.account, capability);
                setNotice('Signed. They have that access now.');
              }
              reload();
            })
          }
          onWithdraw={() =>
            void act(async () => {
              if (person.invitation) await cancelInvitation(org, person.invitation);
              setPage({ kind: 'people' });
              reload();
            })
          }
        />
      );
    }
    return peopleView();
  }

  const current = page.kind === 'person' || page.kind === 'invite' || page.kind === 'link' ? 'people' : page.kind;


  if (aiOnly) {
    return (
      <div className="org">
        <div className="org__body">{content()}</div>
      </div>
    );
  }

  return (
    <div className="org">
      <SideRail<StewardPage>
        label="Steward"
        current={current as StewardPage}
        onSelect={(next) => go({ kind: next })}
        groups={shownRail({ waitingReady, organisationSteward }).map((group) => ({
          heading: group.heading,
          items: group.entries.map((entry) => ({
            key: entry.page,
            label: entry.page === 'waiting' && needs > 0 ? `${entry.label} (${needs})` : entry.label,
            mark: entry.notFinished ? <NotFinishedMark /> : undefined,
            testId: entry.page === 'people' || entry.page === 'folders' ? undefined : `rail-${entry.page}`,
          })),
        }))}
      />
      <div className="org__body">
        <p className="home__muted" data-testid="steward-line">
          For whoever looks after this organisation: people, folders, passwords.
        </p>
        {content()}
      </div>
    </div>
  );
}

