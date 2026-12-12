# Inventory at estate size: the baseline (INV-0)

The gate every later Inventory task must not break by more than 20 % (`INVENTORY.md` §5). Re-run it the
same way and compare like with like.

**How it was run.** `FATHOM_SCENE=scale FATHOM_SCALE=1.04 node scripts/drive-inventory-v5.mjs`. Scale
1.04 seeds 1,992 devices, 13,760 ports and 5,162 cables (`bulkEstate.ts`). The drive serves the client
from the Vite dev server (React's development build), so numbers are slower than a production build;
they are for comparing runs, not for quoting to users. Each number is one run, wall clock from the action
to the thing it waits for.

**Measured** 2026-12-11 at commit `fd7c19dc` (main `ed7adde6` plus the combined PR #423 and the drives'
own-port helper `53b7ea5f`). Machine: cloud container, 4 vCPU Intel Xeon @ 2.30 GHz, 15 GB RAM, no GPU,
headless Chrome for Testing 158 driven by Playwright 1.66.

| Step | ms | Over 300 ms? |
|---|---:|---|
| Canvas first paint (the app lands there) | 99,073 | yes, canvas (#72) |
| Canvas busy until the Inventory tab answers a click | 58,395 | yes, canvas (#72) |
| First list (Devices) after the tab | 1,086 | yes |
| Open a row (a device page) | 1,926 | yes |
| Back to the list | 443 | yes |
| Filter: a two-term query | 193 | |
| Find: device and port | 505 | yes |
| Where: pick a row | 219 | |
| Scroll to the end of 5,162 cables | 54 | |
| Sort cables by length | 594 | yes |
| Bulk: preview a change to one rack's servers | 117 | |
| Bulk: preview a change to every device | 52 | |

An earlier run at scale 1.0 (1,927 devices, 13,315 ports, 4,998 cables) on main plus the first combined
branch gave the same shape: first list 839, open a row 1,993, Back 457, Find 546, sort 643.

**Where the opening time goes.** `FATHOM_PROFILE=1` profiles from load to the first list. Top self time:
`portBox` (`drawing/Drawing.tsx`) 21 s, `findAnyPort` (`drawing/lookup.ts`) 21 s, `decodeUtf8Strict`
(`document/canon.ts`) 18 s, the lookup closure in `drawing/lookup.ts` 15 s, `utf8Compare` 11 s, React
Flow's selector 9 s, garbage collection 9 s. Almost all of it is the canvas, which the Drawing at scale
work (#72) owns. The Inventory steps over 300 ms are issue #427.

**What the drive checks and what it found.** The desktop part passes at this size. The phone part
(390 px) fails on two defects that are on main, left for INV-6:

1. A page in Inventory runs 37 px off a phone screen: the lens buttons (Cables, Routing, Power, Owner)
   in the tool row do not wrap.
2. On a phone the same tool row squeezes Find to its label: the box has no width, so it cannot be typed
   in. The toolbar's Filter button is also hidden on a phone (`phone.css`), so the filter line opens only
   from a link.

The drive opens the phone's filter line from the address for that reason, and reports a phone failure
without stopping, so the desktop timings are still written.
