import { afterEach, describe, expect, it, vi } from 'vitest';

vi.mock('./signedFetch', () => ({ signedFetch: vi.fn() }));

import { readLp, readU64LE, toHex } from '../crypto/bytes';
import { ApiRefusal } from './errors';
import {
  FirmwareOff,
  declarationBody,
  declareImage,
  firmwareRefusalWords,
  closeFirmwareWindow,
  endSshGrant,
  fetchSshAccess,
  issueFetchLink,
  issueSshGrant,
  listSshGrants,
  listSshGrantsForPlan,
  listFirmwareWindows,
  openFirmwareWindow,
  listFirmware,
  modelsBody,
  modelsProblem,
  parseActivity,
  parseImages,
  sendImageBytes,
  setImageModels,
  shortHash,
  sizeWords,
} from './firmware';
import { signedFetch } from './signedFetch';

const signed = vi.mocked(signedFetch);
const bytes = (v: unknown) => new TextEncoder().encode(JSON.stringify(v));
const HASH = 'ab'.repeat(32);

const COMMANDS = {
  expected_sha256: HASH,
  device_path: '/var/tmp/junos.tgz',
  platform: null,
  family: 'junos',
  sourced: 'summary',
  sourced_note: 'Check them.',
  could_not_establish: [],
  device_hash: { algorithm: 'sha256', compares_with: 'expected_sha256' },
  steps: [{ order: 1, step: 'check space first', command: 'show system storage', note: 'n', run_by: 'operator' }],
};

const IMAGE = {
  image_id: '01JQZ0000000000000000000I1',
  scope_id: 's',
  filename: 'junos.tgz',
  byte_length: 1_400_000_000,
  state: 'staged',
  failed_reason: null,
  created_at_unix: 10,
  staged_at_unix: 20,
  staged_seq: 3,
  sha256: HASH,
  commands: COMMANDS,
};

afterEach(() => {
  signed.mockReset();
  vi.unstubAllGlobals();
});

describe('reading the list', () => {
  it('reads staged, declared and failed images, with or without platform and version', () => {
    const list = parseImages(
      bytes([
        { ...IMAGE, platform: 'junos-ex', version: '21.4R3-S5', models: ['ex2300-24p', 'ex2300-48p'] },
        { ...IMAGE, image_id: 'B', state: 'failed', failed_reason: 'hash_mismatch', sha256: null, commands: null },
      ]),
    );
    expect(list[0]).toMatchObject({ imageId: IMAGE.image_id, state: 'staged', sha256: HASH, platform: 'junos-ex', version: '21.4R3-S5', models: ['ex2300-24p', 'ex2300-48p'], byteLength: 1_400_000_000 });
    expect(list[0]!.commands?.steps[0]).toMatchObject({ step: 'check space first', command: 'show system storage' });
    expect(list[1]).toMatchObject({ state: 'failed', failedReason: 'hash_mismatch', sha256: null, commands: null, platform: null, version: null, models: [] });
  });

  it('refuses a list that is not one', () => {
    expect(() => parseImages(bytes({ no: 1 }))).toThrow('not an array');
    expect(() => parseImages(bytes([{ filename: 'x' }]))).toThrow('image_id');
  });

  it('a bare 404 means firmware is off', async () => {
    signed.mockRejectedValue(new ApiRefusal(404, 'refused', null));
    await expect(listFirmware('o', 's')).rejects.toBeInstanceOf(FirmwareOff);
  });

  it('a 404 that names the scope is a real refusal, not "off"', async () => {
    signed.mockRejectedValue(new ApiRefusal(404, 'no such scope', null));
    await expect(listFirmware('o', 's')).rejects.toBeInstanceOf(ApiRefusal);
  });

  it('asks for the scope path, signed', async () => {
    signed.mockResolvedValue(bytes([]));
    expect(await listFirmware('org 1', 'sc/2')).toEqual([]);
    expect(signed).toHaveBeenCalledWith('GET', '/organisations/org%201/scopes/sc%2F2/firmware');
  });
});

