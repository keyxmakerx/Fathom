import { useCallback, useEffect, useState, type FormEvent } from 'react';

import { fetchInAppAi, requestInAppAiRemoval, requestInAppAiSetting, testInAppAi, type InAppAi, type InAppAiTest, type InAppProvider, type PendingChange } from '../../api/console';
import { cancelSettingChange, fetchPending, type PendingSetting } from '../../api/adminConsole';
import { describeConsoleError } from './describeConsoleError';
import '../../styles/console.css';

/**
 * Admin › AI: Fathom's own AI (ADR-0109), settings only. Nothing in this version calls a model.
 *
 * The setting is the `ai` site setting, saved through the same path as the mail settings: the
 * first save applies at once, each later one waits the delay, can be cancelled by any admin, and
 * needs a second signature only where another admin can give one (`DELAY_WORDS`). Off is
 * the default and needs nothing saved. The key is sealed on save and never shown again; this form
 * does not pretend to display it. The stop-at-once switch is the one above it ("AI on this
 * server"), which stops this too.
 */

/** What each provider keeps of what it is sent, as looked up on 2026-12-25 (the source and date
 * of each are in the in-app AI look-ups). Said plainly; none of it is a promise Fathom can check. */
export const KEEPS: Record<InAppProvider, string> = {
  anthropic: 'Anthropic says it deletes inputs and outputs within 30 days, and longer if its safety checks flag them (up to 2 years).',
  openai: 'OpenAI says it keeps abuse-monitoring logs for up to 30 days, and does not train on API data unless you opt in.',
  gemini:
    'Google keeps logs for up to 55 days on a paid key. Use only a key with billing on: free-tier data is used to improve Google products.',
  compatible: "A server you name keeps what it is sent under its own operator's terms, which Fathom cannot see.",
};

export function InAppAiView({
  ai,
  onTest,
  testing = false,
  tested = null,
}: {
  ai: InAppAi;
  onTest?: () => void;
  testing?: boolean;
  tested?: InAppAiTest | null;
}) {
  const provider = ai.providers.find((p) => p.word === ai.provider);
  return (
    <div className="console-ai__inapp" data-testid="in-app-ai-status">
      {!ai.configured && (
        <p>
          <strong>Off.</strong> Nothing is saved, so Fathom’s own AI is not set up.
        </p>
      )}
      {ai.configured && ai.problem && (
        <p role="alert">
          <strong>Saved, but not usable.</strong> {ai.problem}
        </p>
      )}
      {ai.configured && !ai.problem && (
        <p>
          <strong>Set up:</strong> {provider?.label ?? ai.provider} at <code>{ai.host}</code>, model <code>{ai.model}</code>
          {ai.keyOnFile ? ', key saved (never shown again)' : ''}.{' '}
          {ai.wouldRun
            ? 'It would run. It is called when someone asks about a design, and by the connection test below.'
            : ai.serverSwitchAllowed
              ? 'It would not run.'
              : 'It would not run: AI is turned off on this server above.'}
        </p>
      )}
      <p className="console__note">
        Nothing is sent to this provider until a person asks Fathom’s AI about a design, or an admin runs the connection test. A question sends
        that design as the person is allowed to read it, at the layout level (names, models, ports, cables, versions, plan and issue
        wording, spares) and, only where a Steward of that organisation ticked it, addresses and notes, and the question itself. It never
        sends passwords, captured output or files, and never a design marked never to a model. The answer is shown as text; nothing in it
        is acted on. The connection test sends one fixed line, with no design text.
      </p>
      {onTest && ai.wouldRun && (
        <div className="console-ai__test">
          <button type="button" onClick={onTest} disabled={testing}>
            {testing ? 'Testing…' : 'Test connection'}
          </button>
          {tested && (
            <p role={tested.ok ? 'status' : 'alert'} data-testid="in-app-ai-test">
              {tested.ok ? (
                <>
                  <strong>It answered:</strong> “{tested.reply}”.
                </>
              ) : (
                <>
                  <strong>It did not work:</strong> {tested.reason}.
                </>
              )}{' '}
              {tested.callsToday} of {tested.cap} calls used today.
            </p>
          )}
        </div>
      )}
    </div>
  );
}

