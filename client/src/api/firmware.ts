// Firmware staging (ADR-0045, crates/fathom-server/src/firmware.rs). Five routes, and the client
// never connects to a device: it declares an image, sends its bytes, reads back what is staged, and
// asks for a one-time link a switch can fetch from. The bytes never pass through memory here: the
// browser reads the File as it sends it.
//
// When the server runs without firmware (FATHOM_FIRMWARE=off, or an image from before 2026-11-01) these routes are not
// mounted and a list answers 404 with no body; `listFirmware` turns that into `FirmwareOff`.

import { concatBytes, lp, u64LE, utf8 } from '../crypto/bytes';
import { ApiRefusal } from './errors';
import { body as canonicalBody } from './fieldDefinitions';
import { signedFetch } from './signedFetch';

/** `HEADER_UPLOAD_TOKEN` in firmware.rs; the declaration names it too, and that wins. */
const FALLBACK_TOKEN_HEADER = 'fathom-firmware-upload-token';

export class FirmwareOff extends Error {
  constructor() {
    super('Firmware is off on this server.');
    this.name = 'FirmwareOff';
  }
}

export type ImageState = 'declared' | 'staged' | 'failed' | string;

export interface FirmwareStep {
  order: number;
  step: string;
  command: string;
  note: string;
}

/** What the device can compute, and what to compare it with (firmware_commands.rs). */
export interface DeviceHash {
  /** `sha256` where Fathom's hash is comparable; `sha512` on IOS XE. */
  algorithm: string;
  /** `expected_sha256`, `expected_sha512` (Fathom's own, when it has one), or `vendor_published_sha512`. */
  comparesWith: string;
}

/** One step of getting the file there by hand (firmware_by_hand.rs). An empty command is done by hand. */
export interface ByHandStep {
  order: number;
  /** Where it is typed. */
  at: 'computer' | 'device';
  step: string;
  command: string;
  /** Why, with the source it came from. */
  note: string;
}

/** One way the file can travel by hand: over SSH, on a USB stick, or by TFTP. */
export interface ByHandWay {
  /** `scp`, `usb` or `tftp`. */
  way: string;
  label: string;
  /** Shown above the steps; TFTP's says why it is the old way. */
  warning: string | null;
  windows: ByHandStep[];
  linux: ByHandStep[];
}

/** The same upgrade without Fathom: the ways that replace the device pulling the image. */
export interface ByHand {
  ways: ByHandWay[];
  sourcedNote: string;
  couldNotEstablish: string[];
}

export interface FirmwareCommands {
  expectedSha256: string;
  devicePath: string;
  steps: FirmwareStep[];
  sourcedNote: string;
  /** `none` when no steps are written for the platform. */
  sourced: string;
  platform: string | null;
  /** `junos`, `ios-xe`, `nx-os`, `eos`, or `unknown`. */
  family: string;
  /** What the vendor's pages did not settle; shown, never papered over. */
  couldNotEstablish: string[];
  deviceHash: DeviceHash;
  /** Null for a platform with no steps, and from a server that does not write them yet. */
  byHand: ByHand | null;
}

export interface FirmwareImage {
  imageId: string;
  filename: string;
  byteLength: number;
  state: ImageState;
  failedReason: string | null;
  createdAtUnix: number;
  stagedAtUnix: number | null;
  /** The hash Fathom computed over the bytes it holds, or null before they arrived. */
  sha256: string | null;
  /** Also computed, never declared. Null before the bytes arrived, and for an image staged
   *  before the server worked one out, until its first weekly re-check. */
  sha512: string | null;
  /** Also computed. **Protects nothing**: MD5 is broken, so a match with a vendor's MD5 only
   *  rules out a damaged download. Null where the server worked none out. */
  md5: string | null;
  /** When the server last hashed the stored file again; null from a server that does not re-check. */
  lastCheckedAtUnix: number | null;
  /** When a re-check first found the stored file changed or gone. Such an image is never sent. */
  changedAtUnix: number | null;
  /** When a steward retired it: the file is deleted and this record stays. */
  retiredAtUnix: number | null;
  /** What the person said it is for; absent from a server that does not carry them yet. */
  platform: string | null;
  version: string | null;
  /** The catalogue models it is for; empty from a server that does not carry them yet. */
  models: string[];
  commands: FirmwareCommands | null;
}