describe('declaring', () => {
  it('writes the body the server reads: filename, length, hash, each length-prefixed', () => {
    const body = declarationBody({ filename: 'junos.tgz', byteLength: 1_400_000_000, sha256: HASH }, false);
    const a = readLp(body);
    expect(new TextDecoder().decode(a.value)).toBe('junos.tgz');
    const b = readLp(a.rest);
    expect(readU64LE(b.value)).toBe(1_400_000_000n);
    const c = readLp(b.rest);
    expect(toHex(c.value)).toBe(HASH);
    expect(c.rest.length).toBe(0);
  });

  it('adds platform and version after the hash when asked', () => {
    const body = declarationBody({ filename: 'a.tgz', byteLength: 5, sha256: HASH, platform: 'junos-ex', version: '21.4R3', models: ['a', 'b'] }, true);
    let r = readLp(body);
    r = readLp(r.rest);
    r = readLp(r.rest);
    const p = readLp(r.rest);
    expect(new TextDecoder().decode(p.value)).toBe('junos-ex');
    const v = readLp(p.rest);
    expect(new TextDecoder().decode(v.value)).toBe('21.4R3');
    expect(new TextDecoder().decode(readLp(v.rest).value)).toBe('a,b');
  });

  it('sends the original name last, after empty labels, when the name was cleaned', () => {
    const body = declarationBody({ filename: 'a_b.tgz', byteLength: 5, sha256: HASH, renamedFrom: 'a b.tgz' }, false);
    let r = readLp(body);
    for (let i = 0; i < 2; i += 1) r = readLp(r.rest);
    const labels: string[] = [];
    for (let i = 0; i < 3; i += 1) {
      r = readLp(r.rest);
      labels.push(new TextDecoder().decode(r.value));
    }
    expect(labels).toEqual(['', '', '']);
    const last = readLp(r.rest);
    expect(new TextDecoder().decode(last.value)).toBe('a b.tgz');
    expect(last.rest.length).toBe(0);
  });

  it('refuses a hash that is not 64 hex characters before anything is sent', () => {
    expect(() => declarationBody({ filename: 'a', byteLength: 1, sha256: 'abc' }, false)).toThrow('64');
  });

  const DECLARED = { image_id: 'I1', filename: 'a', byte_length: 5, upload_path: '/firmware/uploads/I1', upload_token: 'tok', upload_token_header: 'fathom-firmware-upload-token', upload_token_expires_at_unix: 99 };

  const bodyOf = (call: number) => signed.mock.calls[call]![2]!;
  const fields = (b: Uint8Array): string[] => {
    const out: string[] = [];
    for (let r = b; r.length > 0; ) {
      const f = readLp(r);
      out.push(new TextDecoder().decode(f.value));
      r = f.rest;
    }
    return out;
  };

  it('sends the six-field body once, with no retry, when platform, version or models is set', async () => {
    signed.mockResolvedValueOnce(bytes(DECLARED));
    const out = await declareImage('o', 's', { filename: 'a.tgz', byteLength: 5, sha256: HASH, platform: 'eos', version: '4.30.2F', models: ['DCS-7050', 'DCS-7060'] });
    expect(out).toMatchObject({ imageId: 'I1', uploadPath: '/firmware/uploads/I1', uploadToken: 'tok' });
    expect(signed).toHaveBeenCalledTimes(1);
    const f = fields(bodyOf(0));
    expect(f).toHaveLength(6);
    expect(f[0]).toBe('a.tgz');
    expect(f.slice(3)).toEqual(['eos', '4.30.2F', 'DCS-7050,DCS-7060']);
  });

  it('sends an empty field for each one not given, as long as any is', async () => {
    signed.mockResolvedValueOnce(bytes(DECLARED));
    await declareImage('o', 's', { filename: 'a.tgz', byteLength: 5, sha256: HASH, models: ['A'] });
    expect(fields(bodyOf(0)).slice(3)).toEqual(['', '', 'A']);
  });

  it('sends the three-field body when none is set', async () => {
    signed.mockResolvedValueOnce(bytes(DECLARED));
    await declareImage('o', 's', { filename: 'a.tgz', byteLength: 5, sha256: HASH });
    expect(fields(bodyOf(0))).toHaveLength(3);
  });

  it('does not retry any refusal, a 400 on the declaration body included', async () => {
    signed.mockRejectedValue(new ApiRefusal(400, 'the declaration body is not the shape it must be', null));
    await expect(declareImage('o', 's', { filename: 'a.tgz', byteLength: 5, sha256: HASH, platform: 'eos' })).rejects.toBeInstanceOf(ApiRefusal);
    expect(signed).toHaveBeenCalledTimes(1);
  });
});

