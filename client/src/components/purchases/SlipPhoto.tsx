// The slip's photo, chosen while the slip is typed and added once it is recorded. "Does it show
// prices?" has no answer chosen for anyone (decision 3.4).

import { useEffect, useRef, useState } from 'react';

import { MAX_FILE_BYTES } from '../../api/purchases';
import { looksLikeMoney, sizeWords } from './model';
import type { SlipDraft } from './receiving';

export interface SlipPhotoProps {
  draft: Pick<SlipDraft, 'photo' | 'priced'>;
  /** Someone with Edit may add a PDF; anyone else, a picture. */
  edit: boolean;
  onChange: (patch: Partial<Pick<SlipDraft, 'photo' | 'priced'>>) => void;
  /** Names the radio group, so two on one page stay apart. */
  group: string;
}

export function SlipPhoto({ draft: { photo, priced }, edit, onChange, group }: SlipPhotoProps) {
  const picker = useRef<HTMLInputElement>(null);
  const [preview, setPreview] = useState<string | null>(null);
  const [words, setWords] = useState<string | null>(null);
  useEffect(() => {
    if (photo === null || !photo.type.startsWith('image/') || typeof URL.createObjectURL !== 'function') return setPreview(null);
    const url = URL.createObjectURL(photo);
    setPreview(url);
    return () => URL.revokeObjectURL(url);
  }, [photo]);

  function take(file: File | undefined) {
    if (picker.current) picker.current.value = '';
    if (!file) return;
    if (file.size > MAX_FILE_BYTES) return setWords('A file may be at most 25 MB.');
    setWords(null);
    // A new file is asked about again.
    onChange({ photo: file, priced: null });
  }

  return (
    <div className="receive-photo" data-testid="slip-photo">
      <input ref={picker} type="file" className="receive-photo__picker" aria-label="Photo of the slip" accept={edit ? '.pdf,image/*' : 'image/*'} capture={edit ? undefined : 'environment'} onChange={(e) => take(e.target.files?.[0])} />
      {photo === null ? (
        <button type="button" className="btn receive-photo__choose" onClick={() => picker.current?.click()}>
          Photo of the slip
        </button>
      ) : (
        <>
          <div className="org-field__label">Photo of the slip</div>
          <div className="receive-photo__frame">
            {preview === null ? <span>PDF, kept marked Not checked</span> : <img src={preview} alt="The slip chosen" />}
          </div>
          <p className="org-sub">
            {photo.name} · {sizeWords(photo.size)}
          </p>
          <fieldset className="org-field">
            <legend className="org-field__label">Does it show prices?</legend>
            <div className="org-actions">
              <label className="org-radio">
                <input type="radio" name={group} checked={priced === true} onChange={() => onChange({ priced: true })} /> Yes
              </label>
              <label className="org-radio">
                <input type="radio" name={group} checked={priced === false} onChange={() => onChange({ priced: false })} /> No
              </label>
            </div>
            {priced === true && !edit && <span className="org-field__hint">You will not be able to open it again.</span>}
            {priced === false && edit && looksLikeMoney(photo.name) && <span className="purchase__money-note">The file’s name looks like it holds a price. Receivers will see the name.</span>}
          </fieldset>
          <div className="org-actions">
            <button type="button" className="btn btn-small" onClick={() => picker.current?.click()}>
              Choose another
            </button>
            <button type="button" className="btn btn-small btn-quiet" onClick={() => onChange({ photo: null, priced: null })}>
              Leave it out
            </button>
          </div>
        </>
      )}
      {words && (
        <p className="home__error" role="alert">
          {words}
        </p>
      )}
    </div>
  );
}