export interface FetchLink {
  imageId: string;
  filename: string;
  sha256: string;
  url: string;
  expiresAtUnix: number;
  /** The addresses it works from, as the server read them. */
  allowedSources: string[];
  commands: FirmwareCommands | null;
}

const base = (organisationId: string) => `/organisations/${encodeURIComponent(organisationId)}`;
const scopePath = (organisationId: string, scopeId: string) => `${base(organisationId)}/scopes/${encodeURIComponent(scopeId)}/firmware`;

function json(bytes: Uint8Array, what: string): unknown {
  try {
    return JSON.parse(new TextDecoder().decode(bytes));
  } catch {
    throw new Error(`malformed firmware response: ${what} is not JSON`);
  }
}

function obj(v: unknown, what: string): Record<string, unknown> {
  if (typeof v !== 'object' || v === null || Array.isArray(v)) throw new Error(`malformed firmware response: ${what} is not an object`);
  return v as Record<string, unknown>;
}

function strField(o: Record<string, unknown>, key: string, what: string): string {
  const v = o[key];
  if (typeof v !== 'string') throw new Error(`malformed firmware response: ${what} has no ${key}`);
  return v;
}

function numField(o: Record<string, unknown>, key: string, what: string): number {
  const v = o[key];
  if (typeof v !== 'number') throw new Error(`malformed firmware response: ${what} has no ${key}`);
  return v;
}

const optStr = (o: Record<string, unknown>, key: string): string | null => (typeof o[key] === 'string' && o[key] !== '' ? (o[key] as string) : null);
const optNum = (o: Record<string, unknown>, key: string): number | null => (typeof o[key] === 'number' ? (o[key] as number) : null);

const strings = (v: unknown): string[] => (Array.isArray(v) ? v.filter((m): m is string => typeof m === 'string' && m !== '') : []);

function parseByHand(v: unknown): ByHand | null {
  if (typeof v !== 'object' || v === null || Array.isArray(v)) return null;
  const o = v as Record<string, unknown>;
  const steps = (list: unknown, os: string): ByHandStep[] =>
    (Array.isArray(list) ? list : []).map((s, i) => {
      const r = obj(s, `${os} step ${i}`);
      return {
        order: optNum(r, 'order') ?? i + 1,
        at: r.at === 'device' ? 'device' : 'computer',
        step: strField(r, 'step', `${os} step ${i}`),
        command: typeof r.command === 'string' ? r.command : '',
        note: typeof r.note === 'string' ? r.note : '',
      };
    });
  const ways = (Array.isArray(o.ways) ? o.ways : [])
    .map((w, i): ByHandWay => {
      const r = obj(w, `way ${i}`);
      const way = strField(r, 'way', `way ${i}`);
      return { way, label: typeof r.label === 'string' && r.label !== '' ? r.label : way, warning: optStr(r, 'warning'), windows: steps(r.windows, `${way} windows`), linux: steps(r.linux, `${way} linux`) };
    })
    .filter((w) => w.windows.length > 0 || w.linux.length > 0);
  if (ways.length === 0) return null;
  return { ways, sourcedNote: typeof o.sourced_note === 'string' ? o.sourced_note : '', couldNotEstablish: strings(o.could_not_establish) };
}