describe('the models of an image', () => {
  it('writes exactly the canonical body with a trailing newline', () => {
    expect(new TextDecoder().decode(modelsBody(['A', 'B']))).toBe('{"models":["A","B"]}\n');
    expect(new TextDecoder().decode(modelsBody([]))).toBe('{"models":[]}\n');
  });

  it('PUTs it signed to the image path and reads the answer', async () => {
    signed.mockResolvedValue(bytes({ image_id: 'I 1', models: ['A'], changed: true, changed_seq: 7 }));
    const done = await setImageModels('org 1', 'I 1', ['A']);
    expect(done).toEqual({ imageId: 'I 1', models: ['A'], changed: true, changedSeq: 7 });
    expect(signed.mock.calls[0]![0]).toBe('PUT');
    expect(signed.mock.calls[0]![1]).toBe('/organisations/org%201/firmware/I%201/models');
    expect(new TextDecoder().decode(signed.mock.calls[0]![2])).toBe('{"models":["A"]}\n');
  });

  it('reads an unchanged answer, which has no sequence', async () => {
    signed.mockResolvedValue(bytes({ image_id: 'I1', models: [], changed: false, changed_seq: null }));
    expect(await setImageModels('o', 'I1', [])).toMatchObject({ changed: false, changedSeq: null });
  });

  it('applies the server rule before sending anything', async () => {
    expect(modelsProblem(['EX2300-24P', 'a.b/c+d_e'])).toBeNull();
    expect(modelsProblem([])).toBeNull();
    expect(modelsProblem(Array.from({ length: 16 }, (_, i) => `m${i}`))).toBeNull();
    expect(modelsProblem(Array.from({ length: 17 }, (_, i) => `m${i}`))).toMatch(/at most 16/);
    expect(modelsProblem(['has space'])).toMatch(/not a model id/);
    expect(modelsProblem([''])).toMatch(/not a model id/);
    expect(modelsProblem(['x'.repeat(65)])).toMatch(/not a model id/);
    expect(modelsProblem(['x'.repeat(64)])).toBeNull();
    expect(modelsProblem(['A', 'B', 'A'])).toMatch(/twice/);
    await expect(setImageModels('o', 'I1', ['a,b'])).rejects.toThrow('not a model id');
    expect(signed).not.toHaveBeenCalled();
  });

  it('a 403 says steward access is needed', () => {
    expect(firmwareRefusalWords(new ApiRefusal(403, 'not authorised', null), 'link')).toMatch(/steward/);
  });
});

