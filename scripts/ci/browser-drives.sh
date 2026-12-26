#!/usr/bin/env bash
# Run the browser drives CI keeps green: the core paths a new person walks, each driven in a real
# Chromium. Sequential, so the log reads in order; each drive picks its own port (`drive-lib/run.mjs`).
# Every drive runs even if an earlier one fails, so one run says everything that is broken; the
# exit status is non-zero if any failed. Usage: scripts/ci/browser-drives.sh [name ...]
#
# Needs what the drives themselves need (see each file's header): PostgreSQL on 127.0.0.1:5432 with the
# fathom_test role, `cargo build -p fathom-server --locked`, `bash scripts/build-wasm.sh`, a built client
# (`cd client && npm ci --ignore-scripts && npm run build`), and PW_PLAYWRIGHT / PW_CHROMIUM.
#
# Two kinds. The REAL-SERVER drives start the built fathom-server on a database they create and
# drop, and drive the built client through it: first run, sign-in, an organisation, a site, a design, a
# saved device, two browsers on one design. The HARNESS drives mount the real client over a scene with
# the network answered in the page (scripts/drive-lib/harness.tsx), the way the client's own tests do:
# the sample, Inventory, opening a device, a paste through the redaction gate, a maintenance plan.
#
# `name@part` runs scripts/drive-name.mjs with FATHOM_DRIVE_PART=part (one drive file, several proofs).
#
# Flaky drives are fixed, never dropped from this list. Add a drive here only after it has passed twice
# in a row on a loaded machine (scripts/drive-lib/cpuThrottle.mjs slows the browser for that).
set -uo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."

DRIVES=(
  sample            # the sample opens, a trace crosses two switches, the first steps tick
  inventory         # the table, an edit, a bulk tag, print
  open-device       # a double-click opens a device; Inside, Config, a paste through the card
  config-drawer     # a paste: every credential destroyed at the gate, none on the page or in a request
  plans             # a maintenance plan from planning to recorded
  fresh-install     # first run to a saved device: setup password, organisation, site, design
  signed-in-browsers # sign-in on a second browser, and the signed-in list
  first-design      # a saved design, two browsers editing it live
  add-equipment     # opening the sample and the equipment list against the real server
  two-custodies     # one person with two custodies: account and operator sign-ins
  people            # add people, a Steward invited and confirmed, remove access (ADR-0065)
  people@50         # whole-organisation Remove, Signed-in browsers, make a Steward, Share invite (#50)
  people@50b        # view links and AI and API (#50 part two)
  paste-real        # config pastes saved by the real server: every paste door, OPNsense config.xml through the after-gate backstop
  purchases         # signed access, a purchase, receiving at a desk and a phone; a receiver is sent no price (ADR-0111)
  purchases-placing # received items into a design: undo, put back, Unsorted, two people after one item
  purchases-access  # start an order from low stock; Purchases access on the team and person pages
  warranty          # warranty dates, the copy across, the list, and the reminder read off a local relay (ADR-0110)
  node-identity     # a select or a drag redraws only the devices it changed (#72)
  faces             # the face editor, and a phone opens a device the quick card must not cover (#481)
)
[ "$#" -gt 0 ] && DRIVES=("$@")

failed=()
total_start=$(date +%s)
for d in "${DRIVES[@]}"; do
  echo "::group::drive-$d"
  start=$(date +%s)
  name="${d%%@*}"
  part=""
  [ "$name" != "$d" ] && part="${d#*@}"
  if FATHOM_DRIVE_PART="$part" node "scripts/drive-$name.mjs"; then result=passed; else result=FAILED; failed+=("$d"); fi
  echo "::endgroup::"
  echo "drive-$d $result in $(( $(date +%s) - start ))s"
done
echo "all drives took $(( $(date +%s) - total_start ))s"
if [ "${#failed[@]}" -gt 0 ]; then
  echo "FAILED: ${failed[*]}"
  exit 1
fi