function parseCommands(v: unknown): FirmwareCommands | null {
  if (v === null || v === undefined) return null;
  const o = obj(v, 'commands');
  const steps = Array.isArray(o.steps) ? o.steps : [];
  const dh = typeof o.device_hash === 'object' && o.device_hash !== null && !Array.isArray(o.device_hash) ? (o.device_hash as Record<string, unknown>) : {};
  return {
    expectedSha256: typeof o.expected_sha256 === 'string' ? o.expected_sha256 : '',
    devicePath: typeof o.device_path === 'string' ? o.device_path : '',
    sourcedNote: typeof o.sourced_note === 'string' ? o.sourced_note : '',
    sourced: typeof o.sourced === 'string' ? o.sourced : '',
    platform: optStr(o, 'platform'),
    family: typeof o.family === 'string' ? o.family : '',
    couldNotEstablish: Array.isArray(o.could_not_establish) ? o.could_not_establish.filter((m): m is string => typeof m === 'string' && m !== '') : [],
    deviceHash: {
      algorithm: typeof dh.algorithm === 'string' && dh.algorithm !== '' ? dh.algorithm : 'sha256',
      comparesWith: typeof dh.compares_with === 'string' && dh.compares_with !== '' ? dh.compares_with : 'expected_sha256',
    },
    byHand: parseByHand(o.by_hand),
    steps: steps.map((s, i) => {
      const r = obj(s, `step ${i}`);
      return { order: optNum(r, 'order') ?? i + 1, step: strField(r, 'step', `step ${i}`), command: strField(r, 'command', `step ${i}`), note: typeof r.note === 'string' ? r.note : '' };
    }),
  };
}

export function parseImage(v: unknown, label = 'an image'): FirmwareImage {
  const o = obj(v, label);
  return {
    imageId: strField(o, 'image_id', label),
    filename: strField(o, 'filename', label),
    byteLength: numField(o, 'byte_length', label),
    state: strField(o, 'state', label),
    failedReason: optStr(o, 'failed_reason'),
    createdAtUnix: optNum(o, 'created_at_unix') ?? 0,
    stagedAtUnix: optNum(o, 'staged_at_unix'),
    sha256: optStr(o, 'sha256'),
    sha512: optStr(o, 'sha512'),
    md5: optStr(o, 'md5'),
    lastCheckedAtUnix: optNum(o, 'last_checked_at_unix'),
    changedAtUnix: optNum(o, 'changed_at_unix'),
    retiredAtUnix: optNum(o, 'retired_at_unix'),
    platform: optStr(o, 'platform'),
    version: optStr(o, 'version'),
    models: Array.isArray(o.models) ? o.models.filter((m): m is string => typeof m === 'string' && m !== '') : [],
    commands: parseCommands(o.commands),
  };
}

export function parseImages(bytes: Uint8Array): FirmwareImage[] {
  const parsed = bytes.length === 0 ? [] : json(bytes, 'the list');
  if (!Array.isArray(parsed)) throw new Error('malformed firmware response: the list is not an array');
  return parsed.map((e, i) => parseImage(e, `image ${i}`));
}

/** The images staged for a scope. Throws `FirmwareOff` when the server has firmware turned off. */
export async function listFirmware(organisationId: string, scopeId: string): Promise<FirmwareImage[]> {
  try {
    return parseImages(await signedFetch('GET', scopePath(organisationId, scopeId)));
  } catch (e) {
    // The routes are not mounted: a bare 404. A real "no such scope" says so in its body.
    if (e instanceof ApiRefusal && e.status === 404 && !/scope/i.test(e.message)) throw new FirmwareOff();
    throw e;
  }
}

export interface Declaration {
  filename: string;
  byteLength: number;
  /** 64 lowercase hex: the hash the vendor publishes. */
  sha256: string;
  platform?: string;
  version?: string;
  /** Catalogue models the image is for. */
  models?: readonly string[];
  /** The file's own name when `filename` is Fathom's cleaned one; the history keeps it. */
  renamedFrom?: string | null;
}

/**
 * The signed declaration body: `LP(filename) || LP(u64le length) || LP(sha256)`, and with `withMeta`
 * `|| LP(platform) || LP(version) || LP(models, comma-separated)`, then `|| LP(renamed from)` when the
 * name was cleaned; an empty one means "not given".
 */