describe('the commands the server writes per platform', () => {
  it('reads family, platform, what could not be established and the device hash', () => {
    const ios = { ...COMMANDS, platform: 'ios-xe', family: 'ios-xe', sourced: 'vendor_docs', could_not_establish: ['an on-device SHA-256 command on IOS XE'], device_hash: { algorithm: 'sha512', compares_with: 'vendor_published_sha512' } };
    const [img] = parseImages(bytes([{ ...IMAGE, commands: ios }]));
    expect(img!.commands).toMatchObject({ platform: 'ios-xe', family: 'ios-xe', sourced: 'vendor_docs', couldNotEstablish: ['an on-device SHA-256 command on IOS XE'], deviceHash: { algorithm: 'sha512', comparesWith: 'vendor_published_sha512' } });
  });

  it('reads each by-hand way with its Windows and Linux steps, and none from an older server', () => {
    const step = (at: string, command: string) => ({ order: 1, at, step: 's', command, note: 'why', run_by: 'operator' });
    const byHand = {
      ways: [
        { way: 'scp', label: 'Over SSH', warning: null, windows: [step('computer', 'Get-FileHash .\\j.tgz -Algorithm SHA256')], linux: [step('computer', 'sha256sum j.tgz'), { ...step('device', 'feature scp-server'), order: 2 }] },
        { way: 'tftp', label: 'TFTP (old way)', warning: 'No login (RFC 1350).', windows: [step('computer', '')], linux: [step('computer', 'sudo apt install tftpd-hpa')] },
        { way: 'usb', label: 'USB stick', warning: null, windows: [], linux: [] },
      ],
      sourced_note: 'Read on 2026-10-25',
      could_not_establish: ['a', ''],
    };
    const [img] = parseImages(bytes([{ ...IMAGE, commands: { ...COMMANDS, by_hand: byHand } }]));
    const hand = img!.commands?.byHand;
    expect(hand).toMatchObject({ sourcedNote: 'Read on 2026-10-25', couldNotEstablish: ['a'] });
    expect(hand?.ways.map((w) => w.way)).toEqual(['scp', 'tftp']);
    expect(hand?.ways[0]?.linux.map((s) => s.at)).toEqual(['computer', 'device']);
    expect(hand?.ways[0]?.windows[0]?.command).toBe('Get-FileHash .\\j.tgz -Algorithm SHA256');
    expect(hand?.ways[0]?.warning).toBeNull();
    expect(hand?.ways[1]?.warning).toBe('No login (RFC 1350).');
    const [old] = parseImages(bytes([{ ...IMAGE, commands: COMMANDS }]));
    expect(old!.commands?.byHand).toBeNull();
    const [unknown] = parseImages(bytes([{ ...IMAGE, commands: { ...COMMANDS, by_hand: null } }]));
    expect(unknown!.commands?.byHand).toBeNull();
  });

  it('reads an unknown platform: no steps, sourced none', () => {
    const [img] = parseImages(bytes([{ ...IMAGE, commands: { ...COMMANDS, platform: 'frr', family: 'unknown', sourced: 'none', steps: [], device_path: null } }]));
    expect(img!.commands).toMatchObject({ family: 'unknown', sourced: 'none', steps: [], devicePath: '', platform: 'frr' });
  });
});

describe('the one-time link', () => {
  it('reads the url, the hash and when it ends', async () => {
    signed.mockResolvedValue(bytes({ image_id: 'I1', filename: 'a.tgz', byte_length: 5, sha256: HASH, fetch_url: 'https://fathom.example/firmware/fetch/abc', fetch_token_id: 't', fetch_url_expires_at_unix: 1234, issued_seq: 1, allowed_sources: ['10.0.0.5/32', '10.1.0.0/24'], commands: COMMANDS }));
    const link = await issueFetchLink('org', 'I1', 'W1', ['10.1.0.0/24', '10.0.0.5']);
    expect(link).toMatchObject({ url: 'https://fathom.example/firmware/fetch/abc', expiresAtUnix: 1234, sha256: HASH });
    expect(link.commands?.expectedSha256).toBe(HASH);
    expect(link.allowedSources).toEqual(['10.0.0.5/32', '10.1.0.0/24']);
    expect(signed).toHaveBeenCalledWith('POST', '/organisations/org/firmware/I1/fetch-urls', expect.anything());
    // The body carries the sorted list and the window, in canonical order.
    const body = new TextDecoder().decode(signed.mock.calls.at(-1)![2] as Uint8Array);
    expect(body).toBe('{"allowed_sources":["10.0.0.5","10.1.0.0/24"],"window":"W1"}\n');
  });
});

