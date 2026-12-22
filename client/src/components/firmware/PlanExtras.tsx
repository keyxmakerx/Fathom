// What a firmware upgrade plan adds to the plan panel (mockup r14-b3): the devices with
// "running to target", and the one-time link for the image. The panel is a narrow dock, so these sit
// under the steps rather than beside them. The link is held here, in memory, for the life of the open
// plan: it is never written to the design, it works once, and it ends in 15 minutes.

import { createContext, useContext, useEffect, useState, type ReactNode } from 'react';

import type { FetchLink, SshAccess, SshGrant } from '../../api/firmware';
import { chosenFor, deviceFirmware } from '../../document/firmware';
import type { Document } from '../../document/model';
import type { Plan, PlanStep } from '../../document/plans';
import { CommandToType, TypeItYourselfNote } from '../typing/CommandToType';
import { useTypeItYourself } from '../typing/typeItYourself';
import { FirmwareContext } from './context';
import { HowItGetsThere } from './ByHand';
import { FirmwareActivityList } from './Activity';
import { SshAccessBox } from './SshAccessBox';
import { SshLiveList } from './SshLiveList';
import { linkWarnings, warningCodes, type LinkWarning } from './linkWarnings';
import { addressesOf, grantsWhileDoing, parseSources, sourcesFor, type TypedSources } from './linkSources';
import { CommandNotes, CopyButton, LinkSources, LinkWarnings, copyText } from './parts';
import { FETCH_STEP_TITLE, LINK_PLACEHOLDER, commandWithLink, maskedLink, stepTitle, upgradeGroups, type UpgradeGroup } from './upgradePlan';
import './firmware.css';

interface LinkState {
  groups: UpgradeGroup[];
  /** The image each fetch step's devices are chosen for, by step id; null when Fathom has none. */
  imageOf(stepId: string): string | null;
  /** What looks wrong about sending that image to that step's devices (`linkWarnings`). */
  warningsOf(stepId: string): LinkWarning[];
  links: Readonly<Record<string, FetchLink>>;
  busy: boolean;
  error: string | null;
  /**
   * A link for this image. When `warnings` are not yet passed for it, shows them instead and
   * gives null; "Get the link anyway" then gets one with their codes, which the server records.
   */
  issue(imageId: string | null, warnings?: readonly LinkWarning[]): Promise<FetchLink | null>;
  /** The addresses links from this plan may be fetched from, as typed; prefilled from its devices. */
  sources: string;
  setSources(text: string): void;
  /** Why the list cannot be used, once a link was asked for with it. */
  sourcesProblem: string | null;
  /** The SCP/SFTP add-on, when it is set up; null while that is read. */
  ssh: SshAccess | null;
  sshTick: number;
  /** The access just given for each image: held here until the person says they have copied it, never stored. */
  sshGrants: Readonly<Record<string, SshGrant>>;
  /** Gives SCP/SFTP access to this image from the list above; the password lands in `sshGrants`. */
  issueSsh(imageId: string | null): Promise<void>;
  dropSsh(imageId: string): void;
  /** The warnings waiting for an answer, and for which image. */
  pending: { imageId: string; warnings: readonly LinkWarning[] } | null;
  anyway(): Promise<void>;
  back(): void;
}

const LinkScope = createContext<LinkState | null>(null);

/** The image a group's devices are chosen for: the first that has a model target naming one. */
function imageOfGroup(doc: Document, g: UpgradeGroup): string | null {
  for (const id of g.deviceIds) {
    const d = deviceFirmware(doc, id);
    const t = d ? chosenFor(doc, d)?.target : null;
    if (t && t.image !== '') return t.image;
  }
  return null;
}

/**
 * Gives a firmware upgrade plan's panel its links, one image per fetch step, so a plan that holds
 * two models' upgrades gets each model's image. A plan is a firmware plan by its steps, not its name.
 */