export function declarationBody(d: Declaration, withMeta: boolean): Uint8Array {
  if (!/^[0-9a-f]{64}$/.test(d.sha256)) throw new Error('A SHA-256 is 64 hexadecimal characters.');
  const digest = new Uint8Array(32);
  for (let i = 0; i < 32; i += 1) digest[i] = Number.parseInt(d.sha256.slice(i * 2, i * 2 + 2), 16);
  const parts = [lp(utf8(d.filename)), lp(u64LE(d.byteLength)), lp(digest)];
  const renamed = d.renamedFrom ?? '';
  if (withMeta || renamed !== '') parts.push(lp(utf8(d.platform ?? '')), lp(utf8(d.version ?? '')), lp(utf8((d.models ?? []).join(','))));
  if (renamed !== '') parts.push(lp(utf8(renamed)));
  return concatBytes(...parts);
}

export interface Declared {
  imageId: string;
  uploadPath: string;
  uploadToken: string;
  tokenHeader: string;
  expiresAtUnix: number;
}

export function parseDeclared(bytes: Uint8Array): Declared {
  const o = obj(json(bytes, 'the declaration'), 'the declaration');
  return {
    imageId: strField(o, 'image_id', 'the declaration'),
    uploadPath: strField(o, 'upload_path', 'the declaration'),
    uploadToken: strField(o, 'upload_token', 'the declaration'),
    tokenHeader: typeof o.upload_token_header === 'string' ? o.upload_token_header : FALLBACK_TOKEN_HEADER,
    expiresAtUnix: optNum(o, 'upload_token_expires_at_unix') ?? 0,
  };
}

/** Tells the server what is coming and the hash it must have. Steward access is needed. */
export async function declareImage(organisationId: string, scopeId: string, d: Declaration): Promise<Declared> {
  const withMeta = (d.platform ?? '') !== '' || (d.version ?? '') !== '' || (d.models ?? []).length > 0;
  return parseDeclared(await signedFetch('POST', scopePath(organisationId, scopeId), declarationBody(d, withMeta)));
}

export const MAX_MODELS = 16;

/** `safe_models` in firmware.rs: at most 16, each 1 to 64 of letters, digits and `- _ . / +`, no duplicates. */
export function modelsProblem(models: readonly string[]): string | null {
  if (models.length > MAX_MODELS) return `An image can name at most ${MAX_MODELS} models.`;
  for (const [i, m] of models.entries()) {
    if (!/^[A-Za-z0-9._/+-]{1,64}$/.test(m)) return `"${m}" is not a model id: 1 to 64 characters of letters, digits and - _ . / + only.`;
    if (models.indexOf(m) !== i) return `"${m}" is listed twice.`;
  }
  return null;
}

export interface ModelsChanged {
  imageId: string;
  models: string[];
  /** False when the list was already this one: nothing was sealed. */
  changed: boolean;
  changedSeq: number | null;
}

/** The exact body of the models call: `{"models":["A","B"]}` and a newline. */
export const modelsBody = (models: readonly string[]): Uint8Array => canonicalBody({ models });

/** Replaces the whole list of models an image is for (`[]` clears it). Steward access is needed. */
export async function setImageModels(organisationId: string, imageId: string, models: readonly string[]): Promise<ModelsChanged> {
  const problem = modelsProblem(models);
  if (problem !== null) throw new Error(problem);
  const bytes = await signedFetch('PUT', `${base(organisationId)}/firmware/${encodeURIComponent(imageId)}/models`, modelsBody(models));
  const o = obj(json(bytes, 'the models answer'), 'the models answer');
  return {
    imageId: strField(o, 'image_id', 'the models answer'),
    models: Array.isArray(o.models) ? o.models.filter((m): m is string => typeof m === 'string') : [],
    changed: o.changed === true,
    changedSeq: optNum(o, 'changed_seq'),
  };
}

