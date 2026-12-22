// #444 P2: a BIG-IP HA pair, pasted unit by unit through the REAL built client against a REAL local server, with the
// network off for everything but that server. The first unit's paste is added as a device; the second unit's paste
// names the same sync-failover group, and the card offers to join the pair as its second unit. The drive checks that:
//   - the card names the pair and the first unit, and lists what agrees, what is the unit's own and what reads
//     differently, with no credential from either paste;
//   - Join stores it: after a reload, read back from the server, Inventory lists each unit's chassis by its own name;
//   - no request body the page sent holds a credential from either paste (the gate ran in the page, on both).
// Screenshots of the join card, light and dark, land in FATHOM_SHOTS (default /tmp/bigip-ha-shots/).
//
//   node scripts/drive-bigip-ha-pair.mjs
//
// Needs what scripts/drive-bigip-paste.mjs needs. Its database is FATHOM_DRIVE_DB (default fathom_bigip_ha).
import { mkdirSync } from 'node:fs';
import { check, fails } from './drive-lib/kit.mjs';
import { STEWARD_ADDRESS, realStack } from './drive-lib/realServer.mjs';
import { freePort } from './drive-lib/run.mjs';

const pw = await import(process.env.PW_PLAYWRIGHT || '/opt/node22/lib/node_modules/playwright/index.js');
const { chromium } = pw.default ?? pw;
const CHROME = process.env.PW_CHROMIUM || '/opt/pw-browsers/chromium';
const SHOTS = (process.env.FATHOM_SHOTS ?? '/tmp/bigip-ha-shots') + '/';
mkdirSync(SHOTS, { recursive: true });

const stack = realStack({ port: await freePort(), database: process.env.FATHOM_DRIVE_DB ?? 'fathom_bigip_ha', name: 'bigip-ha' });
const settle = (page, ms = 600) => page.waitForTimeout(ms);

// Real-length monitor passwords, as a person types them, and an SNMP community each.
const SECRETS = ['Mq7vR2pX9kLwT4', 'Zt4nB8qY1cHsV6', 'Lab-RO-2026a', 'Lab-RO-2026b'];
const UNIT = (host, own, secret, community, failback) => `sys global-settings {
    hostname ${host}
}
cm device-group /Common/lb-pair1 {
    devices {
        /Common/bigip-a.example.net { }
        /Common/bigip-b.example.net { }
    }
    network-failover enabled
    type sync-failover
}
cm traffic-group /Common/traffic-group-1 {
    auto-failback-enabled ${failback}
    unit-id 1
}
net interface 1.1 { }
net interface 1.2 { }
net vlan /Common/external {
    interfaces {
        1.1 { }
    }
    tag 10
}
net vlan /Common/internal {
    interfaces {
        1.2 { }
    }
    tag 20
}
net self /Common/self_${host.slice(0, 7)} {
    address ${own}/24
    traffic-group /Common/traffic-group-local-only
    vlan internal
}
net self /Common/self_float {
    address 10.20.0.10/24
    traffic-group /Common/traffic-group-1
    vlan internal
}
ltm monitor http /Common/web_check {
    password ${secret}
}
ltm pool /Common/web_pool {
    members {
        /Common/web1:80 {
            address 10.20.0.21
        }
        /Common/web2:80 {
            address 10.20.0.22
        }
    }
}
ltm virtual /Common/vs_web {
    destination /Common/203.0.113.10:443
    ip-protocol tcp
    pool /Common/web_pool
}
sys snmp {
    communities {
        c1 {
            community-name ${community}
        }
    }
}
`;
const A_TEXT = UNIT('bigip-a.example.net', '10.20.0.11', SECRETS[0], SECRETS[2], 'disabled');
// The second unit, mid-change: its traffic group fails back, the first's does not.
const B_TEXT = UNIT('bigip-b.example.net', '10.20.0.12', SECRETS[1], SECRETS[3], 'enabled');

