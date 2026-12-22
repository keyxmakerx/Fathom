// Steward › Mail (ADR-0085 decision 7, the alpha card's Mail, 2026-11-14). Whether this server
// can send mail, and what was sent for this organisation: sent, waiting or failed, with the mail
// server's own reply. Never a body. `GET /organisations/{organisation}/mail`.

import { body } from './fieldDefinitions';
import { arrayOf, asRec, bool, int, jsonObject, oneOf, optInt, optStr, str } from './json';
import { signedFetch } from './signedFetch';

export type MailState = 'queued' | 'sent' | 'failed';

export const MAIL_KINDS = ['reset', 'invitation', 'notice', 'security', 'digest', 'confirm'] as const;
export type MailKind = (typeof MAIL_KINDS)[number];

export interface SentMail {
  id: string;
  kind: MailKind;
  state: MailState;
  /** Null when it went to an address the person added for their notices, which stays theirs. */
  to: string | null;
  /** That person's name; null when `to` is given, or their account is disabled. */
  toName: string | null;
  what: string;
  attempts: number;
  createdAtUnix: number;
  nextAttemptAtUnix: number | null;
  finishedAtUnix: number | null;
  lastReply: string | null;
}

export interface MailPageData {
  /** Mail can go out: settings applied and links configured. */
  setUp: boolean;
  /** The server knows the address people open Fathom at, so mail can carry links. */
  links: boolean;
  fromAddress: string | null;
  /** Why mail cannot go out, in one sentence. */
  problem: string | null;
  /** Work and order mails carry titles (a Steward may turn them off, ADR-0085 decision 3). */
  titles: boolean;
  mail: SentMail[];
}

export function parseMailPage(bytes: Uint8Array): MailPageData {
  const r = jsonObject(bytes, 'mail page');
  return {
    setUp: bool(r, 'set_up', 'mail page'),
    links: bool(r, 'links', 'mail page'),
    fromAddress: optStr(r, 'from_address', 'mail page'),
    problem: optStr(r, 'problem', 'mail page'),
    titles: bool(r, 'titles', 'mail page'),
    mail: arrayOf(r, 'mail', 'mail page').map((v) => {
      const m = asRec(v, 'mail');
      return {
        id: str(m, 'id', 'mail'),
        kind: oneOf(m, 'kind', MAIL_KINDS, 'mail'),
        state: oneOf(m, 'state', ['queued', 'sent', 'failed'] as const, 'mail'),
        to: optStr(m, 'to', 'mail'),
        toName: optStr(m, 'to_name', 'mail'),
        what: str(m, 'what', 'mail'),
        attempts: int(m, 'attempts', 'mail'),
        createdAtUnix: int(m, 'created_at_unix', 'mail'),
        nextAttemptAtUnix: optInt(m, 'next_attempt_at_unix', 'mail'),
        finishedAtUnix: optInt(m, 'finished_at_unix', 'mail'),
        lastReply: optStr(m, 'last_reply', 'mail'),
      };
    }),
  };
}

export async function fetchMailPage(organisationId: string): Promise<MailPageData> {
  return parseMailPage(await signedFetch('GET', `/organisations/${encodeURIComponent(organisationId)}/mail`));
}

/** A Steward's switch: whether work and order mails carry titles. */
export async function setMailTitles(organisationId: string, titles: boolean): Promise<boolean> {
  const r = jsonObject(
    await signedFetch('POST', `/organisations/${encodeURIComponent(organisationId)}/mail/titles`, body({ titles })),
    'mail titles',
  );
  return bool(r, 'titles', 'mail titles');
}

// Each person's own mail (ADR-0106): `GET /mail/me` and the acts beside it.

export const NOTICE_KINDS = [
  'work_assigned',
  'work_differently',
  'work_started',
  'work_done',
  'work_due',
  'order_placed',
  'order_done',
] as const;
export type NoticeKind = (typeof NOTICE_KINDS)[number];
export const HOWS = ['now', 'digest', 'off'] as const;
export type How = (typeof HOWS)[number];

export interface MyMail {
  /** Where notices go, or null when nothing is mailed. */
  address: string | null;
  /** `added`: an address the person confirmed; `sign_in`: their sign-in is an address. */
  addressSource: 'added' | 'sign_in' | null;
  /** An address waiting for its link to be opened, and until when. */
  pending: string | null;
  pendingUntilUnix: number | null;
  choices: Record<NoticeKind, How>;
  /** When the daily digest goes, as an hour of the day in UTC. */
  digestHourUtc: number;
  /** The server can put links in mail. */
  links: boolean;
}

export function parseMyMail(bytes: Uint8Array): MyMail {
  const r = jsonObject(bytes, 'your mail');
  const c = asRec(r.choices, 'mail choices');
  const choices = {} as Record<NoticeKind, How>;
  for (const k of NOTICE_KINDS) choices[k] = oneOf(c, k, HOWS, 'mail choices');
  const source = optStr(r, 'address_source', 'your mail');
  return {
    address: optStr(r, 'address', 'your mail'),
    addressSource: source === 'added' || source === 'sign_in' ? source : null,
    pending: optStr(r, 'pending', 'your mail'),
    pendingUntilUnix: optInt(r, 'pending_until', 'your mail'),
    choices,
    digestHourUtc: int(r, 'digest_hour', 'your mail'),
    links: bool(r, 'links', 'your mail'),
  };
}

export async function fetchMyMail(): Promise<MyMail> {
  return parseMyMail(await signedFetch('GET', '/mail/me'));
}

export async function addMailAddress(address: string): Promise<MyMail> {
  return parseMyMail(await signedFetch('POST', '/mail/me/address', body({ address })));
}

export async function confirmMailAddress(token: string): Promise<MyMail> {
  return parseMyMail(await signedFetch('POST', '/mail/me/address/confirm', body({ token })));
}

export async function forgetMailAddress(): Promise<MyMail> {
  return parseMyMail(await signedFetch('POST', '/mail/me/address/forget'));
}

export async function setMailChoices(choices: Partial<Record<NoticeKind, How>>, digestHourUtc?: number): Promise<MyMail> {
  const req: Record<string, unknown> = { choices };
  if (digestHourUtc !== undefined) req.digest_hour = digestHourUtc;
  return parseMyMail(await signedFetch('POST', '/mail/me/choices', body(req)));
}