/**
 * Sends the bytes. `XMLHttpRequest` and not `fetch`, because only it reports how much of a file has
 * gone; the browser still reads the File as it sends it and never holds the whole of it. Unsigned:
 * the single-use token from the declaration is the authority (ADR-0045 section 4).
 */
export function sendImageBytes(
  declared: Declared,
  file: File,
  onProgress: (sent: number, total: number) => void,
  signal?: AbortSignal,
): Promise<FirmwareImage | null> {
  return new Promise((resolve, reject) => {
    // Stopped before it began: an abort event that already fired will not fire again for the
    // listener below, so the upload would otherwise go ahead.
    if (signal?.aborted) {
      reject(new Error('The upload was stopped.'));
      return;
    }
    const xhr = new XMLHttpRequest();
    xhr.open('POST', declared.uploadPath);
    xhr.setRequestHeader(declared.tokenHeader, declared.uploadToken);
    xhr.upload.onprogress = (e) => onProgress(e.loaded, e.lengthComputable ? e.total : file.size);
    xhr.onerror = () => reject(new Error('The upload was cut off before it finished. Nothing was staged; try again.'));
    xhr.onabort = () => reject(new Error('The upload was stopped.'));
    xhr.onload = () => {
      const text = (xhr.responseText ?? '').trim();
      if (xhr.status >= 200 && xhr.status < 300) {
        if (text === '') {
          resolve(null);
          return;
        }
        try {
          resolve(parseImage(JSON.parse(text)));
        } catch (e) {
          // The server took the file, but what it said back is not an image record: say so rather
          // than pass it off as a plain success.
          reject(
            new Error(
              `The server took the file, but its answer could not be read (${e instanceof Error ? e.message : String(e)}). Check the list of images: if this one is there, it was staged.`,
            ),
          );
        }
        return;
      }
      reject(new ApiRefusal(xhr.status, text === '' ? 'refused' : text, null));
    };
    signal?.addEventListener('abort', () => xhr.abort(), { once: true });
    xhr.send(file);
  });
}

/** A maintenance's firmware window: open between Start and Done, or until it lapses (migration 0307). */
export interface FirmwareWindow {
  window: string;
  /** The plan's id in its design. */
  plan: string;
  expiresAtUnix: number;
}

const windowsPath = (organisationId: string) => `${base(organisationId)}/firmware/windows`;

function parseWindow(o: Record<string, unknown>): FirmwareWindow {
  return { window: strField(o, 'window', 'the window'), plan: strField(o, 'plan', 'the window'), expiresAtUnix: numField(o, 'expires_at_unix', 'the window') };
}

/** Opens (or replaces) the window for a plan: what Start does. Needs `firmware` on the design's folder. */
export async function openFirmwareWindow(organisationId: string, designId: string, planId: string): Promise<FirmwareWindow> {
  const o = obj(json(await signedFetch('POST', windowsPath(organisationId), canonicalBody({ design: designId, plan: planId })), 'the window'), 'the window');
  return parseWindow({ ...o, plan: planId });
}

/** Closes the plan's window, which spends the links it gave out that were not used: what Done does. */
export async function closeFirmwareWindow(organisationId: string, designId: string, planId: string): Promise<{ closed: boolean; urlsVoided: number; sshStillEnding: number }> {
  const o = obj(json(await signedFetch('POST', `${windowsPath(organisationId)}/close`, canonicalBody({ design: designId, plan: planId })), 'the window'), 'the window');
  return {
    closed: o.closed === true,
    urlsVoided: typeof o.urls_voided === 'number' ? o.urls_voided : 0,
    sshStillEnding: typeof o.ssh_still_ending === 'number' ? o.ssh_still_ending : 0,
  };
}

/** The windows open now in a design. */
export async function listFirmwareWindows(organisationId: string, designId: string): Promise<FirmwareWindow[]> {
  const o = obj(json(await signedFetch('GET', `${windowsPath(organisationId)}/${encodeURIComponent(designId)}`), 'the windows'), 'the windows');
  return Array.isArray(o.windows) ? o.windows.map((w) => parseWindow(obj(w, 'a window'))) : [];
}

