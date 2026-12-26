import { renderToStaticMarkup } from 'react-dom/server';
import { createElement } from 'react';
import { describe, expect, it } from 'vitest';

import { parseAiAsk, type AiAsk } from '../../api/aiAsk';
import { AiAskView } from './AiAskSheet';

const bytes = (o: unknown) => new TextEncoder().encode(JSON.stringify(o));
const on: AiAsk = { ok: true, reason: '', answer: '', sentTo: 'Anthropic at api.anthropic.com, model claude-x', left: 18, tiers: ['layout'] };
const html = (state: AiAsk | null, answered: AiAsk | null = null) =>
  renderToStaticMarkup(
    createElement(AiAskView, { state, problem: null, question: 'q', onQuestion: () => {}, busy: false, onAsk: () => {}, answered }),
  );

describe('the ask-AI sheet', () => {
  it('says who the question goes to and what goes with it before anything is sent', () => {
    const out = html(on);
    expect(out).toContain('Anthropic at api.anthropic.com');
    expect(out).toContain('Not sent: IP addresses, free-text notes, passwords Fathom recognises, captured output, files');
    expect(out).toContain('Going out at: layout.');
    expect(out).toContain('18 of your questions left today');
    expect(out).toContain('OS and firmware versions');
    expect(out).toContain('Fathom refuses the ones it recognises');
    expect(out).not.toContain('will not send one');
  });
  it('names the tiers a question goes out at, on the sheet and on every answer, and sends nothing it was not given', () => {
    const wide: AiAsk = { ...on, tiers: ['layout', 'addresses', 'notes'] };
    const out = html(wide, { ...wide, answer: 'ok' });
    expect(out).toContain('Going out at: layout, addresses and notes.');
    expect(out).toContain('also lets it read the addresses');
    expect(out).toContain('also lets it read the notes');
    expect(out).toContain('documents (runbooks and device pages');
    expect(out).toContain('MAC addresses');
    expect(out).not.toContain('IP plan');
    expect(out).toContain('This question went out at: layout, addresses and notes.');
    expect(out).not.toContain('Not sent: IP addresses');
    const narrow = html({ ...on, tiers: ['layout', 'addresses'] });
    expect(narrow).toContain('Going out at: layout and addresses.');
    expect(narrow).toContain('Not sent: free-text notes');
  });
  it('says why AI is not available instead of offering a box', () => {
    const out = html({ ...on, ok: false, reason: 'AI is stopped on this server', sentTo: '' });
    expect(out).toContain('AI is stopped on this server');
    expect(out).not.toContain('Your question');
  });
  it('shows an answer as plain text, never as markup', () => {
    const out = html(on, { ...on, answer: '<img src=x onerror=alert(1)>' });
    expect(out).toContain('&lt;img src=x onerror=alert(1)&gt;');
    expect(out).not.toContain('<img');
    expect(out).toContain('AI can be wrong');
  });
  it('reads the server’s answer strictly', () => {
    expect(parseAiAsk(bytes({ ok: false, reason: 'r', answer: '', sentTo: '', left: 0, tiers: [] })).reason).toBe('r');
    // A refusal sends no `left` at all.
    expect(parseAiAsk(bytes({ ok: false, reason: 'r', answer: '', sentTo: '', tiers: [] })).left).toBe(0);
    expect(() => parseAiAsk(bytes({ ok: 'yes' }))).toThrow();
  });
});
