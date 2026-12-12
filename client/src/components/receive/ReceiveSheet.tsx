// Receive, on a phone (ADR-0094 decision 10; VER-5): a count with nothing expected. The Scan sheet stays
// open and every read becomes an Unsorted entry, at once, with where it is if the person chose a place.
// Each row then takes a photo or two and a note. A box with no label is kept by a photo alone. On an
// iPhone, where the browser has no barcode reader (BarcodeDetector is still off in Safari, the
// Research answer of 11 Dec 2026), the Scan sheet reads with Fathom's own reader instead (VER-R,
// fathom-barcode); a serial can still be typed. Nothing is kept on the phone: a read that cannot be
// sent says so (decision 12).

import { useRef, useState } from 'react';

import type { EntryView } from '../../api/unsorted';
import { MAX_PHOTOS } from '../../api/unsorted';
import { ScanSheet } from '../phone/ScanSheet';
import { isRefused } from '../verify/useCounts';
import type { ReceivingOrder } from './receiveOrder';
import type { UnsortedStore } from './useUnsorted';
import '../verify/verify.css';
import './receive.css';

export interface ReceiveSheetProps {
  store: UnsortedStore;
  /** Where the things are, if the person started from a place: its node id and what it is called. */
  place: { id: string; label: string } | null;
  /** VER-6: the order these boxes came in against, from Shipments' "Scan serials as they come off". */
  order?: ReceivingOrder | null;
  onClose(): void;
}

const plural = (n: number, one: string, many = `${one}s`): string => `${n} ${n === 1 ? one : many}`;

