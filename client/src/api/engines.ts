// Engines (ADR-0044 Phase 5; card research-engines-pastes, approved 2026-12-11;
// crates/fathom-server/src/engines.rs).
//
// - `GET /engines/dictionaries`, anyone signed in: the enabled engines'
//   dictionaries, which `engine/engine.ts` hands to the redaction gate.
// - Admin › Engines, operators only: the installed engines with whose key
//   vouches for each, install (with the Downgrade and Different signer ticks), enable, disable,
//   remove, export, and the list of trusted author keys.

import { concatBytes, lp, utf8 } from "../crypto/bytes";
import type { PlatformDictionary } from "../engine/frames";
import {
  arrayOf,
  asRec,
  int,
  jsonObject,
  oneOf,
  optInt,
  optStr,
  str,
  type Rec,
} from "./json";
import { body } from "./fieldDefinitions";
import { signedFetch } from "./signedFetch";

/** How a pack is shown: signed by a listed key (with the name the admin gave it), signed by
 * a key nobody listed, or not signed. */
export type Trust = "vouched" | "unvouched" | "unsigned";
const TRUSTS = ["vouched", "unvouched", "unsigned"] as const;

export interface TrustFacts {
  trust: Trust;
  /** The name the admin gave the key, when vouched. */
  author: string | null;
  /** The signer's fingerprint in groups of four, when signed. */
  fingerprint: string | null;
}

export interface ServedEngine extends TrustFacts {
  engine: string;
  name: string;
  version: number;
  platforms: string[];
}

export interface ServedDictionaries {
  engines: ServedEngine[];
  dictionaries: PlatformDictionary[];
}

function trustOf(r: Rec, what: string): TrustFacts {
  return {
    trust: oneOf(r, "trust", TRUSTS, what),
    author: optStr(r, "author", what),
    fingerprint: optStr(r, "fingerprint", what),
  };
}

function strings(r: Rec, key: string, what: string): string[] {
  return arrayOf(r, key, what).map((v) => {
    if (typeof v !== "string")
      throw new Error(`malformed ${what} response: ${key}`);
    return v;
  });
}

export function parseServedDictionaries(bytes: Uint8Array): ServedDictionaries {
  const what = "engine dictionaries";
  const page = jsonObject(bytes, what);
  return {
    engines: arrayOf(page, "engines", what).map((v) => {
      const e = asRec(v, what);
      return {
        engine: str(e, "engine", what),
        name: str(e, "name", what),
        version: int(e, "version", what),
        platforms: strings(e, "platforms", what),
        ...trustOf(e, what),
      };
    }),
    dictionaries: arrayOf(page, "dictionaries", what).map((v) => {
      const d = asRec(v, what);
      return {
        platform: str(d, "platform", what),
        engine: str(d, "engine", what),
        version: optInt(d, "version", what) ?? undefined,
        floor: d.floor === true,
        files: arrayOf(d, "files", what).map((f) => {
          const file = asRec(f, what);
          return {
            name: str(file, "name", what),
            source: str(file, "source", what),
          };
        }),
      };
    }),
  };
}

export async function fetchServedDictionaries(): Promise<ServedDictionaries> {
  return parseServedDictionaries(
    await signedFetch("GET", "/engines/dictionaries"),
  );
}

// ---------------------------------------------------------------------------
// The version each design reads with (ADR-0044 Rule 4; `engine_pins.rs`)
// ---------------------------------------------------------------------------

/** What reading with the newest version would change, statement by statement ("platform: path",
 * `$` for a value), each way. `named` holds at most a dozen; `count` is all of them. */
export interface EngineOffer {
  readsMore: { count: number; named: string[] };
  readsFewer: { count: number; named: string[] };
}

export interface DesignEngine extends ServedEngine {
  /** The newest version installed. `version` is the one this design reads with. */
  newest: number;
  /** The version this design was pinned to; null before its first paste with this engine. */
  pinned: number | null;
  /** Reading with an older version than the newest, on purpose. */
  held: boolean;
  /** Set when the pinned version is not served any more: why, in words. */
  moved: string | null;
  /** When held: what the newest would change. */
  offer: EngineOffer | null;
  pinnedBy: string | null;
  pinnedAtUnix: number | null;
}

export interface DesignEngines {
  /** The digest of what the gate loads for this design; a tab checks it before each paste. */
  stamp: string;
  engines: DesignEngine[];
  dictionaries: PlatformDictionary[];
  /** Whether the caller may choose the version (a Steward). */
  steward: boolean;
}

const designEnginesPath = (organisationId: string, designId: string): string =>
  `/organisations/${encodeURIComponent(organisationId)}/designs/${encodeURIComponent(designId)}/engines`;

function offerSide(r: Rec, key: string, what: string): { count: number; named: string[] } {
  const side = asRec(r[key], what);
  return { count: int(side, "count", what), named: strings(side, "named", what) };
}

