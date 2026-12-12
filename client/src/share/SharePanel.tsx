import { useCallback, useEffect, useState } from 'react';

import { addPerson, describeError, type Asked, type IssuedInvitation } from '../api/invitations';
import { fetchAccess, setShare } from '../api/share';
import type { AccessPerson, ShareChoice, Standing } from '../api/share';
import { InviteForm, LinkCard } from '../components/organisation/InvitePanel';
import { accessWords } from '../components/organisation/model';
import { useGhostRef } from '../components/shell/ghost';
import { ViewLinkSection } from './ViewLinkSection';
import '../components/organisation/organisation.css';
import './share.css';
import { CloseButton } from '../components/ui/NavButtons';

const LABEL: Record<'steward' | 'firmware' | 'draw' | 'read', string> = { steward: 'Steward', firmware: 'Firmware', draw: 'Draw', read: 'Read' };

/** The select's value for a person, or `null` when this panel does not set it
 * (a steward, you, or a standing that comes from above this scope). */
export function choiceFor(person: AccessPerson): ShareChoice | null {
  if (person.you || person.standing === 'steward' || person.inherited) return null;
  return person.standing === 'read' || person.standing === 'draw' || person.standing === 'firmware' ? person.standing : 'none';
}

function standingText(standing: Standing, inherited: boolean): string {
  if (standing == null) return 'No access';
  return inherited && standing !== 'steward' ? `${LABEL[standing]} · inherited` : LABEL[standing];
}

export interface AccessTableProps {
  people: AccessPerson[];
  busy: string | null;
  onChoose: (person: AccessPerson, choice: ShareChoice) => void;
}

/** PERSON / CAN, one row each. */
export function AccessTable({ people, busy, onChoose }: AccessTableProps) {
  return (
    <table className="share-panel__table">
      <thead>
        <tr>
          <th>Person</th>
          <th>Can</th>
        </tr>
      </thead>
      <tbody>
        {people.map((person) => {
          const choice = choiceFor(person);
          return (
            <tr key={person.account}>
              <td>
                {person.name || person.email}
                {person.you ? ' · you' : ''}
              </td>
              <td>
                {choice == null ? (
                  standingText(person.standing, person.inherited)
                ) : (
                  <select
                    value={choice}
                    disabled={busy != null}
                    aria-label={`What ${person.name || person.email} can do`}
                    onChange={(e) => onChoose(person, e.target.value as ShareChoice)}
                  >
                    <option value="none">No access</option>
                    <option value="read">View</option>
                    <option value="draw">Draw</option>
                    <option value="firmware">Firmware</option>
                  </select>
                )}
              </td>
            </tr>
          );
        })}
      </tbody>
    </table>
  );
}

export interface SharePanelProps {
  organisationId: string;
  scopeId: string;
  /** The design this was opened from: Share then offers a view link of it (#50). */
  designId?: string;
  /** The scope's name, e.g. "Office network". */
  title: string;
  onClose: () => void;
  /** Draw with Invite someone new open (a render-test seam). */
  invitingFirst?: boolean;
}

/** What Invite someone new made: the link card's facts. */
interface Invited {
  issued: IssuedInvitation;
  name: string;
  access: string;
  added: boolean;
  notAddedBecause: string | null;
}

/** Share a scope with people already in the organisation. Stewards only; the
 * server decides, this just doesn't offer it to anyone else. */