export function ReceiveSheet({ store, place, order = null, onClose }: ReceiveSheetProps) {
  const [rows, setRows] = useState<EntryView[]>([]);
  const [message, setMessage] = useState<string | null>(null);
  const [photoOk, setPhotoOk] = useState(false);
  const [asking, setAsking] = useState<string | null>(null);
  const [noteFor, setNoteFor] = useState<string | null>(null);
  const [note, setNote] = useState('');
  const [busy, setBusy] = useState<string | null>(null);
  const picker = useRef<HTMLInputElement>(null);
  const pickingFor = useRef<string | null>(null);
  const sending = useRef(new Set<string>());

  // A new read goes on top; a photo or note changes its row where it is.
  const put = (e: EntryView) => setRows((r) => (r.some((x) => x.id === e.id) ? r.map((x) => (x.id === e.id ? e : x)) : [e, ...r]));

  const take = async (read: string): Promise<EntryView | null> => {
    setMessage(null);
    const made = await store.add({ read, ...(place ? { place: place.id } : {}), ...(order ? { order: order.id } : {}) });
    if (isRefused(made)) {
      setMessage(made.refused);
      return null;
    }
    put(made);
    return made;
  };

  const onRead = async (text: string) => {
    const key = text.trim().toLowerCase();
    if (sending.current.has(key)) return;
    sending.current.add(key);
    try {
      await take(text);
    } finally {
      sending.current.delete(key);
    }
  };

  const pickPhoto = (id: string) => {
    if (!photoOk) {
      setAsking(id);
      return;
    }
    pickingFor.current = id;
    picker.current?.click();
  };

  const onPicked = async (file: File | undefined) => {
    const id = pickingFor.current;
    pickingFor.current = null;
    if (picker.current) picker.current.value = '';
    if (!file || !id) return;
    setBusy(id);
    setMessage(null);
    const made = await store.addPhoto({ id }, file);
    setBusy(null);
    if (isRefused(made)) setMessage(made.refused);
    else put(made);
  };

  const saveNote = async (id: string) => {
    setBusy(id);
    const made = await store.setNote({ id }, note);
    setBusy(null);
    if (isRefused(made)) {
      setMessage(made.refused);
      return;
    }
    put(made);
    setNoteFor(null);
    setNote('');
  };

  const noLabel = async () => {
    const made = await take('');
    if (made) pickPhoto(made.id);
  };

  return (
    <ScanSheet title={order ? `Receiving ${order.label}` : place ? `Receiving into ${place.label}` : 'Receiving'} message={message} onResult={(t) => void onRead(t)} onClose={onClose}>
      <div className="verify-sheet receive-sheet">
        <p className="verify-sheet__tally" role="status" data-testid="receive-tally">
          <b>{order ? `${rows.length} of ${order.count} scanned` : `${plural(rows.length, 'thing')} received`}</b>
          {rows.length > 0 ? (order ? ' · each waits in Unsorted, to sort into the order' : ' · each waits in Unsorted until someone sorts it') : ''}
        </p>
        <input
          ref={picker}
          type="file"
          accept="image/*"
          capture="environment"
          className="receive-sheet__picker"
          aria-label="Take a photo"
          onChange={(e) => void onPicked(e.target.files?.[0])}
        />
        {asking !== null ? (
          <div className="receive-sheet__ask" role="group" aria-label="Before the first photo">
            <p className="verify-sheet__muted">
              Photos are kept sealed in Fathom, but they are not checked for passwords. Keep any password or Wi-Fi sticker out of the
              picture.
            </p>
            <div className="receive-sheet__buttons">
              <button
                type="button"
                className="btn btn-main"
                onClick={() => {
                  const id = asking;
                  setPhotoOk(true);
                  setAsking(null);
                  pickingFor.current = id;
                  picker.current?.click();
                }}
              >
                Take the photo
              </button>
              <button type="button" className="btn" onClick={() => setAsking(null)}>
                Not now
              </button>
            </div>
          </div>
        ) : null}
        {rows.length > 0 ? (
          <ul className="verify-rows" aria-label="Received" data-testid="receive-rows">
            {rows.map((r) => (
              <li key={r.id} className="receive-row">
                <span className={r.read ? 'verify-row__mono receive-row__read' : 'receive-row__read verify-sheet__muted'}>{r.read || 'No label'}</span>
                <span className="receive-row__meta">
                  {r.photos > 0 ? plural(r.photos, 'photo') : 'No photo'}
                  {r.note ? ` · ${r.note}` : ''}
                </span>
                {noteFor === r.id ? (
                  <form
                    className="receive-row__note"
                    onSubmit={(e) => {
                      e.preventDefault();
                      void saveNote(r.id);
                    }}
                  >
                    <input value={note} onChange={(e) => setNote(e.target.value)} aria-label={`Note on ${r.read || 'this box'}`} maxLength={500} autoFocus />
                    <button type="submit" className="btn" disabled={busy === r.id}>
                      Save
                    </button>
                  </form>
                ) : (
                  <span className="receive-row__buttons">
                    <button type="button" className="btn" disabled={busy === r.id || r.photos >= MAX_PHOTOS} onClick={() => pickPhoto(r.id)}>
                      {busy === r.id ? 'Sending…' : r.photos === 0 ? 'Add photo' : r.photos < MAX_PHOTOS ? 'Another photo' : 'Two photos'}
                    </button>
                    <button
                      type="button"
                      className="btn"
                      disabled={busy === r.id}
                      onClick={() => {
                        setNoteFor(r.id);
                        setNote(r.note);
                      }}
                    >
                      {r.note ? 'Change note' : 'Add note'}
                    </button>
                  </span>
                )}
              </li>
            ))}
          </ul>
        ) : (
          <p className="verify-sheet__muted">
            {order ? `Scan the serial on each box of ${order.label} as it comes off. Each one is kept as you scan it, to sort into the order at a desk.` : `Scan the serial or label on each box${place ? ` going into ${place.label}` : ''}. Each one is kept as you scan it, to sort later at a desk.`}
          </p>
        )}
        <button type="button" className="btn btn-quiet receive-sheet__nolabel" onClick={() => void noLabel()}>
          No label? Keep it by a photo
        </button>
        <button type="button" className="btn btn-main" onClick={onClose}>
          Done
        </button>
      </div>
    </ScanSheet>
  );
}