export function parseDesignEngines(bytes: Uint8Array): DesignEngines {
  const what = "design engines";
  const served = parseServedDictionaries(bytes);
  const page = jsonObject(bytes, what);
  const raw = arrayOf(page, "engines", what).map((v) => asRec(v, what));
  return {
    dictionaries: served.dictionaries,
    stamp: typeof page.stamp === "string" ? page.stamp : "",
    steward: page.steward === true,
    engines: served.engines.map((e, i) => {
      const r = raw[i];
      const offer = r.offer == null ? null : asRec(r.offer, what);
      return {
        ...e,
        newest: int(r, "newest", what),
        pinned: optInt(r, "pinned", what),
        held: r.held === true,
        moved: optStr(r, "moved", what),
        offer: offer == null ? null : { readsMore: offerSide(offer, "reads_more", what), readsFewer: offerSide(offer, "reads_fewer", what) },
        pinnedBy: optStr(r, "pinned_by", what),
        pinnedAtUnix: optInt(r, "pinned_at_unix", what),
      };
    }),
  };
}

export async function fetchDesignEngines(organisationId: string, designId: string): Promise<DesignEngines> {
  return parseDesignEngines(await signedFetch("GET", designEnginesPath(organisationId, designId)));
}

/** The digest of what the gate would load for this design now (`GET …/engines/stamp`). */
export async function fetchDesignStamp(organisationId: string, designId: string): Promise<string> {
  return str(jsonObject(await signedFetch("GET", `${designEnginesPath(organisationId, designId)}/stamp`), "engine stamp"), "stamp", "engine stamp");
}

/** What a pin call did: `why` is null when the design already read with that version. */
export interface PinOutcome {
  engine: string;
  version: number;
  from: number | null;
  why: "read" | "followed" | "chosen" | null;
}

/** After a paste read with `version` of `engine` (`read`), or a Steward's choice (`choose`). */
export async function pinEngine(
  organisationId: string,
  designId: string,
  engine: string,
  version: number,
  why: "read" | "choose",
): Promise<PinOutcome> {
  const what = "engine pin";
  const reply = jsonObject(
    await signedFetch("POST", `${designEnginesPath(organisationId, designId)}/pin`, body({ engine, version, why })),
    what,
  );
  const w = optStr(reply, "why", what);
  return {
    engine: str(reply, "engine", what),
    version: int(reply, "version", what),
    from: optInt(reply, "from", what),
    why: w === "read" || w === "followed" || w === "chosen" ? w : null,
  };
}

// ---------------------------------------------------------------------------
// Admin › Engines
// ---------------------------------------------------------------------------

export type EngineState = "enabled" | "disabled" | "removed";
const STATES = ["enabled", "disabled", "removed"] as const;

export interface PlatformFacts {
  platform: string;
  /** How many statement shapes its dictionary names as secret. 0: redaction-unproven. */
  secrets: number;
  files: number;
}

export interface InstalledEngine extends Partial<TrustFacts> {
  engine: string;
  state: EngineState;
  version: number | null;
  highestVersion: number;
  rowVersion: number;
  installedBy: string;
  changedBy: string;
  changedAtUnix: number;
  /** Set when the row does not verify or the pack no longer passes its check: not served. */
  problem: string | null;
  /** Every version kept, and how many designs read with each (ADR-0044 Rule 4). */
  kept: { version: number; designs: number }[];
  name?: string;
  vendor?: string;
  claimedAuthor?: string;
  licence?: string;
  sha256?: string;
  bytes?: number;
  platforms?: PlatformFacts[];
}

export interface AuthorKey {
  fingerprint: string;
  fingerprintWords: string;
  name: string;
  addedBy: string;
  addedAtUnix: number;
}

export interface EngineHistoryEntry {
  seq: number;
  type: string;
  atUnix: number;
  engine: string | null;
  version: number | null;
  kind: string | null;
  state: string | null;
  by: string | null;
  fingerprint: string | null;
  added: boolean | null;
  verifies: boolean;
}

export interface EnginesOverview {
  engines: InstalledEngine[];
  /** Platforms no enabled engine serves, whose shipped dictionary still reaches the gate. */
  floor: string[];
  keys: AuthorKey[];
  history: EngineHistoryEntry[];
  maxBytes: number;
}

