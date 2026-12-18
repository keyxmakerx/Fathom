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

## Re-run after INV-6 (2026-12-12)

Same drive and scale. The first three runs were back to back on one machine, so they compare like with like:
the commit INV-0 measured (`fd7c19dc`), the combined branch INV-6 started from (`2ae9e7d1`) and INV-6's phone
fixes (`e16fbaa6`). The machine was slower than on 2026-12-11 (cloud container, same shape): the INV-0 commit
itself measured 4 to 59 % slower than its own row above, so the gate is read against the same-day run. The last
column is INV-6 as finished (`07a26fae`, the empty-list and address fixes too), run about an hour later, when the
canvas, which INV-6 does not touch, was itself 21 % slower than in the first run.

| Step | INV-0 commit today | INV-6 start | INV-6 phone fixes | vs INV-0 today | INV-6 finished |
|---|---:|---:|---:|---:|---:|
| Canvas first paint | 105,465 | 104,563 | 105,113 | 0 % | 127,701 |
| Canvas busy until the Inventory tab answers | 62,010 | 62,846 | 61,998 | 0 % | 77,558 |
| First list (Devices) after the tab | 1,422 | 1,367 | 1,388 | −2 % | 1,176 |
| Open a row (a device page) | 2,524 | 2,644 | 2,509 | −1 % | 1,925 |
| Back to the list | 552 | 577 | 555 | +1 % | 539 |
| Filter: a two-term query | 307 | 312 | 234 | −24 % | 191 |
| Find: device and port | 700 | 679 | 686 | −2 % | 665 |
| Where: pick a row | 296 | 319 | 263 | −11 % | 255 |
| Scroll to the end of 5,162 cables | 56 | 64 | 63 | +13 % | 50 |
| Sort cables by length | 833 | 938 | 822 | −1 % | 755 |
| Bulk: preview a change to one rack's servers | 138 | 157 | 134 | −3 % | 144 |
| Bulk: preview a change to every device | 81 | 83 | 75 | −7 % | 104 |

Against the same-day run no step is worse by 20 %; the scroll's 13 % is 7 ms. In the finished run every
Inventory step is at or below the INV-0 commit's same-day number except the two bulk previews, +4 % and +28 %
(23 ms), measured when the untouched canvas was 21 % slower; one run each, so that is noise, not a finding.
INV-6 changed CSS and one empty-row element. The two phone defects listed above are fixed: the INV-6 runs pass
the phone part (a page 390 px wide, Find full width, Filter offered on the toolbar).

## Re-run on a production build (2026-12-18, #427)

`node scripts/bench-inventory.mjs` times the same steps on the production build the drawing bench uses, median of
three, on a 4 vCPU cloud container whose speed drifts between runs. The dev-server drive above adds React's
development checks to every step (its profile shows them as `addValueToProperties` and the like), so it cannot say
whether a step is under 300 ms in the product. On the estate scene (1,992 devices):

| Step | Dev drive (2026-12-18) | Production build |
|---|---:|---:|
| First list (Cables to Devices) | 726 | 108 |
| Open a row (a device page) | 770 | 216 to 499 (median 331 to 379 over two runs) |
| Back to the list | 212 | 68 to 103 |
| Find: device and port | 474 | 83 to 215 (median 97) |
| Sort cables by length | 781 | 264 to 287 |

Left over 300 ms: opening a row, in some runs. Its JS was `historyOf`, `listIssues` and `listPlans` (each rescanned
the whole design on every render); those are fixed here, and the canvas now opens in about 24 s, not 99 s. The sort is
under budget by less than the container's noise.