export function UpgradeLinkScope({ plan, children }: { plan: Plan; children: ReactNode }) {
  const api = useContext(FirmwareContext);
  const [links, setLinks] = useState<Record<string, FetchLink>>({});
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [pending, setPending] = useState<LinkState['pending']>(null);
  const [passed, setPassed] = useState<Readonly<Record<string, readonly string[]>>>({});
  const groups = upgradeGroups(plan);
  // Prefilled once from the plan's devices; after that it is the person's.
  const [typed, setTyped] = useState<TypedSources | null>(null);
  const [sshGrants, setSshGrants] = useState<Record<string, SshGrant>>({});
  // How many times access was given or dropped here: the Steward's list reads again when it changes.
  const [sshTick, setSshTick] = useState(0);
  // The password is shown while the maintenance is under way and not after: Done (or any other end of the
  // 'doing' stage) takes it off the page (review, UI note).
  useEffect(() => {
    if (plan.stage !== 'doing') setSshGrants({});
  }, [plan.stage]);
  const [sourcesProblem, setSourcesProblem] = useState<string | null>(null);
  if (!api || groups.length === 0) return <>{children}</>;
  const fromDevices = addressesOf(groups.flatMap((g) => g.deviceIds.flatMap((id) => deviceFirmware(api.doc, id) ?? []).map((d) => d.managementAddress))).join(', ');
  const sourcesText = sourcesFor(typed, plan.id, fromDevices);
  const byStep = new Map(groups.flatMap((g) => (g.fetchStep ? [[g.fetchStep.id, imageOfGroup(api.doc, g)] as const] : [])));
  const get = async (imageId: string, codes: readonly string[]): Promise<FetchLink | null> => {
    const read = parseSources(sourcesText);
    if ('problem' in read) {
      setSourcesProblem(read.problem);
      return null;
    }
    setSourcesProblem(null);
    setBusy(true);
    setError(null);
    const got = await api.issueLink(imageId, read.list, codes, plan.id);
    setBusy(false);
    if ('refused' in got) {
      setError(got.refused);
      return null;
    }
    setLinks((l) => ({ ...l, [imageId]: got }));
    return got;
  };
  const state: LinkState = {
    groups,
    imageOf: (stepId) => byStep.get(stepId) ?? null,
    warningsOf: (stepId) => {
      const imageId = byStep.get(stepId);
      const image = imageId ? api.server.images.find((i) => i.imageId === imageId) : undefined;
      const group = groups.find((g) => g.fetchStep?.id === stepId);
      if (!image || !group) return [];
      return linkWarnings(api.doc, image, group.deviceIds.flatMap((id) => deviceFirmware(api.doc, id) ?? []));
    },
    links,
    busy,
    error,
    sources: sourcesText,
    setSources: (t) => {
      setTyped({ planId: plan.id, text: t });
      setSourcesProblem(null);
    },
    sourcesProblem,
    pending,
    ssh: api.ssh,
    sshTick,
    sshGrants: grantsWhileDoing(plan.stage, sshGrants),
    issueSsh: async (imageId) => {
      if (imageId === null) {
        setError("This model's chosen version has no image in Fathom. Upload one, then choose it.");
        return;
      }
      const read = parseSources(sourcesText);
      if ('problem' in read) {
        setSourcesProblem(read.problem);
        return;
      }
      setSourcesProblem(null);
      setBusy(true);
      setError(null);
      const got = await api.issueSsh(imageId, read.list, plan.id);
      setBusy(false);
      if ('refused' in got) {
        setError(got.refused);
        return;
      }
      setSshGrants((g) => ({ ...g, [imageId]: got }));
      setSshTick((n) => n + 1);
    },
    dropSsh: (imageId) =>
      setSshGrants((g) => {
        const { [imageId]: _gone, ...rest } = g;
        return rest;
      }),
    issue: async (imageId, warnings = []) => {
      if (imageId === null) {
        setError("This model's chosen version has no image in Fathom. Upload one, then choose it.");
        return null;
      }
      const codes = warningCodes(warnings);
      const seen = passed[imageId] ?? [];
      if (codes.some((c) => !seen.includes(c))) {
        setPending({ imageId, warnings });
        return null;
      }
      return get(imageId, codes);
    },
    anyway: async () => {
      if (pending === null) return;
      const codes = warningCodes(pending.warnings);
      setPassed((p) => ({ ...p, [pending.imageId]: codes }));
      setPending(null);
      await get(pending.imageId, codes);
    },
    back: () => setPending(null),
  };
  return <LinkScope.Provider value={state}>{children}</LinkScope.Provider>;
}

/**
 * Copy command on a step that has commands. The fetch step's copy has the real link in it, and the
 * fetch step also offers the same job by hand from Windows or Linux.
 */
