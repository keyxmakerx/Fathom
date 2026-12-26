// One document in the print preview, over the whole app, opened from deep inside a page. While it is open the
// rest of the page is inert and not printed.

import { useLayoutEffect, useMemo, useState } from 'react';
import { createPortal } from 'react-dom';

import type { DocumentSheet } from './documents';
import type { PaperSize } from './paper';
import { PrintPreview } from './PrintPreview';
import type { PrintJob } from './printJob';

export function DocumentPrint({ sheet, onClose }: { sheet: DocumentSheet; onClose: () => void }) {
  const [paper, setPaper] = useState<PaperSize>('A4');
  const [printedAt] = useState(() => new Date());
  // Read while first drawing, before the preview's own button takes the focus.
  const [opener] = useState(() => document.activeElement as HTMLElement | null);
  const job = useMemo<PrintJob>(
    () => ({ sheets: [sheet], paper, blackAndWhite: true, meta: { designName: '', path: '', printedBy: '', printedAt } }),
    [sheet, paper, printedAt],
  );

  useLayoutEffect(() => {
    const app = document.getElementById('root');
    document.body.classList.add('doc-printing');
    if (app) app.inert = true;
    return () => {
      document.body.classList.remove('doc-printing');
      if (app) app.inert = false;
      opener?.focus?.({ preventScroll: true });
    };
  }, [opener]);

  return createPortal(<PrintPreview job={job} onClose={onClose} onPaper={setPaper} />, document.body);
}