describe('SCP/SFTP access (the opt-in add-on)', () => {
  it('reads that the add-on is off, or its host, port and host key', async () => {
    signed.mockResolvedValue(bytes({ enabled: false }));
    expect(await fetchSshAccess('org')).toEqual({ enabled: false, host: '', port: 0, hostKeySha256: null });
    signed.mockResolvedValue(bytes({ enabled: true, host: 'fw.example', port: 2222, host_key_sha256: 'SHA256:abc' }));
    expect(await fetchSshAccess('org')).toEqual({ enabled: true, host: 'fw.example', port: 2222, hostKeySha256: 'SHA256:abc' });
    expect(signed).toHaveBeenCalledWith('GET', '/organisations/org/firmware/ssh-access');
    signed.mockResolvedValue(bytes({ enabled: true, host: 'fw.example', port: 2222, host_key_sha256: null }));
    expect((await fetchSshAccess('org')).hostKeySha256).toBeNull();
  });

  it('asks from a sorted list inside a window, and reads the one-time password out of the answer', async () => {
    signed.mockResolvedValue(
      bytes({ grant: 'G1', password: 'pw-shown-once', sftp_user: 'wsftp', scp_user: 'wscp', sftp_url: 'sftp://wsftp@h:2222/a.tgz', scp_url: 'scp://wscp@h:2222/a.tgz', file: 'a.tgz', host: 'h', port: 2222, host_key_sha256: 'SHA256:abc', allowed_sources: ['10.0.0.5/32'], expires_at_unix: 77 }),
    );
    const g = await issueSshGrant('org', 'I1', 'W1', ['10.1.0.0/24', '10.0.0.5']);
    expect(g).toMatchObject({ grant: 'G1', password: 'pw-shown-once', sftpUser: 'wsftp', scpUser: 'wscp', file: 'a.tgz', expiresAtUnix: 77, allowedSources: ['10.0.0.5/32'] });
    expect(signed).toHaveBeenCalledWith('POST', '/organisations/org/firmware/I1/ssh-grants', expect.anything());
    const body = new TextDecoder().decode(signed.mock.calls.at(-1)![2] as Uint8Array);
    expect(body).toBe('{"allowed_sources":["10.0.0.5","10.1.0.0/24"],"window":"W1"}\n');
  });
});

describe('SCP/SFTP grants in use (Steward)', () => {
  it('reads a plan\'s grants by plan, so one still ending after Done (a closed window) is still listed', async () => {
    const base = { image: 'I1', sftp_user: 'wa', scp_user: 'wb', allowed_sources: ['10.0.0.5/32'], expires_at_unix: 9, issued_at_unix: 3 };
    signed.mockResolvedValue(bytes({ grants: [{ ...base, grant: 'G1', ending: true }] }));
    const got = await listSshGrantsForPlan('org', 'D1', 'P:1');
    expect(got.map((g) => [g.grant, g.ending])).toEqual([['G1', true]]);
    expect(signed).toHaveBeenCalledWith('GET', '/organisations/org/firmware/ssh-grants/plan/D1/P%3A1');
  });

  it('reads a grant that is still ending and one the helper could not make, and Done\'s count', async () => {
    const base = { image: 'I1', sftp_user: 'wa', scp_user: 'wb', allowed_sources: ['10.0.0.5/32'], expires_at_unix: 9, issued_at_unix: 3 };
    signed.mockResolvedValue(bytes({ grants: [{ ...base, grant: 'G1', ending: true }, { ...base, grant: 'G2', failed: 'image could not be copied' }, { ...base, grant: 'G3', failed: 42 }] }));
    const got = await listSshGrants('org', 'W1');
    expect(got.map((g) => [g.grant, g.ending, g.failed])).toEqual([['G1', true, null], ['G2', false, 'image could not be copied'], ['G3', false, null]]);
    signed.mockResolvedValue(bytes({ closed: true, urls_voided: 2, ssh_still_ending: 1 }));
    expect(await closeFirmwareWindow('org', 'D1', 'P1')).toEqual({ closed: true, urlsVoided: 2, sshStillEnding: 1 });
    signed.mockResolvedValue(bytes({ closed: true, urls_voided: 0 }));
    expect((await closeFirmwareWindow('org', 'D1', 'P1')).sshStillEnding).toBe(0);
  });

  it('reads the live ones without any secret, and ends one', async () => {
    signed.mockResolvedValue(bytes({ grants: [{ grant: 'G1', image: 'I1', sftp_user: 'wa', scp_user: 'wb', allowed_sources: ['10.0.0.5/32'], expires_at_unix: 9, issued_at_unix: 3 }] }));
    expect(await listSshGrants('org', 'W1')).toEqual([{ grant: 'G1', image: 'I1', sftpUser: 'wa', scpUser: 'wb', allowedSources: ['10.0.0.5/32'], expiresAtUnix: 9, issuedAtUnix: 3, ending: false, failed: null }]);
    expect(signed).toHaveBeenCalledWith('GET', '/organisations/org/firmware/ssh-grants/W1');
    signed.mockResolvedValue(bytes({ ended: true }));
    expect(await endSshGrant('org', 'G1')).toEqual({ ended: true });
    expect(signed).toHaveBeenCalledWith('POST', '/organisations/org/firmware/ssh-grants/G1/end');
    signed.mockResolvedValue(bytes({ ended: false }));
    expect(await endSshGrant('org', 'G1')).toEqual({ ended: false });
  });
});