async function main() {
  const browser = await chromium.launch({ executablePath: CHROME, args: ['--no-sandbox'] });
  try {
    const ctx = await browser.newContext({ viewport: { width: 1440, height: 900 }, deviceScaleFactor: 2 });
    const pubkey = await stack.makeBrowserKey(ctx, STEWARD_ADDRESS);
    stack.seedSteward(pubkey);
    await stack.startServer();
    // The network is off: the local server answers, nothing else does.
    const local = new URL(stack.URL_).host;
    const blocked = [];
    await ctx.route((url) => url.host !== local, (route) => {
      blocked.push(route.request().url());
      return route.abort('internetdisconnected');
    });
    const sent = [];
    ctx.on('request', (r) => {
      const body = r.postDataBuffer();
      if (body) sent.push({ url: r.url(), body });
    });
    await runProof(ctx, sent);
    check('B1. the page asked for nothing off this machine', blocked.length === 0, blocked.join(' | '));
  } finally {
    await browser.close();
  }
}

async function runProof(ctx, sent) {
  const A = await ctx.newPage();
  const errors = [];
  A.on('pageerror', (e) => errors.push(String(e)));
  const shot = async (name) => {
    await A.mouse.move(2, 2);
    await settle(A, 300);
    await A.screenshot({ path: `${SHOTS}${name}.png` });
    console.log('    wrote ' + SHOTS + name + '.png');
  };
  const paste = (text) =>
    A.evaluate((t) => {
      const data = new DataTransfer();
      data.setData('text/plain', t);
      document.dispatchEvent(new ClipboardEvent('paste', { clipboardData: data, bubbles: true }));
    }, text);
  const goCanvas = async () => {
    await A.locator('.shell-bar__tab', { hasText: 'Canvas' }).click();
    await A.locator('.react-flow').first().waitFor({ timeout: 20000 });
  };
  const leaks = (text) => SECRETS.filter((s) => text.includes(s));
  const card = A.getByTestId('paste-card');

  await stack.signIn(A);
  await A.getByRole('button', { name: 'New design' }).first().click();
  await A.getByTestId('shell-pill').waitFor({ timeout: 20000 });
  await goCanvas();

  await paste(A_TEXT);
  await card.getByTestId('paste-destroyed').waitFor({ timeout: 30000 });
  const first = (await card.innerText()).replace(/\s+/g, ' ');
  check('H1. the first unit is offered as a new device', /new device/i.test(first) && !/join/i.test(first), first);
  await card.getByRole('button', { name: 'Add', exact: true }).click();
  await settle(A, 1500);

  await paste(B_TEXT);
  await card.getByTestId('paste-pair').waitFor({ timeout: 30000 });
  const said = (await card.innerText()).replace(/\s+/g, ' ');
  console.log('    the card says: ' + said);
  check('H2. the card offers to join lb-pair1 beside bigip-a', /join lb-pair1 as its second unit, beside bigip-a\.example\.net/i.test(said), said);
  check('H3. it lists what agrees, the unit\'s own self IP and only the traffic group as reading differently',
    /same as bigip-a/i.test(said) && said.includes('self_bigip-b') && /reads differently traffic-group-1\. /i.test(said), said);
  check('H4. no credential from either paste is on the card', leaks(said).length === 0, leaks(said).join(', '));
  await shot('bigip-ha-join-card-light');
  await A.emulateMedia({ colorScheme: 'dark' });
  await shot('bigip-ha-join-card-dark');
  await A.emulateMedia({ colorScheme: 'light' });

  await card.getByRole('button', { name: 'Join', exact: true }).click();
  await settle(A, 2000);
  const note = (await A.getByTestId('live-note').allInnerTexts()).join(' | ');
  check('H5. Join stores it: the card closes and nothing is refused', (await A.getByTestId('paste-card').count()) === 0 && note === '', note);
  // Join selects the new unit; the shots show the pair as it rests, with nothing selected.
  await A.keyboard.press('Escape');
  await settle(A, 300);
  // Sign-off f5-ha-join-look, answer A: the second unit is drawn beside the first, tied as its pair,
  // marked not placed yet by its outline and words as well as colour.
  const unplaced = A.locator('.free-box--unplaced');
  await unplaced.first().waitFor({ timeout: 10000 }).catch(() => {});
  const boxes = await A.locator('.free-box').count();
  const marked = (await unplaced.allInnerTexts()).map((t) => t.replace(/\s+/g, ' ').trim());
  const ties = await A.locator('.free-line--pair').count();
  const style = await unplaced.first().evaluate((el) => getComputedStyle(el).borderStyle).catch(() => '');
  check('H9. after Join both units are on the canvas, the second beside the first, dashed, saying it is not placed yet, tied as a pair',
    boxes === 2 && marked.length === 1 && /not placed yet/i.test(marked[0] ?? '') && /bigip-b\.example\.net/.test(marked[0] ?? '') && style === 'dashed' && ties === 1,
    `${boxes} boxes, marked ${JSON.stringify(marked)}, border ${style}, ${ties} tie(s)`);
  const near = async (name) => {
    const rects = await A.locator('.free-box').evaluateAll((els) => els.map((el) => el.getBoundingClientRect().toJSON()));
    if (rects.length === 0) return shot(name);
    const x = Math.min(...rects.map((r) => r.x)) - 120;
    const y = Math.min(...rects.map((r) => r.y)) - 80;
    const w = Math.max(...rects.map((r) => r.right)) + 120 - x;
    const h = Math.max(...rects.map((r) => r.bottom)) + 80 - y;
    await A.mouse.move(2, 2);
    await settle(A, 300);
    await A.screenshot({ path: `${SHOTS}${name}.png`, clip: { x: Math.max(0, x), y: Math.max(0, y), width: w, height: h } });
    console.log('    wrote ' + SHOTS + name + '.png');
  };
  await shot('bigip-ha-joined-canvas-light');
  await near('bigip-ha-joined-pair-light');
  await A.emulateMedia({ colorScheme: 'dark' });
  await shot('bigip-ha-joined-canvas-dark');
  await near('bigip-ha-joined-pair-dark');
  await A.emulateMedia({ colorScheme: 'light' });

  await settle(A, 2000);
  await A.reload({ waitUntil: 'domcontentloaded' });
  await A.getByTestId('shell-pill').waitFor({ timeout: 30000 });
  await A.locator('.shell-bar__tab', { hasText: 'Inventory' }).click();
  await A.locator('.inventory-place').first().waitFor({ timeout: 20000 });
  await A.locator('.inventory-place button', { hasText: /^Devices/ }).first().click();
  await settle(A, 500);
  const rows = (await A.locator('.inv-table__row').allInnerTexts()).map((t) => t.replace(/\s+/g, ' ').trim());
  await shot('bigip-ha-inventory-light');
  const units = rows.filter((r) => /bigip-/.test(r));
  check('H6. after a reload, the pair lists both units, each by its own name',
    units.length === 2 && units.some((r) => r.startsWith('bigip-a.example.net')) && units.some((r) => r.startsWith('bigip-b.example.net')), rows.join(' | '));
  const notPlaced = (await A.locator('.inventory-place button', { hasText: /^Not placed/ }).first().innerText()).replace(/\s+/g, ' ');
  check('H10. both units are still listed under Not placed', /\b2$/.test(notPlaced.trim()), notPlaced);

  const carried = sent.filter((r) => leaks(r.body.toString('latin1')).length > 0).map((r) => r.url);
  check('H7. no request the page sent carries a credential from either paste', carried.length === 0, carried.join(' | '));
  check('H8. the page did send the join to its own server', sent.some((r) => r.body.toString('latin1').includes('self_bigip-b')), `${sent.length} requests with a body`);
  check('F1. no page errors', errors.length === 0, errors.join(' | '));
}

try {
  await main();
} catch (error) {
  console.error(error);
  check('the run completed without throwing', false, String(error));
  console.log(stack.log.slice(-3000));
} finally {
  await stack.cleanup();
}
console.log(fails.length === 0 ? '\nALL PASS' : `\nFAIL: ${fails.length} check(s) failed`);
for (const f of fails) console.log('  - ' + f);
process.exit(fails.length === 0 ? 0 : 1);