/** What is true about when a change applies (`operators::quorum_for`): the delay always, and a second
 * signature only when another admin is able to give one. */
export const DELAY_WORDS =
  'The first save applies at once. Every later change, a removal too, waits 24 hours, and any admin can cancel it in that time. ' +
  'It also needs another admin’s signature when one can give it: an admin who did not ask for your seat, and whose seat you did not ask for. ' +
  'Where there is none, it applies after the 24 hours on your signature alone. To stop it sooner, turn AI off above.';

/** Changes to this setting that have not applied yet, in words and never with the key, each with Cancel. */
export function PendingAiChanges({
  changes,
  me,
  busy,
  onCancel,
}: {
  changes: PendingSetting[];
  me: string;
  busy: boolean;
  onCancel: (id: string) => void;
}) {
  if (changes.length === 0) return null;
  return (
    <div className="console-ai__pending" data-testid="in-app-ai-pending">
      <strong>Waiting to apply</strong>
      {changes.map((c) => (
        <div key={c.id} className="console-ai__row" data-testid={`in-app-ai-pending-${c.id}`}>
          <span>
            {c.summary || 'A change to these settings'} · asked by {c.requestedBy === me ? 'you' : 'another admin'} · applies from{' '}
            {new Date(c.effectiveAtUnix * 1000).toLocaleString()}
            {c.needsSecond ? (c.secondedBy ? ' · second signature given' : ' · needs a second admin’s signature') : ''}
          </span>
          <button type="button" className="btn" disabled={busy} onClick={() => onCancel(c.id)}>
            Cancel
          </button>
        </div>
      ))}
    </div>
  );
}