describe('firmware windows', () => {
  it('opens one for a plan in a design, and says when it ends', async () => {
    signed.mockResolvedValue(bytes({ window: 'W1', expires_at_unix: 99, opened_seq: 4, design: 'D1', plan: 'p' }));
    const w = await openFirmwareWindow('org', 'D1', 'maintenance-plan:P1');
    expect(w).toEqual({ window: 'W1', plan: 'maintenance-plan:P1', expiresAtUnix: 99 });
    expect(signed).toHaveBeenCalledWith('POST', '/organisations/org/firmware/windows', expect.anything());
  });
  it('closes it and counts the links that stopped working', async () => {
    signed.mockResolvedValue(bytes({ closed: true, urls_voided: 2 }));
    expect(await closeFirmwareWindow('org', 'D1', 'p')).toEqual({ closed: true, urlsVoided: 2, sshStillEnding: 0 });
    expect(signed).toHaveBeenCalledWith('POST', '/organisations/org/firmware/windows/close', expect.anything());
  });
  it('lists the windows open in a design', async () => {
    signed.mockResolvedValue(bytes({ windows: [{ window: 'W1', plan: 'p', expires_at_unix: 5 }] }));
    expect(await listFirmwareWindows('org', 'D1')).toEqual([{ window: 'W1', plan: 'p', expiresAtUnix: 5 }]);
    expect(signed).toHaveBeenCalledWith('GET', '/organisations/org/firmware/windows/D1');
  });
});

describe('sending the bytes', () => {
  class FakeXhr {
    static last: FakeXhr;
    status = 200;
    responseText = '';
    headers: Record<string, string> = {};
    upload: { onprogress: ((e: { loaded: number; total: number; lengthComputable: boolean }) => void) | null } = { onprogress: null };
    onload: (() => void) | null = null;
    onerror: (() => void) | null = null;
    onabort: (() => void) | null = null;
    opened: [string, string] | null = null;
    body: unknown;
    constructor() {
      FakeXhr.last = this;
    }
    open(m: string, u: string) {
      this.opened = [m, u];
    }
    setRequestHeader(k: string, v: string) {
      this.headers[k] = v;
    }
    send(b: unknown) {
      this.body = b;
    }
    abort() {
      this.onabort?.();
    }
  }
  const declared = { imageId: 'I1', uploadPath: '/firmware/uploads/I1', uploadToken: 'tok', tokenHeader: 'fathom-firmware-upload-token', expiresAtUnix: 0 };

  it('posts the File itself with the token in the header, and reports progress', async () => {
    vi.stubGlobal('XMLHttpRequest', FakeXhr);
    const file = new File([new Uint8Array(10)], 'a.tgz');
    const seen: number[] = [];
    const done = sendImageBytes(declared, file, (sent) => seen.push(sent));
    const x = FakeXhr.last;
    expect(x.opened).toEqual(['POST', '/firmware/uploads/I1']);
    expect(x.headers['fathom-firmware-upload-token']).toBe('tok');
    expect(x.body).toBe(file);
    x.upload.onprogress?.({ loaded: 4, total: 10, lengthComputable: true });
    x.responseText = JSON.stringify(IMAGE);
    x.onload?.();
    expect((await done)?.state).toBe('staged');
    expect(seen).toEqual([4]);
  });

  it('carries the server refusal as it was said', async () => {
    vi.stubGlobal('XMLHttpRequest', FakeXhr);
    const done = sendImageBytes(declared, new File([new Uint8Array(1)], 'a'), () => {});
    const x = FakeXhr.last;
    x.status = 409;
    x.responseText = 'NOTHING WAS STAGED. 5 bytes arrived against a declared 5, and the SHA-256 of what arrived did not match what was declared.\n';
    x.onload?.();
    await expect(done).rejects.toMatchObject({ status: 409 });
    await done.catch((e) => expect(firmwareRefusalWords(e)).toMatch(/^NOTHING WAS STAGED/));
  });
});

