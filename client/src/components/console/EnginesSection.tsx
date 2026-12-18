// Admin › Engines (ADR-0044 Phase 5; card research-engines-pastes, approved 2026-12-11).
//
// An engine is everything Fathom knows about one vendor, as data: the statement
// dictionaries the browser's redaction gate loads. Only an admin installs,
// enables, disables, exports or removes one, and every act is sealed. Whose
// signature makes an engine "vouched" is this page's list of trusted author
// keys (card pick A); anything else shows "unvouched" with its signer's
// fingerprint, or "not signed". The admin console rework (ADR-0068) will move
// this page; the parts stay the same.

import { useCallback, useEffect, useState } from "react";

import {
  exportEngine,
  fetchEnginesOverview,
  historyWords,
  installEngine,
  setEngineState,
  trustAuthorKey,
  untrustAuthorKey,
  type EnginesOverview,
  type InstallTicks,
  type EngineState,
  type InstalledEngine,
} from "../../api/engines";
import { describeConsoleError } from "./describeConsoleError";
import { SkeletonRows } from "../ui/Skeleton";
import { PageHeader } from "../ui/PageHeader";

/** "Vouched: Fathom", "Unvouched, key 1a2b 3c4d …", "Unvouched, not signed". */
export function trustWords(
  e: Pick<InstalledEngine, "trust" | "author" | "fingerprint">,
): string {
  switch (e.trust) {
    case "vouched":
      return `Vouched: ${e.author ?? "a listed key"}`;
    case "unvouched":
      return `Unvouched, key ${shortFingerprint(e.fingerprint ?? "")}`;
    case "unsigned":
      return "Unvouched, not signed";
    default:
      return "Not readable";
  }
}

/** The first four groups of a fingerprint, which is what a person compares by eye. */
export function shortFingerprint(words: string): string {
  const groups = words.split(" ").filter(Boolean);
  return groups.length > 4
    ? `${groups.slice(0, 4).join(" ")} …`
    : groups.join(" ");
}

/** What each platform's dictionary names as secret, in words. */
export function secretWords(secrets: number): string {
  return secrets === 0
    ? "names no secrets"
    : secrets === 1
      ? "names 1 secret"
      : `names ${secrets} secrets`;
}

/** How many designs keep a version of this engine, and which older versions they keep (ADR-0044 Rule 4). Removing or
 * turning off the engine is still allowed: those designs then read with what is served. Null when none do. */
export function keptWords(e: InstalledEngine): string | null {
  const total = e.kept.reduce((n, k) => n + k.designs, 0);
  if (total === 0) return null;
  const older = e.kept
    .filter((k) => k.designs > 0 && k.version !== e.version)
    .map((k) => `${k.designs} on version ${k.version}`);
  return `Pinned by ${total} ${total === 1 ? "design" : "designs"}${older.length > 0 ? ` (${older.join(", ")})` : ""}.`;
}

function when(unix: number): string {
  return new Date(unix * 1000).toLocaleString();
}

export interface EnginesSectionViewProps {
  overview: EnginesOverview;
  busy: boolean;
  error: string | null;
  notice: string | null;
  onInstall: (pack: Uint8Array, ticks: InstallTicks) => void;
  onSetState: (engine: InstalledEngine, state: EngineState) => void;
  onExport: (engine: InstalledEngine) => void;
  onTrust: (name: string, publicKey: string) => void;
  onUntrust: (fingerprint: string) => void;
}

