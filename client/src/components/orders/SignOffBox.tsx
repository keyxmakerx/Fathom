// A stage waiting for its sign-off (ADR-0084 decision 17): whoever may sign it off signs it, or
// sends it back with a reason, to the stage itself or an earlier one in its lane. The words are
// the plan approvals' (PlanApproval.tsx); the engine checks each act again.

import { useEffect, useId, useRef, useState } from 'react';

import type { Order, OrderAct, StageState } from '../../api/orders';
import { sendBackTargets, signOff } from './orderModel';

export function SignOffBox({ order, stage, busy, refusal, act }: { order: Order; stage: StageState; busy: boolean; refusal: string | null; act: (a: OrderAct) => void }) {
  const so = signOff(order, stage);
  const targets = sendBackTargets(order, stage.id);
  const [form, setForm] = useState<{ to: string; text: string } | null>(null);
  const id = useId();
  const why = useRef<HTMLInputElement>(null);
  const opened = form !== null;
  useEffect(() => {
    if (opened) why.current?.focus();
  }, [opened]);
  return (
    <div className="order-signoff" data-testid={`signoff-${stage.id}`}>
      <span>
        <b>{stage.name}</b> is done and waiting for a sign-off.
      </span>
      {!so.may ? (
        <span className="org-sub">{so.why}</span>
      ) : form === null ? (
        <span className="order-signoff__actions">
          <button type="button" className="btn-main" disabled={busy} onClick={() => act({ action: 'approve', stage: stage.id })}>
            Sign off {stage.name}
          </button>
          <button type="button" className="btn-quiet" disabled={busy} onClick={() => setForm({ to: stage.id, text: '' })}>
            Send back…
          </button>
        </span>
      ) : (
        <form
          className="order-signoff__form"
          aria-label={`Send ${stage.name} back`}
          onSubmit={(e) => {
            e.preventDefault();
            if (form.text.trim() === '') return;
            act({ action: 'send_back', stage: stage.id, to: form.to, reason: form.text.trim() });
            setForm(null);
          }}
        >
          {targets.length > 1 ? (
            <label className="work-fields__label" htmlFor={`${id}-to`}>
              Send it back to{' '}
              <select id={`${id}-to`} value={form.to} onChange={(e) => setForm({ ...form, to: e.currentTarget.value })}>
                {targets.map((t) => (
                  <option key={t.id} value={t.id}>
                    {t.id === stage.id ? `${t.name} (its jobs start again)` : t.name}
                  </option>
                ))}
              </select>
            </label>
          ) : null}
          <label className="work-fields__label" htmlFor={`${id}-why`}>
            What needs changing
          </label>
          <input
            id={`${id}-why`}
            ref={why}
            maxLength={1000}
            value={form.text}
            onChange={(e) => setForm({ ...form, text: e.currentTarget.value })}
            onKeyDown={(e) => {
              if (e.key === 'Escape') setForm(null);
            }}
          />
          <span className="org-sub">
            {form.to === stage.id ? `${stage.name}’s jobs start again; the order goes on once it is signed off.` : `The order goes back to ${targets.find((t) => t.id === form.to)?.name ?? 'that stage'}, and every stage after it in this line starts again.`}
          </span>
          <span className="order-signoff__actions">
            <button type="submit" className="btn-main" disabled={busy || form.text.trim() === ''}>
              Send back
            </button>
            <button type="button" className="btn-quiet" onClick={() => setForm(null)}>
              Cancel
            </button>
          </span>
        </form>
      )}
      {refusal ? (
        <span className="work-fields__error" role="alert">
          {refusal}
        </span>
      ) : null}
    </div>
  );
}
