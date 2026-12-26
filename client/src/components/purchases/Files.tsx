// A purchase's files (decisions 3.4, 3.5 and 4). No answer is chosen for anyone: what a file is,
// and whether it shows prices, are both asked. A receiver is only ever listed `slip` files.

import { useState, type FormEvent } from 'react';

import { saveAsDownload } from '../../api/files';
import {
  addFile,
  changeFileKind,
  deleteFile,
  downloadFile,
  fetchPurchase,
  hasMoved,
  MAX_FILE_BYTES,
  mayEdit,
  mayReceive,
  type Answered,
  type FileKind,
  type FullFile,
  type Level,
  type Purchase,
  type SeenFile,
} from '../../api/purchases';
import { Confirm } from './Confirm';
import { dayWords, isoDay, looksLikeMoney, sizeWords } from './model';
import { refusalWords, Words } from './problems';

const KIND_WORDS: Record<FileKind, string> = { order: 'Order file', slip: 'Slip, shows no prices', slip_priced: 'Slip, shows prices' };

/** At most 120 characters, keeping the ending; the server puts its own on. */
export function fitName(name: string): string {
  if (name.length <= 120) return name;
  const dot = name.lastIndexOf('.');
  const ending = dot > 0 && name.length - dot <= 9 ? name.slice(dot) : '';
  return name.slice(0, 120 - ending.length) + ending;
}

export interface FilesProps {
  organisation: string;
  purchase: Purchase;
  levels: readonly Level[];
  onAnswered: (answer: Answered<Purchase>) => void;
  /** Which form a test draws open. */
  start?: 'add' | 'change';
}