/**
 * Issues a one-time link for a staged image, inside an open firmware window (`window`). Steward access is needed; the link lasts 15 minutes, or until the window ends.
 * `warningsPassed` are the codes of the warnings the person was shown and went past; the server seals
 * them with the link's history entry. None sends no body, as before.
 */
export async function issueFetchLink(organisationId: string, imageId: string, window: string, allowedSources: readonly string[], warningsPassed: readonly string[] = []): Promise<FetchLink> {
  const path = `${base(organisationId)}/firmware/${encodeURIComponent(imageId)}/fetch-urls`;
  const bytes = await signedFetch('POST', path, canonicalBody(warningsPassed.length === 0 ? { allowed_sources: [...new Set(allowedSources)].sort(), window } : { allowed_sources: [...new Set(allowedSources)].sort(), warnings_passed: [...new Set(warningsPassed)].sort(), window }));
  const o = obj(json(bytes, 'the link'), 'the link');
  return {
    imageId: strField(o, 'image_id', 'the link'),
    filename: strField(o, 'filename', 'the link'),
    sha256: strField(o, 'sha256', 'the link'),
    url: strField(o, 'fetch_url', 'the link'),
    expiresAtUnix: numField(o, 'fetch_url_expires_at_unix', 'the link'),
    allowedSources: strings(o.allowed_sources),
    commands: parseCommands(o.commands),
  };
}

/** Whether the opt-in SCP/SFTP add-on is set up on this server, and what a person checks on first connect. */
export interface SshAccess {
  enabled: boolean;
  host: string;
  port: number;
  /** "SHA256:…", as `ssh` prints it at the first-connection prompt. Null until the add-on has made its key. */
  hostKeySha256: string | null;
}

export async function fetchSshAccess(organisationId: string): Promise<SshAccess> {
  const bytes = await signedFetch('GET', `${base(organisationId)}/firmware/ssh-access`);
  const o = obj(json(bytes, 'the SCP/SFTP setting'), 'the SCP/SFTP setting');
  if (o.enabled !== true) return { enabled: false, host: '', port: 0, hostKeySha256: null };
  return {
    enabled: true,
    host: strField(o, 'host', 'the SCP/SFTP setting'),
    port: numField(o, 'port', 'the SCP/SFTP setting'),
    hostKeySha256: typeof o.host_key_sha256 === 'string' ? o.host_key_sha256 : null,
  };
}

/** One SCP/SFTP grant. The password is in this answer and nowhere else: show it once and drop it. */
export interface SshGrant {
  grant: string;
  password: string;
  sftpUser: string;
  scpUser: string;
  sftpUrl: string;
  scpUrl: string;
  file: string;
  host: string;
  port: number;
  hostKeySha256: string | null;
  allowedSources: string[];
  expiresAtUnix: number;
}

/**
 * Asks for SCP/SFTP access to one image, inside an open firmware window, from `allowedSources` only
 * (never empty: the same rule as a link). The password comes back once.
 */
export async function issueSshGrant(organisationId: string, imageId: string, window: string, allowedSources: readonly string[]): Promise<SshGrant> {
  const path = `${base(organisationId)}/firmware/${encodeURIComponent(imageId)}/ssh-grants`;
  const bytes = await signedFetch('POST', path, canonicalBody({ allowed_sources: [...new Set(allowedSources)].sort(), window }));
  const o = obj(json(bytes, 'the SCP/SFTP access'), 'the SCP/SFTP access');
  return {
    grant: strField(o, 'grant', 'the SCP/SFTP access'),
    password: strField(o, 'password', 'the SCP/SFTP access'),
    sftpUser: strField(o, 'sftp_user', 'the SCP/SFTP access'),
    scpUser: strField(o, 'scp_user', 'the SCP/SFTP access'),
    sftpUrl: strField(o, 'sftp_url', 'the SCP/SFTP access'),
    scpUrl: strField(o, 'scp_url', 'the SCP/SFTP access'),
    file: strField(o, 'file', 'the SCP/SFTP access'),
    host: strField(o, 'host', 'the SCP/SFTP access'),
    port: numField(o, 'port', 'the SCP/SFTP access'),
    hostKeySha256: typeof o.host_key_sha256 === 'string' ? o.host_key_sha256 : null,
    allowedSources: strings(o.allowed_sources),
    expiresAtUnix: numField(o, 'expires_at_unix', 'the SCP/SFTP access'),
  };
}