export function StepCopy({ step }: { step: PlanStep }) {
  const api = useContext(FirmwareContext);
  const scope = useContext(LinkScope);
  if (!scope) return null;
  const imageId = scope.imageOf(step.id);
  const copy = step.after === '' ? null : <CommandCopy step={step} scope={scope} imageId={imageId} />;
  if (stepTitle(step.change) !== FETCH_STEP_TITLE) return copy;
  const byHand = api?.server.images.find((i) => i.imageId === imageId)?.commands?.byHand;
  return <HowItGetsThere byHand={byHand}>{copy}</HowItGetsThere>;
}

function CommandCopy({ step, scope, imageId }: { step: PlanStep; scope: LinkState; imageId: string | null }) {
  const [said, setSaid] = useState<string | null>(null);
  const typing = useTypeItYourself();
  const needsLink = step.after.includes(LINK_PLACEHOLDER);
  if (typing) {
    // Shown to be typed. The link part stays a placeholder: the link has its own Copy link below.
    return (
      <div className="plans-step__actions" data-testid="plans-step-typed">
        <TypeItYourselfNote />
        <CommandToType command={step.after} />
        {needsLink ? <span className="plans-note">Get the one-time link below, copy it, and put it where the link part is.</span> : null}
      </div>
    );
  }
  return (
    <p className="plans-step__actions">
      <button
        type="button"
        className="btn"
        disabled={scope.busy}
        onClick={async () => {
          let text = step.after;
          if (needsLink) {
            // A fresh link on every copy: each works once, and a plan can cover several devices.
            const link = await scope.issue(imageId, scope.warningsOf(step.id));
            if (link === null) return;
            text = commandWithLink(step.after, link.url);
          }
          setSaid((await copyText(text)) ? 'Copied' : 'Select and copy it by hand');
          window.setTimeout(() => setSaid(null), 2500);
        }}
      >
        {said ?? 'Copy command'}
      </button>
      {needsLink ? <span className="plans-note"> Each copy gets a new one-time link: copy once per device.</span> : null}
    </p>
  );
}

/**
 * What the plan panel shows of firmware in each mode. Before the day (plan) and on it (do): the devices, the links
 * and the SCP/SFTP list. After Done (record) and after a call-off (off): ONLY the SCP/SFTP list, which shows nothing
 * unless some grant is not fully ended, so "still ending" and "failed" stay visible, with Try again (round 6 review).
 */
export type PlanPanelMode = 'plan' | 'do' | 'record' | 'off';
export function firmwareSectionFor(mode: PlanPanelMode): 'full' | 'ending-only' {
  return mode === 'plan' || mode === 'do' ? 'full' : 'ending-only';
}

export function FirmwareStillEnding({ plan, refreshKey }: { plan: Plan; refreshKey: number }) {
  // `refreshKey` moves when Done (or a call-off) has closed the window, so the list is read AGAIN after the close
  // and shows what the close left: access "still ending" is not the "End now" the first read showed (round 7 review).
  return <SshLiveList planId={plan.id} refreshKey={refreshKey} />;
}

export function FirmwarePlanExtras({ plan }: { plan: Plan }) {
  const api = useContext(FirmwareContext);
  const scope = useContext(LinkScope);
  if (!api || !scope) return null;
  const lines = scope.groups.flatMap((g) => g.deviceIds.flatMap((id) => deviceFirmware(api.doc, id) ?? []).map((d) => ({ d, version: g.version })));
  const fetches = scope.groups.filter((g) => g.fetchStep !== null);
  return (
    <div data-testid="plans-firmware">
      <h3 className="plans-label">Devices · {lines.length}</h3>
      <ul className="fw-plan__devices">
        {lines.map(({ d, version }) => (
          <li key={`${d.deviceId}:${version}`}>
            <span>{d.hostname || 'unnamed'}</span>
            <span className="fw-mono fw-muted">
              {d.osVersion || 'unknown'} → {version}
            </span>
          </li>
        ))}
      </ul>
      {fetches.length > 0 && api.canStage ? <LinkSources value={scope.sources} onChange={scope.setSources} problem={scope.sourcesProblem} /> : null}
      {fetches.length === 0 ? null : api.canStage ? (
        fetches.map((g) => <GroupLink key={g.fetchStep!.id} group={g} scope={scope} plan={plan} />)
      ) : (
        <p className="plans-note">Someone who can stage firmware gets the one-time link on the day.</p>
      )}
      {api.isSteward ? (
        <FirmwareActivityList
          api={api}
          imageIds={fetches.flatMap((g) => scope.imageOf(g.fetchStep!.id) ?? [])}
          expected={new Set(lines.map(({ d }) => d.managementAddress).filter((a) => a !== ''))}
          title="Downloads and links for these images"
        />
      ) : null}
      {fetches.length > 0 ? <SshLiveList planId={plan.id} refreshKey={scope.sshTick} /> : null}
      {scope.pending ? <LinkWarnings warnings={scope.pending.warnings} busy={scope.busy} onAnyway={() => void scope.anyway()} onBack={scope.back} /> : null}
      {scope.error ? (
        <p className="plans-note" role="alert">
          {scope.error}
        </p>
      ) : null}
    </div>
  );
}