export function Files({ organisation, purchase, levels, onAnswered, start }: FilesProps) {
  const edit = mayEdit(levels);
  const [open, setOpen] = useState<'add' | 'change' | null>(start ?? null);
  const [file, setFile] = useState<File | null>(null);
  const [what, setWhat] = useState<'order' | 'slip' | null>(null);
  const [priced, setPriced] = useState<boolean | null>(null);
  const [busy, setBusy] = useState(false);
  const [words, setWords] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [asking, setAsking] = useState<{ kind: 'show' | 'delete'; file: FullFile } | null>(null);
  const full: FullFile[] = purchase.kind === 'full' ? purchase.files : [];
  const files: readonly SeenFile[] = purchase.files;
  // Without Edit only a picture of a slip may be added.
  const mayAdd = mayReceive(levels) && purchase.state !== 'voided';
  const asked = edit ? what : 'slip';
  const kind: FileKind | null = asked === 'order' ? 'order' : asked === 'slip' && priced !== null ? (priced ? 'slip_priced' : 'slip') : null;

  function reset() {
    setOpen(null);
    setFile(null);
    setWhat(null);
    setPriced(null);
    setWords(null);
  }

  async function run(act: () => Promise<void>) {
    setBusy(true);
    setWords(null);
    setNotice(null);
    try {
      await act();
    } catch (error) {
      if (hasMoved(error)) {
        setWords('Someone else changed that file. It is loaded again; try once more.');
        await fetchPurchase(organisation, purchase.id).then(onAnswered, (e: unknown) => setWords(refusalWords(e)));
      } else setWords(refusalWords(error));
    }
    setBusy(false);
  }

  function upload(e: FormEvent) {
    e.preventDefault();
    if (file === null || kind === null) return;
    if (file.size > MAX_FILE_BYTES) return setWords('A file may be at most 25 MB.');
    void run(async () => {
      const answer = await addFile(organisation, purchase.id, kind, fitName(file.name), new Uint8Array(await file.arrayBuffer()));
      reset();
      onAnswered(answer);
      if (kind === 'slip_priced' && answer.body.kind === 'receiver') setNotice('Added. It shows prices, so only people with Purchases access can open it.');
    });
  }

  const save = (f: SeenFile) =>
    void run(async () => {
      saveAsDownload(f.name, await downloadFile(organisation, purchase.id, f.id));
    });

  function changeKind(f: FullFile, to: FileKind) {
    if (to === f.kind) return;
    if (to === 'slip') return setAsking({ kind: 'show', file: f });
    void run(async () => onAnswered(await changeFileKind(organisation, purchase.id, f.id, f.revision, to)));
  }

  const link = (f: SeenFile) =>
    f.deletedAt !== null ? (
      <span key={f.id} className="purchase__file purchase__file--gone">
        {f.name}, deleted {dayWords(isoDay(f.deletedAt))}
      </span>
    ) : (
      <button key={f.id} type="button" className="purchase__file purchase__file-link" disabled={busy} onClick={() => save(f)} title="Download">
        {f.name}
        {f.notChecked && ' · Not checked'}
      </button>
    );

  return (
    <div className="purchase__files" data-testid="purchase-files">
      {files.length === 0 && purchase.slips.length === 0 && <p className="home__muted">None yet.</p>}
      {open !== 'change' && files.length > 0 && <div className="purchase__chips">{files.map(link)}</div>}
      {open === 'change' && (
        <ul className="org-rows">
          {full.map((f) => (
            <li key={f.id} className="org-row purchase__file-row">
              <div className="org-row__main">
                <div>{link(f)}</div>
                <div className="org-sub">{[sizeWords(f.size), `added ${dayWords(isoDay(f.addedAt))}`].join(' · ')}</div>
              </div>
              {f.deletedAt === null && (
                <div className="org-row__actions">
                  <select className="org-input" aria-label={`What ${f.name} is`} value={f.kind} disabled={busy} onChange={(e) => changeKind(f, e.target.value as FileKind)}>
                    {(Object.keys(KIND_WORDS) as FileKind[]).map((k) => (
                      <option key={k} value={k}>
                        {KIND_WORDS[k]}
                      </option>
                    ))}
                  </select>
                  <button type="button" className="btn btn-danger" disabled={busy} onClick={() => setAsking({ kind: 'delete', file: f })}>
                    Delete for good
                  </button>
                </div>
              )}
            </li>
          ))}
        </ul>
      )}
      <Words text={words} />
      {notice && (
        <p className="org-note" role="status">
          {notice}
        </p>
      )}

      {open === 'add' ? (
        <form className="org-box" data-testid="file-add" onSubmit={upload}>
          <label className="org-field">
            <span className="org-field__label">{edit ? 'A PDF or a picture' : 'A picture of the slip'}</span>
            <input type="file" accept={edit ? '.pdf,image/*' : 'image/*'} capture={edit ? undefined : 'environment'} onChange={(e) => setFile(e.target.files?.[0] ?? null)} />
          </label>
          {edit && (
            <fieldset className="org-field">
              <legend className="org-field__label">What is it?</legend>
              <label className="org-radio">
                <input type="radio" name="purchase-file-what" checked={what === 'order'} onChange={() => setWhat('order')} /> An order file
              </label>
              <label className="org-radio">
                <input type="radio" name="purchase-file-what" checked={what === 'slip'} onChange={() => setWhat('slip')} /> A packing slip
              </label>
            </fieldset>
          )}
          {asked === 'slip' && (
            <fieldset className="org-field">
              <legend className="org-field__label">Does it show prices?</legend>
              <label className="org-radio">
                <input type="radio" name="purchase-file-priced" checked={priced === true} onChange={() => setPriced(true)} /> Yes
              </label>
              <label className="org-radio">
                <input type="radio" name="purchase-file-priced" checked={priced === false} onChange={() => setPriced(false)} /> No
              </label>
              {priced === true && !edit && <span className="org-field__hint">You will not be able to open it again.</span>}
              {priced === false && edit && file !== null && looksLikeMoney(file.name) && <span className="purchase__money-note">The file’s name looks like it holds a price. Receivers will see the name.</span>}
            </fieldset>
          )}
          <div className="org-actions">
            <button type="submit" className="btn btn-main" disabled={busy || file === null || kind === null}>
              {busy ? 'Adding…' : 'Add the file'}
            </button>
            <button type="button" className="btn" onClick={reset}>
              Cancel
            </button>
          </div>
        </form>
      ) : (
        <div className="org-actions">
          {mayAdd && (
            <button type="button" className="btn" onClick={() => setOpen('add')}>
              {edit ? 'Add a file' : 'Add a slip photo'}
            </button>
          )}
          {edit && full.length > 0 && (
            <button type="button" className="btn btn-quiet" onClick={() => setOpen(open === 'change' ? null : 'change')}>
              {open === 'change' ? 'Done' : 'Change files'}
            </button>
          )}
        </div>
      )}

      {asking?.kind === 'show' && (
        <Confirm
          title="Show this file to receivers?"
          yes="Show it to receivers"
          busy={busy}
          onNo={() => setAsking(null)}
          onYes={() => {
            const f = asking.file;
            setAsking(null);
            void run(async () => onAnswered(await changeFileKind(organisation, purchase.id, f.id, f.revision, 'slip')));
          }}
        >
          <p>
            People who can only receive will be able to see and open {asking.file.name}. Check it shows no prices.
          </p>
        </Confirm>
      )}
      {asking?.kind === 'delete' && (
        <Confirm
          title="Delete this file for good?"
          yes="Delete for good"
          danger
          busy={busy}
          onNo={() => setAsking(null)}
          onYes={() => {
            const f = asking.file;
            setAsking(null);
            void run(async () => onAnswered(await deleteFile(organisation, purchase.id, f.id, f.revision)));
          }}
        >
          <p>{asking.file.name} is emptied. Who deleted it and when is kept. Backups made before still hold it for as long as they are kept, off-site copies Fathom does not delete included.</p>
        </Confirm>
      )}
    </div>
  );
}