export function EnginesSectionView({
  overview,
  busy,
  error,
  notice,
  onInstall,
  onSetState,
  onExport,
  onTrust,
  onUntrust,
}: EnginesSectionViewProps) {
  const [pack, setPack] = useState<{ name: string; bytes: Uint8Array } | null>(
    null,
  );
  const [downgrade, setDowngrade] = useState(false);
  const [newSigner, setNewSigner] = useState(false);
  const [keyName, setKeyName] = useState("");
  const [keyHex, setKeyHex] = useState("");
  const [confirming, setConfirming] = useState<string | null>(null);
  const tooBig = pack != null && pack.bytes.length > overview.maxBytes;
  const installed = overview.engines.filter((e) => e.state !== "removed");
  const removed = overview.engines.filter((e) => e.state === "removed");
  const unproven = installed.flatMap((e) =>
    e.state === "enabled"
      ? (e.platforms ?? [])
          .filter((p) => p.secrets === 0)
          .map((p) => p.platform)
      : [],
  );

  return (
    <div data-testid="admin-engines">
      <PageHeader
        title="Engines"
        lede="What Fathom knows about each vendor’s configs. Each person’s redaction gate loads the engines that are on."
        tip="What the redaction gate can recognise as a secret is what is installed here. A signature says who wrote an engine, not that anyone checked it."
      />
      {error && (
        <p className="console__error" role="alert">
          {error}
        </p>
      )}
      {notice && (
        <p className="console__note" role="status">
          {notice}
        </p>
      )}

      <div className="engines__scroll">
        <table
          className="console__table engines__table"
          data-testid="admin-engines-list"
        >
          <thead>
            <tr>
              <th scope="col">Engine</th>
              <th scope="col">Version</th>
              <th scope="col">Platforms</th>
              <th scope="col">Signed by</th>
              <th scope="col">State</th>
              <th scope="col">
                <span className="engines__sr">Actions</span>
              </th>
            </tr>
          </thead>
          <tbody>
            {installed.map((e) => (
              <tr
                key={e.engine}
                data-testid={`admin-engine-${e.engine}`}
                className={
                  e.state === "disabled" ? "console__row--disabled" : undefined
                }
              >
                <td>
                  <div>{e.name ?? e.engine}</div>
                  <div className="console__muted engines__mono">{e.engine}</div>
                </td>
                <td>
                  <div>{e.version ?? ""}</div>
                  {keptWords(e) && (
                    <div className="console__muted" data-testid={`admin-engine-kept-${e.engine}`}>
                      {keptWords(e)}
                    </div>
                  )}
                </td>
                <td>
                  {(e.platforms ?? []).map((p) => (
                    <div key={p.platform}>
                      <span className="engines__mono">{p.platform}</span>{" "}
                      <span
                        className={
                          p.secrets === 0
                            ? "engines__unproven"
                            : "console__muted"
                        }
                      >
                        {secretWords(p.secrets)}
                      </span>
                    </div>
                  ))}
                  {e.problem && (
                    <div className="console__error">{e.problem}</div>
                  )}
                </td>
                <td>
                  <div
                    className={
                      e.trust === "vouched" ? undefined : "engines__unvouched"
                    }
                  >
                    {trustWords(e)}
                  </div>
                  {e.trust === "vouched" && e.fingerprint && (
                    <div className="console__muted engines__mono">
                      {shortFingerprint(e.fingerprint)}
                    </div>
                  )}
                  {e.installedBy === "image" && (
                    <div className="console__muted">Came with this server</div>
                  )}
                </td>
                <td>{e.state === "enabled" ? "On" : "Off"}</td>
                <td>
                  <div className="console__row engines__actions">
                    {e.state === "enabled" ? (
                      <button
                        type="button"
                        className="btn btn-small"
                        disabled={busy}
                        onClick={() => onSetState(e, "disabled")}
                      >
                        Turn off
                      </button>
                    ) : (
                      <button
                        type="button"
                        className="btn btn-small"
                        disabled={busy || e.problem != null}
                        onClick={() => onSetState(e, "enabled")}
                      >
                        Turn on
                      </button>
                    )}
                    <button
                      type="button"
                      className="btn btn-small"
                      disabled={busy || e.problem != null}
                      onClick={() => onExport(e)}
                    >
                      Export
                    </button>
                    {confirming === e.engine ? (
                      <>
                        <button
                          type="button"
                          className="btn btn-small btn-danger"
                          disabled={busy}
                          data-testid={`admin-engine-remove-yes-${e.engine}`}
                          onClick={() => {
                            setConfirming(null);
                            onSetState(e, "removed");
                          }}
                        >
                          Remove {e.name ?? e.engine}
                        </button>
                        <button
                          type="button"
                          className="btn btn-small btn-quiet"
                          onClick={() => setConfirming(null)}
                        >
                          Keep it
                        </button>
                      </>
                    ) : (
                      <button
                        type="button"
                        className="btn btn-small"
                        disabled={busy}
                        onClick={() => setConfirming(e.engine)}
                      >
                        Remove
                      </button>
                    )}
                  </div>
                </td>
              </tr>
            ))}
            {installed.length === 0 && (
              <tr>
                <td colSpan={6} className="console__muted">
                  No engines are installed, so nobody can paste a config.
                </td>
              </tr>
            )}
          </tbody>
        </table>
      </div>
      {unproven.length > 0 && (
        <p className="console__warn" data-testid="admin-engines-unproven">
          {unproven.join(", ")} {unproven.length === 1 ? "names" : "name"} no
          secrets, so a config pasted for {unproven.length === 1 ? "it" : "them"}{" "}
          is refused until {unproven.length === 1 ? "its engine names them" : "their engines name them"}.
          Devices entered by hand are not affected.
        </p>
      )}
      {overview.floor.length > 0 && (
        <p className="console__note" data-testid="admin-engines-floor">
          Still guarded: {overview.floor.join(", ")}.{" "}
          {overview.floor.length === 1 ? "Its engine is" : "Their engines are"}{" "}
          off or removed, so the redaction gate uses the dictionary Fathom ships
          for {overview.floor.length === 1 ? "it" : "them"} and keeps every
          secret it shipped with.
        </p>
      )}
      {removed.length > 0 && (
        <p className="console__note">
          Removed:{" "}
          {removed
            .map((e) => `${e.engine} (had version ${e.highestVersion})`)
            .join(", ")}
          . An older version than one listed here needs the Downgrade tick.
        </p>
      )}

      <div className="console__form" data-testid="admin-engines-install">
        <div className="console__form-title">Install an engine</div>
        <label className="console__label">
          Engine file (.fathom-engine)
          <input
            type="file"
            accept=".fathom-engine,application/octet-stream"
            data-testid="admin-engines-file"
            onChange={(ev) => {
              const file = ev.target.files?.[0];
              if (!file) {
                setPack(null);
                return;
              }
              void file
                .arrayBuffer()
                .then((buf) =>
                  setPack({ name: file.name, bytes: new Uint8Array(buf) }),
                );
            }}
          />
        </label>
        <label className="engines__check">
          <input
            type="checkbox"
            checked={downgrade}
            onChange={(ev) => setDowngrade(ev.target.checked)}
            data-testid="admin-engines-downgrade"
          />
          Downgrade: allow a version older than one this server has had
        </label>
        <label className="engines__check">
          <input
            type="checkbox"
            checked={newSigner}
            onChange={(ev) => setNewSigner(ev.target.checked)}
            data-testid="admin-engines-new-signer"
          />
          Different signer: allow a version signed by another key, or not
          signed, to replace a signed one
        </label>
        <p className="console__note">
          Without these ticks an older version is refused, because bringing back
          an old version can bring back an old mistake, and so is one from a
          different signer, because it can mean a different author. Either way,
          a version that names fewer secrets than any before it is refused.
        </p>
        {tooBig && (
          <p className="console__error">
            That file is larger than an engine may be.
          </p>
        )}
        <div className="console__row">
          <button
            type="button"
            className="btn btn-main"
            data-testid="admin-engines-install-button"
            disabled={busy || pack == null || tooBig}
            onClick={() =>
              pack && onInstall(pack.bytes, { downgrade, newSigner })
            }
          >
            Install {pack ? pack.name : ""}
          </button>
        </div>
      </div>

      <h3 className="console__form-title engines__h3">Trusted author keys</h3>
      <p className="console__note">
        An engine signed by one of these keys shows the name you give it here.
        Anything else shows as unvouched, with its key’s fingerprint, and still
        works. Compare a fingerprint with its author before you add their key.
      </p>
      <div className="engines__scroll">
        <table
          className="console__table engines__table"
          data-testid="admin-engines-keys"
        >
          <thead>
            <tr>
              <th scope="col">Name</th>
              <th scope="col">Fingerprint</th>
              <th scope="col">Added</th>
              <th scope="col">
                <span className="engines__sr">Actions</span>
              </th>
            </tr>
          </thead>
          <tbody>
            {overview.keys.map((k) => (
              <tr key={k.fingerprint}>
                <td>{k.name}</td>
                <td className="engines__mono">{k.fingerprintWords}</td>
                <td className="console__muted">
                  {k.addedBy === "image" ? "with this server" : "by an admin"},{" "}
                  {when(k.addedAtUnix)}
                </td>
                <td>
                  <button
                    type="button"
                    className="btn btn-small"
                    disabled={busy}
                    onClick={() => onUntrust(k.fingerprint)}
                  >
                    Remove
                  </button>
                </td>
              </tr>
            ))}
            {overview.keys.length === 0 && (
              <tr>
                <td colSpan={4} className="console__muted">
                  No keys yet, so every engine shows as unvouched.
                </td>
              </tr>
            )}
          </tbody>
        </table>
      </div>
      <div className="console__form" data-testid="admin-engines-add-key">
        <label className="console__label">
          Name
          <input
            className="console__input"
            value={keyName}
            maxLength={80}
            onChange={(ev) => setKeyName(ev.target.value)}
          />
        </label>
        <label className="console__label">
          Public key (130 hex characters, starting 04)
          <input
            className="console__input console__input--mono engines__key"
            value={keyHex}
            spellCheck={false}
            onChange={(ev) => setKeyHex(ev.target.value)}
          />
        </label>
        <div className="console__row">
          <button
            type="button"
            className="btn"
            disabled={busy || keyName.trim() === "" || keyHex.trim() === ""}
            onClick={() => {
              onTrust(keyName.trim(), keyHex.trim());
              setKeyName("");
              setKeyHex("");
            }}
          >
            Add key
          </button>
        </div>
      </div>

      {overview.history.length > 0 && (
        <>
          <h3 className="console__form-title engines__h3">Recent changes</h3>
          <ul className="engines__history" data-testid="admin-engines-history">
            {overview.history.slice(0, 20).map((h) => (
              <li key={h.seq}>
                <span className="console__muted">{when(h.atUnix)}</span>{" "}
                {historyWords(h)}
              </li>
            ))}
          </ul>
        </>
      )}
    </div>
  );
}