export function InAppAiForm({ actingOperatorId }: { actingOperatorId: string }) {
  const [ai, setAi] = useState<InAppAi | null>(null);
  const [provider, setProvider] = useState<InAppProvider>('anthropic');
  const [host, setHost] = useState('');
  const [model, setModel] = useState('');
  const [key, setKey] = useState('');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [testing, setTesting] = useState(false);
  const [tested, setTested] = useState<InAppAiTest | null>(null);
  const [saved, setSaved] = useState<PendingChange | null>(null);
  const [waiting, setWaiting] = useState<PendingSetting[]>([]);

  const load = useCallback(() => {
    fetchInAppAi().then(
      (v) => {
        setAi(v);
        setHost((h) => h || v.listedHosts[0] || '');
      },
      (e: unknown) => setError(describeConsoleError(e)),
    );
  }, []);
  const loadWaiting = useCallback(() => {
    fetchPending().then(
      (p) => setWaiting(p.settings.filter((c) => c.key === 'ai')),
      () => setWaiting([]),
    );
  }, []);
  useEffect(load, [load]);
  useEffect(loadWaiting, [loadWaiting]);

  async function act(work: () => Promise<void>) {
    setBusy(true);
    setError(null);
    try {
      await work();
      load();
      loadWaiting();
    } catch (e) {
      setError(describeConsoleError(e));
    } finally {
      setBusy(false);
    }
  }

  async function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    setBusy(true);
    setError(null);
    try {
      const pending = await requestInAppAiSetting(actingOperatorId, {
        provider,
        host: provider === 'compatible' ? host : '',
        model: model.trim(),
        key: key.trim(),
      });
      setSaved(pending);
      // The key leaves this browser's memory the moment the server has it.
      setKey('');
      load();
      loadWaiting();
    } catch (e) {
      setError(describeConsoleError(e));
    } finally {
      setBusy(false);
    }
  }

  if (!ai)
    return error ? (
      <p className="console__error" role="alert">
        {error}
      </p>
    ) : null;
  const compatibleOffered = ai.listedHosts.length > 0;
  const choices = ai.providers.filter((p) => p.word !== 'compatible' || compatibleOffered);
  const complete = model.trim() !== '' && key.trim() !== '' && (provider !== 'compatible' || host !== '');

  return (
    <form className="console__form console-ai__form" onSubmit={submit} aria-label="Fathom’s own AI">
      <div className="console__form-title">Fathom’s own AI</div>
      <InAppAiView
        ai={ai}
        testing={testing}
        tested={tested}
        onTest={() => {
          setTesting(true);
          setError(null);
          testInAppAi().then(
            (t) => {
              setTested(t);
              setTesting(false);
            },
            (e: unknown) => {
              setError(describeConsoleError(e));
              setTesting(false);
            },
          );
        }}
      />
      <label className="console__label" htmlFor="inapp-ai-provider">
        Provider
      </label>
      <select
        id="inapp-ai-provider"
        className="console__select"
        value={provider}
        onChange={(e) => setProvider(e.target.value as InAppProvider)}
        disabled={busy}
      >
        {choices.map((p) => (
          <option key={p.word} value={p.word}>
            {p.label}
          </option>
        ))}
      </select>
      {provider === 'compatible' ? (
        <>
          <label className="console__label" htmlFor="inapp-ai-host">
            Server (listed by this server’s operator)
          </label>
          <select id="inapp-ai-host" className="console__select" value={host} onChange={(e) => setHost(e.target.value)} disabled={busy}>
            {ai.listedHosts.map((h) => (
              <option key={h} value={h}>
                {h}
              </option>
            ))}
          </select>
        </>
      ) : (
        <p className="console__note">
          Reached at <code>{ai.providers.find((p) => p.word === provider)?.host}</code>. It is fixed and cannot be changed here.
        </p>
      )}
      <label className="console__label" htmlFor="inapp-ai-model">
        Model
      </label>
      <input
        id="inapp-ai-model"
        className="console__input console__input--mono"
        type="text"
        autoComplete="off"
        spellCheck={false}
        value={model}
        onChange={(e) => setModel(e.target.value)}
        disabled={busy}
      />
      <p className="console__note">There is no default: name the model exactly as the provider does.</p>
      <label className="console__label" htmlFor="inapp-ai-key">
        API key
      </label>
      <input
        id="inapp-ai-key"
        className="console__input console__input--mono"
        type="password"
        autoComplete="new-password"
        value={key}
        onChange={(e) => setKey(e.target.value)}
        disabled={busy}
      />
      <p className="console__note">
        Saved encrypted and never shown again, so to change anything, fill in the whole form again. Every provider needs a key, a server you
        host yourself included.
      </p>
      <p className="console__note" data-testid="in-app-ai-keeps">
        Selected design text would be sent to {provider === 'compatible' ? host || 'that server' : 'the provider'}. {KEEPS[provider]}
      </p>
      <button type="submit" className="btn btn-main" disabled={busy || !complete}>
        {busy ? 'Saving…' : 'Save'}
      </button>
      <p className="console__note" data-testid="in-app-ai-delay">
        {DELAY_WORDS}
      </p>
      <PendingAiChanges
        changes={waiting}
        me={actingOperatorId}
        busy={busy}
        onCancel={(id) => void act(() => cancelSettingChange(id))}
      />
      {ai.configured && (
        <p>
          <button
            type="button"
            className="btn btn-danger"
            disabled={busy}
            onClick={() => void act(async () => void (await requestInAppAiRemoval(actingOperatorId)))}
          >
            Remove the setup and the key
          </button>{' '}
          <span className="console__note">A removal waits like any change.</span>
        </p>
      )}
      {saved && (
        <p className="console__muted">
          Saved. Takes effect at {new Date(saved.effectiveAtUnix * 1000).toLocaleString()} (change number <code>{saved.id}</code>).
        </p>
      )}
      {error && (
        <p className="console__error" role="alert">
          {error}
        </p>
      )}
    </form>
  );
}