export function SharePanel({ organisationId, scopeId, designId, title, onClose, invitingFirst = false }: SharePanelProps) {
  // Sign-off ui-r1-rules: making or changing something is a form in place or a centred dialog; Share is a dialog.
  const scrimRef = useGhostRef<HTMLDivElement>();
  const [people, setPeople] = useState<AccessPerson[] | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  const [inviting, setInviting] = useState<'closed' | 'form' | Invited>(invitingFirst ? 'form' : 'closed');
  const [inviteError, setInviteError] = useState<string | null>(null);

  const load = useCallback(async () => {
    try {
      setPeople(await fetchAccess(organisationId, scopeId));
    } catch (e) {
      setProblem(e instanceof Error ? e.message : 'Could not load who can see this.');
    }
  }, [organisationId, scopeId]);

  useEffect(() => {
    void load();
  }, [load]);

  useEffect(() => {
    function onKeyDown(event: KeyboardEvent) {
      if (event.key === 'Escape') {
        event.stopPropagation();
        onClose();
      }
    }
    document.addEventListener('keydown', onKeyDown, true);
    return () => document.removeEventListener('keydown', onKeyDown, true);
  }, [onClose]);

  // #50 outside invites (Sign-offs pick A): someone not in the organisation is added as a
  // member with View, Draw or Firmware on this folder only, through the same add-person flow
  // as Steward › People, and gets a one-time link.
  async function invite(request: { name: string; email: string; capability: Asked; scopeId: string | null; mail: boolean }) {
    setBusy('invite');
    setInviteError(null);
    try {
      const { issued, added, notAddedBecause } = await addPerson(organisationId, { ...request, scopeId });
      setInviting({ issued, name: request.name, access: accessWords(request.capability, scopeId, title), added, notAddedBecause });
      await load();
    } catch (e) {
      setInviteError(describeError(e));
    }
    setBusy(null);
  }

  async function choose(person: AccessPerson, choice: ShareChoice) {
    setBusy(person.account);
    setProblem(null);
    try {
      await setShare(organisationId, scopeId, person, choice);
    } catch (e) {
      setProblem(e instanceof Error ? e.message : 'That did not go through.');
    }
    await load();
    setBusy(null);
  }

  return (
    <div ref={scrimRef} className="float-scrim" onPointerDown={(e) => e.target === e.currentTarget && onClose()}>
    <div className="share-panel" role="dialog" aria-modal="true" aria-label={`Share ${title}`} data-testid="share-panel">
      <div className="share-panel__head">
        <span>Share {title}</span>
        <CloseButton className="share-panel__close" what="Share" onClick={onClose} />
      </div>
      {people == null ? (
        <p className="share-panel__note">{problem ?? 'Loading…'}</p>
      ) : (
        <AccessTable people={people} busy={busy} onChoose={(p, c) => void choose(p, c)} />
      )}
      {people != null && problem != null && (
        <p className="share-panel__problem" role="alert">
          {problem}
        </p>
      )}
      <p className="share-panel__note">
        Read: see everything, change nothing. Draw: edit. Firmware: edit, and also upload firmware and make its one-time links.
      </p>
      {inviting === 'closed' && (
        <button type="button" className="share-panel__invite" data-testid="share-invite" onClick={() => setInviting('form')}>
          Invite someone new
        </button>
      )}
      {inviting === 'form' && (
        <InviteForm
          oneFolder
          title={`Invite someone new to ${title}`}
          folders={[{ scopeId, parentScopeId: null, kind: '', displayName: title, depth: 0, path: '', capability: 'steward' }]}
          organisationName=""
          busy={busy === 'invite'}
          error={inviteError}
          onCancel={() => setInviting('closed')}
          onSubmit={(request) => void invite(request)}
        />
      )}
      {typeof inviting === 'object' && (
        <LinkCard
          invitation={inviting.issued}
          name={inviting.name}
          access={inviting.access}
          added={inviting.added}
          notAddedBecause={inviting.notAddedBecause}
          origin={typeof window === 'undefined' ? '' : window.location.origin}
          onDone={() => setInviting('closed')}
          onAnother={() => setInviting('form')}
        />
      )}
      <p className="share-panel__note">They&rsquo;ll see everything inside this, and keep access until you remove them.</p>
      {designId != null && <ViewLinkSection organisationId={organisationId} designId={designId} />}
    </div>
    </div>
  );
}