export function parseEnginesOverview(bytes: Uint8Array): EnginesOverview {
  const what = "engines";
  const page = jsonObject(bytes, what);
  return {
    engines: arrayOf(page, "engines", what).map((v) => {
      const e = asRec(v, what);
      const base: InstalledEngine = {
        engine: str(e, "engine", what),
        state: oneOf(e, "state", STATES, what),
        version: optInt(e, "version", what),
        highestVersion: int(e, "highest_version", what),
        rowVersion: int(e, "row_version", what),
        installedBy: str(e, "installed_by", what),
        changedBy: str(e, "changed_by", what),
        changedAtUnix: int(e, "changed_at_unix", what),
        problem: optStr(e, "problem", what),
        kept: (Array.isArray(e.kept) ? e.kept : []).map((k) => {
          const r = asRec(k, what);
          return { version: int(r, "version", what), designs: int(r, "designs", what) };
        }),
      };
      if (typeof e.name !== "string") return base;
      return {
        ...base,
        ...trustOf(e, what),
        name: str(e, "name", what),
        vendor: str(e, "vendor", what),
        claimedAuthor: str(e, "claimed_author", what),
        licence: str(e, "licence", what),
        sha256: str(e, "sha256", what),
        bytes: int(e, "bytes", what),
        platforms: arrayOf(e, "platforms", what).map((p) => {
          const r = asRec(p, what);
          return {
            platform: str(r, "platform", what),
            secrets: int(r, "secrets", what),
            files: int(r, "files", what),
          };
        }),
      };
    }),
    keys: arrayOf(page, "keys", what).map((v) => {
      const k = asRec(v, what);
      return {
        fingerprint: str(k, "fingerprint", what),
        fingerprintWords: str(k, "fingerprint_words", what),
        name: str(k, "name", what),
        addedBy: str(k, "added_by", what),
        addedAtUnix: int(k, "added_at_unix", what),
      };
    }),
    history: arrayOf(page, "history", what).map((v) => {
      const h = asRec(v, what);
      return {
        seq: int(h, "seq", what),
        type: str(h, "type", what),
        atUnix: int(h, "at_unix", what),
        engine: optStr(h, "engine", what),
        version: optInt(h, "version", what),
        kind: optStr(h, "kind", what),
        state: optStr(h, "state", what),
        by: optStr(h, "by", what),
        fingerprint: optStr(h, "fingerprint", what),
        added: typeof h.added === "boolean" ? h.added : null,
        verifies: h.verifies !== false,
      };
    }),
    floor: Array.isArray(page.floor)
      ? page.floor.filter((p): p is string => typeof p === "string")
      : [],
    maxBytes: int(page, "max_bytes", what),
  };
}

export async function fetchEnginesOverview(): Promise<EnginesOverview> {
  return parseEnginesOverview(await signedFetch("GET", "/admin/engines"));
}

export interface InstallOutcome {
  engine: string;
  version: number;
  kind: "new" | "upgrade" | "downgrade" | "reinstall";
  state: EngineState;
  /** Why it came in disabled: another enabled engine serves one of its platforms. */
  note: string | null;
}

/** The operator's ticks on an install: an older version, and a different signer. */
export interface InstallTicks {
  downgrade: boolean;
  newSigner: boolean;
}

/** `LP(pack) ‖ LP(downgrade yes|no) ‖ LP(new signer yes|no)`. */
export function installBody(pack: Uint8Array, ticks: InstallTicks): Uint8Array {
  const yes = (b: boolean) => lp(utf8(b ? "yes" : "no"));
  return concatBytes(lp(pack), yes(ticks.downgrade), yes(ticks.newSigner));
}

export async function installEngine(
  pack: Uint8Array,
  ticks: InstallTicks,
): Promise<InstallOutcome> {
  const what = "install";
  const r = jsonObject(
    await signedFetch("POST", "/admin/engines", installBody(pack, ticks)),
    what,
  );
  return {
    engine: str(r, "engine", what),
    version: int(r, "version", what),
    kind: oneOf(
      r,
      "kind",
      ["new", "upgrade", "downgrade", "reinstall"] as const,
      what,
    ),
    state: oneOf(r, "state", STATES, what),
    note: optStr(r, "note", what),
  };
}

export async function setEngineState(
  engine: string,
  state: EngineState,
  rowVersion: number,
): Promise<void> {
  await signedFetch(
    "POST",
    `/admin/engines/${encodeURIComponent(engine)}/state`,
    concatBytes(lp(utf8(state)), lp(utf8(String(rowVersion)))),
  );
}

/** The pack exactly as it was installed, signature intact. */
export async function exportEngine(engine: string): Promise<Uint8Array> {
  return signedFetch(
    "GET",
    `/admin/engines/${encodeURIComponent(engine)}/export`,
  );
}

export async function trustAuthorKey(
  name: string,
  publicKeyHex: string,
): Promise<string> {
  const r = jsonObject(
    await signedFetch(
      "POST",
      "/admin/engines/keys",
      concatBytes(lp(utf8(name)), lp(utf8(publicKeyHex))),
    ),
    "trusted key",
  );
  return str(r, "fingerprint_words", "trusted key");
}

export async function untrustAuthorKey(fingerprint: string): Promise<void> {
  await signedFetch(
    "POST",
    `/admin/engines/keys/${encodeURIComponent(fingerprint)}/remove`,
  );
}

/** One sentence for a history entry, in the console's plain words. */
export function historyWords(h: EngineHistoryEntry): string {
  if (!h.verifies) return "An entry that does not verify.";
  const who = h.by === "image" ? "the image" : "an admin";
  switch (h.type) {
    case "engine_installed":
      return `${h.engine} version ${h.version} installed by ${who}${h.kind && h.kind !== "new" ? ` (${h.kind})` : ""}.`;
    case "engine_set":
      return `${h.engine} ${h.state} by ${who}.`;
    case "engine_author_key_set":
      return `A trusted author key ${h.added ? "added" : "removed"} by ${who}.`;
    default:
      return h.type;
  }
}
