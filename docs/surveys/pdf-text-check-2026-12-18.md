# Checking the text inside a PDF doc file (security review, 2026-12-18)

Opus security review, sources read 2026-12-18. Status: **not built; needs the owner's yes on the crate.**

## Findings
1. The server can read every doc file. `store_file_handler` sniffs and scans the plaintext body,
   then `store_file_in_tx` seals it under the design key, which the server holds. Do not write
   that the server "cannot read" a file. Honest line: Fathom's server reads each file as it
   arrives, refuses text it can see a password in, then encrypts it with the design's key.
2. Today a PDF's only guarantee is the uploader's confirm. Anyone with Read can download it.
3. A browser-only check is skippable (rule 4), so the server must refuse too. But a PDF parser in
   the server process can take every tenant down: RUSTSEC-2026-0187 (lopdf 0.41 and earlier,
   2026-06-26) aborted the process on a ~21 KB file, and `catch_unwind` cannot catch an abort.
   Run server extraction in a child process with memory and CPU limits.

## Options
- **lopdf 0.48.0** (MIT, 2026-12-04): `forbid(unsafe_code)`, nesting limit 100, per-stream
  decompression cap, `extract_text_with_limit`; about 12 new crates, licences on the allow list.
  Needs a gate-zero record and closure document. Blocker: needs getrandom 0.4, whose `wasm_js`
  backend imports wasm-bindgen and would break the empty-import check in
  `crates/fathom-wasm/tests/artifact_gates.rs`; the `unsupported` backend is untested.
- Rejected: pdf-extract 0.12.1 (lopdf 0.42, wasm_js, four duplicate-version denials), pdf_oxide
  (very large graph), hayro (no text API; its README admits timeouts and OOM), pdf.js
  (JavaScript; CVE-2024-4367).
- Only RustSec was reachable for advisories; CONTRIBUTING asks for two sources.

## What a text check cannot see
Page operators outside Tf/Tj/TJ/'/"/T*/ET (no `Do`, so form XObjects are skipped; lines run
together, but the detector is line based); scans, outlined text, fonts without ToUnicode;
password-protected PDFs (refuse them); embedded files, annotations, form values, XFA, metadata;
decompression bombs (needs a total budget, not only per stream).

## Wording
Checked: "Text checked · PDF. Fathom read this PDF's text and found no passwords. It cannot read
pictures, scans, or files inside a PDF." Unreadable: "Fathom could not read the text in this PDF
({reason}), so it is not checked. Anyone who can read this design can download it." Never
"safe", "clean", "secure", or any forbidden sentence.

## Residual risk
Catches a password written as page text in a "password X" shape. Misses one in a picture, drawn
as shapes, in a font with no text map, inside an attached file or form, in a protected PDF, or
split from its label.

## Effort
About 3–5 sessions, 1,000–1,500 lines with fixtures. Tests use short real-length passphrases:
a PDF printed from a config, a password split by TJ kerning, label and value in separate cells,
text in a form XObject, text in an annotation.