describe('sendImageBytes, the edges', () => {
  class Xhr {
    static made = 0;
    static last: Xhr;
    status = 200;
    responseText = '';
    upload = { onprogress: null as unknown };
    onload: (() => void) | null = null;
    onerror: (() => void) | null = null;
    onabort: (() => void) | null = null;
    sent = false;
    constructor() {
      Xhr.made += 1;
      Xhr.last = this;
    }
    open() {}
    setRequestHeader() {}
    send() {
      this.sent = true;
    }
    abort() {
      this.onabort?.();
    }
  }
  const declared = { imageId: 'I1', uploadPath: '/firmware/uploads/I1', uploadToken: 'tok', tokenHeader: 'fathom-firmware-upload-token', expiresAtUnix: 0 };

  it('sends nothing when the signal was stopped before the call', async () => {
    vi.stubGlobal('XMLHttpRequest', Xhr);
    Xhr.made = 0;
    const stop = new AbortController();
    stop.abort();
    await expect(sendImageBytes(declared, new File([new Uint8Array(1)], 'a'), () => {}, stop.signal)).rejects.toThrow('The upload was stopped.');
    expect(Xhr.made).toBe(0);
  });

  it('says so when a success answer cannot be read, rather than resolve as nothing', async () => {
    vi.stubGlobal('XMLHttpRequest', Xhr);
    const done = sendImageBytes(declared, new File([new Uint8Array(1)], 'a'), () => {});
    Xhr.last.responseText = '<html>proxy</html>';
    Xhr.last.onload?.();
    await expect(done).rejects.toThrow(/answer could not be read.*if this one is there, it was staged/);
  });

  it('still resolves as nothing for an empty success answer', async () => {
    vi.stubGlobal('XMLHttpRequest', Xhr);
    const done = sendImageBytes(declared, new File([new Uint8Array(1)], 'a'), () => {});
    Xhr.last.onload?.();
    await expect(done).resolves.toBeNull();
  });
});

describe('words', () => {
  it('says 403 plainly', () => {
    expect(firmwareRefusalWords(new ApiRefusal(403, 'not authorised', null))).toBe('Only a steward can do this. Ask someone with steward access.');
    expect(firmwareRefusalWords(new FirmwareOff())).toBe('Firmware is off on this server.');
    expect(firmwareRefusalWords(new Error('boom'))).toBe('boom');
  });
  it('writes sizes and hashes short', () => {
    expect(sizeWords(1_400_000_000)).toBe('1.4 GB');
    expect(sizeWords(812_000_000)).toBe('812 MB');
    expect(sizeWords(900)).toBe('900 bytes');
    expect(shortHash(HASH)).toBe('abab…abab');
    expect(shortHash(null)).toBe('');
  });
});

describe('the activity list', () => {
  it('reads a window entry, which has no image, beside an image entry', () => {
    const bytes = new TextEncoder().encode(
      JSON.stringify([
        { seq: 9, type: 'firmware_window_opened', at_unix: 5, by_name: 'Ana', design: 'D', plan: 'maintenance-plan:P', window: 'W', expires_at_unix: 99 },
        { seq: 8, type: 'firmware_staged', at_unix: 4, image: 'IMG', by_name: null, filename: 'a.tgz' },
      ]),
    );
    const list = parseActivity(bytes);
    expect(list.map((a) => [a.type, a.imageId])).toEqual([
      ['firmware_window_opened', null],
      ['firmware_staged', 'IMG'],
    ]);
  });
});
