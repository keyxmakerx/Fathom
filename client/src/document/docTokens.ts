// A doc's text box shows names, not ids, while it is edited (#460, sign-off d59 option B). The stored text stays
// Markdown by id (`[[<id>]]`, `[[facts <id>]]`), so a rename never breaks a link and the server's check, which reads
// the stored text, does not change. While editing, each reference reads as one token, «fw-01» or «Live facts: core-sw1»,
// and goes back to its id when the text is read out. Pure: no React.

import { factsOfLine, LINK } from './docRefs';

export const OPEN = '«';
export const CLOSE = '»';
const INVISIBLE = '\u200B';

/** The words of an edited text, and the stored reference each token stands for. */
export interface Editable {
  text: string;
  /** Token words, as shown between the guillemets, to the stored text they stand for. */
  tokens: ReadonlyMap<string, string>;
}

/** The stored body as it is edited. `known` carries tokens from earlier (a picked link, a token cut and pasted back),
 * so one that is no longer in the body can still be found. Two different things with the same name get an invisible
 * suffix, so each token is its own. */
export function toEditable(body: string, label: (id: string) => string, known: ReadonlyMap<string, string> = new Map()): Editable {
  const tokens = new Map(known);
  const wordsFor = (raw: string, words: string): string => {
    let w = words;
    while (tokens.has(w) && tokens.get(w) !== raw) w += INVISIBLE;
    tokens.set(w, raw);
    return w;
  };
  const text = body
    .split('\n')
    .map((line) => {
      const f = factsOfLine(line);
      if (f) return OPEN + wordsFor(line.trim(), `${f.set === 'ports' ? 'Ports in use' : 'Live facts'}: ${label(f.id)}`) + CLOSE;
      return line.replace(LINK, (raw: string, id: string) => OPEN + wordsFor(raw, label(id)) + CLOSE);
    })
    .join('\n');
  return { text, tokens };
}

/** The stored body for the edited text. A token whose words were changed, or that names nothing known, is the plain
 * text it shows. */
export function fromEditable(text: string, tokens: ReadonlyMap<string, string>): string {
  return text.replace(/«([^«»\n]*)»/g, (whole: string, words: string) => tokens.get(words) ?? whole);
}

/** Backspace or Delete next to a token takes the whole token: the range to cut, or null when the key is an ordinary one. */
export function tokenToCut(text: string, caret: number, key: 'Backspace' | 'Delete'): { from: number; to: number } | null {
  if (key === 'Backspace') {
    if (text[caret - 1] !== CLOSE) return null;
    const from = text.lastIndexOf(OPEN, caret - 1);
    return from < 0 || text.slice(from, caret).includes('\n') ? null : { from, to: caret };
  }
  if (text[caret] !== OPEN) return null;
  const to = text.indexOf(CLOSE, caret);
  return to < 0 || text.slice(caret, to).includes('\n') ? null : { from: caret, to: to + 1 };
}

/** The caret after an arrow key steps over a token as one: where it lands, or null for an ordinary step. */
export function tokenStep(text: string, caret: number, key: 'ArrowLeft' | 'ArrowRight'): number | null {
  if (key === 'ArrowRight') {
    if (text[caret] !== OPEN) return null;
    const to = text.indexOf(CLOSE, caret);
    return to < 0 ? null : to + 1;
  }
  if (text[caret - 1] !== CLOSE) return null;
  const from = text.lastIndexOf(OPEN, caret - 1);
  return from < 0 ? null : from;
}