function GroupLink({ group, scope, plan }: { group: UpgradeGroup; scope: LinkState; plan: Plan }) {
  const api = useContext(FirmwareContext)!;
  const imageId = scope.imageOf(group.fetchStep!.id);
  const link = imageId ? scope.links[imageId] : undefined;
  const devices = group.deviceIds.flatMap((id) => deviceFirmware(api.doc, id) ?? []);
  const first = devices[0];
  const many = upgradeGroups(plan).filter((g) => g.fetchStep !== null).length > 1;
  const whose = devices.length === 1 && first ? ` for ${first.hostname || 'the device'}` : many ? ` for ${group.version}` : '';
  return (
    <>
      <h3 className="plans-label">One-time link{whose}</h3>
      {link ? (
        <div className="fw-link-box">
          <div className="fw-link-box__url">{maskedLink(link.url)}</div>
          <div className="fw-link-box__row">
            <CopyButton text={link.url} label="Copy link" className="btn" />
            <button type="button" className="btn" disabled={scope.busy} onClick={() => void scope.issue(imageId, scope.warningsOf(group.fetchStep!.id))}>
              Get another
            </button>
          </div>
          {link.allowedSources.length > 0 ? (
            <p className="plans-note" data-testid="fw-link-from">
              Works only from <span className="plans-mono">{link.allowedSources.join(', ')}</span>.
            </p>
          ) : null}
          <p className="plans-note">
            Works once, then expires: 15 minutes.{devices.length > 1 ? ' Get another for each device.' : ''} Fathom never logs in to the device.
          </p>
          <p className="plans-note">
            Expected SHA-256 <span className="plans-mono fw-hash">{link.sha256}</span>
          </p>
        </div>
      ) : (
        <p>
          <button type="button" className="btn" disabled={scope.busy || imageId === null} onClick={() => void scope.issue(imageId, scope.warningsOf(group.fetchStep!.id))}>
            {scope.busy ? 'Getting…' : 'Get a one-time link'}
          </button>
          <span className="plans-note"> {imageId === null ? "No image in Fathom for this model's chosen version." : 'Works once, then expires. Fathom never logs in to the device.'}</span>
        </p>
      )}
      {scope.ssh?.enabled && api.canStage ? (
        <SshAccessBox
          grant={imageId ? scope.sshGrants[imageId] : undefined}
          busy={scope.busy}
          disabled={imageId === null}
          hostKey={scope.ssh.hostKeySha256}
          onGet={() => void scope.issueSsh(imageId)}
          onDone={() => imageId && scope.dropSsh(imageId)}
        />
      ) : null}
      <CommandNotes commands={api.server.images.find((i) => i.imageId === imageId)?.commands} />
    </>
  );
}

/**
 * The image's own hash for a hash check step (ADR-0080 decision 5), when Fathom holds the image the
 * step's devices are chosen for: its SHA-512 for a SHA-512 step, otherwise its SHA-256. Null when not.
 */
export function useImageHash(plan: Plan, step: PlanStep): string | null {
  const api = useContext(FirmwareContext);
  if (!api) return null;
  const groups = upgradeGroups(plan);
  const group = groups.find((g) => step.targets.length > 0 && step.targets.every((t) => g.deviceIds.includes(t))) ?? (groups.length === 1 ? groups[0] : undefined);
  const imageId = group ? imageOfGroup(api.doc, group) : null;
  const image = imageId ? api.server.images.find((i) => i.imageId === imageId) : undefined;
  if (!image) return null;
  return /SHA-512/.test(stepTitle(step.change)) ? image.sha512 : image.sha256;
}