/** A live SCP/SFTP grant, as a Steward sees it: never a password or a hash. */
export interface SshLiveGrant {
  grant: string;
  image: string;
  sftpUser: string;
  scpUser: string;
  allowedSources: string[];
  expiresAtUnix: number;
  issuedAtUnix: number;
  /** The window is over and the grant is still live only because its file would not go: it is being retried. */
  ending: boolean;
  /** Why the sidecar could not make this grant (a short fixed reason), when it could not: it is not live. */
  failed: string | null;
}

/** The grants still live in one firmware window (Steward). */
export async function listSshGrants(organisationId: string, window: string): Promise<SshLiveGrant[]> {
  const bytes = await signedFetch('GET', `${base(organisationId)}/firmware/ssh-grants/${encodeURIComponent(window)}`);
  return parseSshGrants(bytes);
}

/**
 * The grants still live for a PLAN, across its windows, open or closed (Steward). One whose file would not go when Done
 * ran is in a closed window: it still shows here, as "still ending", so it can be ended or tried again.
 */
export async function listSshGrantsForPlan(organisationId: string, designId: string, planId: string): Promise<SshLiveGrant[]> {
  const bytes = await signedFetch('GET', `${base(organisationId)}/firmware/ssh-grants/plan/${encodeURIComponent(designId)}/${encodeURIComponent(planId)}`);
  return parseSshGrants(bytes);
}

function parseSshGrants(bytes: Uint8Array): SshLiveGrant[] {
  const o = obj(json(bytes, 'the SCP/SFTP grants'), 'the SCP/SFTP grants');
  const rows = Array.isArray(o.grants) ? o.grants : [];
  return rows.map((r) => {
    const g = obj(r, 'an SCP/SFTP grant');
    return {
      grant: strField(g, 'grant', 'an SCP/SFTP grant'),
      image: strField(g, 'image', 'an SCP/SFTP grant'),
      sftpUser: strField(g, 'sftp_user', 'an SCP/SFTP grant'),
      scpUser: strField(g, 'scp_user', 'an SCP/SFTP grant'),
      allowedSources: strings(g.allowed_sources),
      expiresAtUnix: numField(g, 'expires_at_unix', 'an SCP/SFTP grant'),
      issuedAtUnix: numField(g, 'issued_at_unix', 'an SCP/SFTP grant'),
      ending: g.ending === true,
      failed: typeof g.failed === 'string' && g.failed.length > 0 ? g.failed.slice(0, 200) : null,
    };
  });
}

/** Ends one grant now (Steward): its accounts and sessions go, and the act is sealed. */
export async function endSshGrant(organisationId: string, grant: string): Promise<{ ended: boolean }> {
  const bytes = await signedFetch('POST', `${base(organisationId)}/firmware/ssh-grants/${encodeURIComponent(grant)}/end`);
  const o = obj(json(bytes, 'the SCP/SFTP end'), 'the SCP/SFTP end');
  return { ended: o.ended === true };
}

/**
 * Retires a staged image: the server deletes its file and keeps its record and history. Links
 * already given for it stop working. Steward access is needed. `fileDeleted` is false when the
 * server recorded the retirement but could not remove the file; it serves nothing either way.
 */
