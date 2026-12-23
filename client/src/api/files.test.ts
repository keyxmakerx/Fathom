import { beforeEach, describe, expect, it, vi } from 'vitest';

const reply = vi.hoisted(() => ({ text: '' }));
vi.mock('./signedFetch', () => ({
  signedFetchWithHeaders: async () => ({ bytes: new TextEncoder().encode(reply.text), headers: new Headers() }),
}));

import { sha256Hex, storeFile } from './files';

const ID = 'f'.repeat(32);

describe('storeFile', () => {
  beforeEach(() => {
    reply.text = '';
  });

  it('takes a picture’s hash and size from the server, which keeps a rewritten copy', async () => {
    const sent = new Uint8Array([1, 2, 3, 4, 5, 6]);
    reply.text = `${ID} image ${'b'.repeat(64)} 4\n`;
    const stored = await storeFile('o', 'd', sent);
    expect(stored).toEqual({ fileId: ID, media: 'image', sha256: 'b'.repeat(64), size: 4 });
    expect(stored.sha256).not.toBe(await sha256Hex(sent));
  });

  it('hashes and sizes what it sent for text and PDF, which the server keeps as they came', async () => {
    const sent = new TextEncoder().encode('notes\n');
    reply.text = `${ID} text\n`;
    expect(await storeFile('o', 'd', sent)).toEqual({ fileId: ID, media: 'text', sha256: await sha256Hex(sent), size: sent.length });
  });

  it('refuses a picture answer without a hash and size, rather than recording the wrong ones', async () => {
    reply.text = `${ID} image\n`;
    await expect(storeFile('o', 'd', new Uint8Array([1]))).rejects.toThrow(/picture upload/);
    reply.text = `${ID} image nothex 4\n`;
    await expect(storeFile('o', 'd', new Uint8Array([1]))).rejects.toThrow(/picture upload/);
  });
});
