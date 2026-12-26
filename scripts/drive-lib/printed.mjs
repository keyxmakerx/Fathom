// What a drive reads off the print preview: shared by the drives that print a document (step 3).
import { execFileSync } from 'node:child_process';
import { join } from 'node:path';

/** What the open print preview puts on paper: the PDF Chromium makes of it (its pages and paper, read from the
 * file) and each page as the print stylesheet lays it out. With FATHOM_PRINT_PAPER set and poppler installed,
 * the PDF's pages are also written there as pictures, to be looked at. */
export async function printedPages(page, work, name) {
  await page.getByTestId('print-preview').getByTestId('print-page').first().waitFor({ timeout: 15000 });
  await page.emulateMedia({ media: 'print' });
  const laid = await page.evaluate(() => ({
    text: document.body.innerText.replace(/\s+/g, ' '),
    pages: [...document.querySelectorAll('.print-preview__pages .print-page')].map((p) => {
      const content = p.querySelector('.print-page__content');
      const bottom = content.getBoundingClientRect().bottom;
      return {
        text: p.innerText.replace(/\s+/g, ' '),
        tableHeads: p.querySelectorAll('thead').length,
        rows: p.querySelectorAll('tbody tr').length,
        // The content box hides what overflows it, so anything past its foot would not print.
        cut: [...content.querySelectorAll('*')].filter((el) => el.getBoundingClientRect().bottom > bottom + 1).length,
        wide: content.scrollWidth - content.clientWidth,
      };
    }),
  }));
  const path = join(work, `${name}.pdf`);
  const pdf = await page.pdf({ path, preferCSSPageSize: true, printBackground: true });
  await page.emulateMedia({ media: 'screen' });
  const raw = pdf.toString('latin1');
  const box = /\/MediaBox \[0 0 ([\d.]+) ([\d.]+)\]/.exec(raw);
  if (process.env.FATHOM_PRINT_PAPER) execFileSync('pdftoppm', ['-r', '80', '-png', path, join(process.env.FATHOM_PRINT_PAPER, `3-print-${name}-paper`)]);
  return { ...laid, path, sheets: (raw.match(/\/Type \/Page\b/g) ?? []).length, paper: [Math.round(Number(box[1])), Math.round(Number(box[2]))].join('x') };
}

/** A4 and Letter in PDF points. */
export const A4_POINTS = '595x842';
export const LETTER_POINTS = '612x792';