export async function retireImage(organisationId: string, imageId: string): Promise<{ fileDeleted: boolean }> {
  const bytes = await signedFetch('POST', `${base(organisationId)}/firmware/${encodeURIComponent(imageId)}/retire`);
  const o = obj(json(bytes, 'the retire answer'), 'the retire answer');
  return { fileDeleted: o.file_deleted === true };
}

/** One thing that happened to an image, read from the organisation's sealed history. */
export interface FirmwareActivity {
  seq: number;
  type: 'firmware_window_opened' | 'firmware_window_closed' | 'firmware_staged' | 'firmware_fetch_issued' | 'firmware_fetch_redeemed' | 'firmware_models_changed' | 'firmware_retired' | string;
  atUnix: number;
  /** The image it was about; null for a maintenance's firmware window entries, which have none. */
  imageId: string | null;
  /** Who did it, or for a download, who asked for its link. Null when the account is gone. */
  byName: string | null;
  /** A download's address, as the server saw the request. */
  source: string | null;
  warningsPassed: string[];
  filename: string | null;
  /** The file's own name, when Fathom cleaned it on upload. */
  renamedFrom: string | null;
  version: string | null;
  modelsBefore: string[];
  modelsAfter: string[];
}

export function parseActivity(bytes: Uint8Array): FirmwareActivity[] {
  const parsed = bytes.length === 0 ? [] : json(bytes, 'the activity');
  if (!Array.isArray(parsed)) throw new Error('malformed firmware response: the activity is not an array');
  return parsed.map((e, i) => {
    const o = obj(e, `activity ${i}`);
    return {
      seq: numField(o, 'seq', `activity ${i}`),
      type: strField(o, 'type', `activity ${i}`),
      atUnix: numField(o, 'at_unix', `activity ${i}`),
      imageId: optStr(o, 'image'),
      byName: optStr(o, 'by_name'),
      source: optStr(o, 'source'),
      warningsPassed: strings(o.warnings_passed),
      filename: optStr(o, 'filename'),
      renamedFrom: optStr(o, 'renamed_from'),
      version: optStr(o, 'version'),
      modelsBefore: strings(o.models_before),
      modelsAfter: strings(o.models_after),
    };
  });
}

/** The organisation's firmware history, newest first (at most 200). Steward access is needed. */
export async function listFirmwareActivity(organisationId: string): Promise<FirmwareActivity[]> {
  return parseActivity(await signedFetch('GET', `${base(organisationId)}/firmware/activity`));
}

/** What a refusal means here, in the words a person needs. */
export function firmwareRefusalWords(e: unknown, doing: 'upload' | 'link' | 'list' = 'upload'): string {
  if (e instanceof FirmwareOff) return e.message;
  if (e instanceof ApiRefusal) {
    if (e.status === 403) return doing === 'list' ? 'You do not have access to firmware here.' : 'Only a steward can do this. Ask someone with steward access.';
    if (e.status === 401) return 'Your sign-in ended. Sign in again.';
    if (e.status === 409 || e.status === 413 || e.status === 400) return e.message.replace(/\.?\s*$/, '.');
    if (e.status === 404) return 'The server does not have that image any more.';
    if (e.retryAfterSeconds != null) return `${e.message} Try again in ${e.retryAfterSeconds}s.`;
    return e.message;
  }
  return e instanceof Error ? e.message : 'That did not go through.';
}

/** "1.4 GB" and "812 MB", the way a download page writes a size. */
export function sizeWords(bytes: number): string {
  if (bytes >= 1e9) return `${(bytes / 1e9).toFixed(bytes >= 1e10 ? 0 : 1)} GB`;
  if (bytes >= 1e6) return `${Math.round(bytes / 1e6)} MB`;
  if (bytes >= 1e3) return `${Math.round(bytes / 1e3)} KB`;
  return `${bytes} bytes`;
}

/** First and last characters of a hash, enough to tell two apart. */
export function shortHash(hex: string | null | undefined): string {
  return hex ? `${hex.slice(0, 4)}…${hex.slice(-4)}` : '';
}