function download(bytes: Uint8Array, name: string) {
  const url = URL.createObjectURL(
    new Blob([bytes as BlobPart], { type: "application/octet-stream" }),
  );
  const a = document.createElement("a");
  a.href = url;
  a.download = name;
  a.click();
  setTimeout(() => URL.revokeObjectURL(url), 0);
}

export function EnginesSection() {
  const [overview, setOverview] = useState<EnginesOverview | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  const load = useCallback(() => {
    fetchEnginesOverview().then(
      (v) => {
        setOverview(v);
        setLoadError(null);
      },
      (e: unknown) => setLoadError(describeConsoleError(e)),
    );
  }, []);
  useEffect(load, [load]);

  const run = useCallback(
    (act: () => Promise<string>) => {
      setBusy(true);
      setError(null);
      setNotice(null);
      act().then(
        (said) => {
          setNotice(said);
          setBusy(false);
          load();
        },
        (e: unknown) => {
          setError(describeConsoleError(e));
          setBusy(false);
          load();
        },
      );
    },
    [load],
  );

  if (loadError) {
    return (
      <p className="console__error" role="alert">
        {loadError}
      </p>
    );
  }
  if (!overview) return <SkeletonRows rows={4} />;
  return (
    <EnginesSectionView
      overview={overview}
      busy={busy}
      error={error}
      notice={notice}
      onInstall={(pack, ticks) =>
        run(async () => {
          const out = await installEngine(pack, ticks);
          const base = `Installed ${out.engine} version ${out.version}${out.kind === "new" ? "" : ` (${out.kind})`}.`;
          return out.note ? `${base} It is off: ${out.note}.` : base;
        })
      }
      onSetState={(engine, state) =>
        run(async () => {
          await setEngineState(engine.engine, state, engine.rowVersion);
          return state === "removed"
            ? `Removed ${engine.engine}.`
            : `Turned ${engine.engine} ${state === "enabled" ? "on" : "off"}.`;
        })
      }
      onExport={(engine) =>
        run(async () => {
          download(
            await exportEngine(engine.engine),
            `${engine.engine}-${engine.version ?? 0}.fathom-engine`,
          );
          return `Exported ${engine.engine}, byte for byte as installed.`;
        })
      }
      onTrust={(name, key) =>
        run(async () => {
          const fpr = await trustAuthorKey(name, key);
          return `Added ${name}’s key, fingerprint ${fpr}.`;
        })
      }
      onUntrust={(fingerprint) =>
        run(async () => {
          await untrustAuthorKey(fingerprint);
          return "Removed the key. What it signed now shows as unvouched.";
        })
      }
    />
  );
}
