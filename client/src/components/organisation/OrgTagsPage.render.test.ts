import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it } from 'vitest';

import { parseEstate, type OrgTagUse, type TagEstate } from '../../api/orgTags';
import { formerOf, nearTag, OrgTagsView, reachedWords, whereWords } from './OrgTagsPage';

// Steward › Tags (sign-off d86): what the page says, given what the server answered.

const noop = () => undefined;
const tag = (over: Partial<OrgTagUse>): OrgTagUse => ({ id: 't1', name: 'pci', meaning: 'In scope for card payments', designs: 4, things: 61, was: [], ...over });

const estate: TagEstate = {
  tags: [tag({}), tag({ id: 't2', name: 'edge', meaning: null, designs: 9, things: 23 })],
  loose: [
    { name: 'cctv', designs: [{ design: 'd1', designName: 'House', things: 6 }] },
    {
      name: 'PCI-DSS',
      designs: [
        { design: 'd2', designName: 'Branch-Leeds', things: 3 },
        { design: 'd3', designName: null, things: 1 },
      ],
    },
  ],
  designs: 12,
  behind: 0,
};

function render(data: TagEstate, notice: string | null = null): string {
  return renderToStaticMarkup(
    createElement(OrgTagsView, {
      data,
      busy: false,
      notice,
      refusal: null,
      onCreate: noop,
      onEdit: noop,
      onDelete: noop,
      onJoin: noop,
      onMerge: noop,
      onClear: noop,
    }),
  );
}

describe('Steward › Tags', () => {
  it('lists each tag with its meaning and where it is used, and offers to say what an unexplained one means', () => {
    const html = render(estate);
    expect(html).toContain('In scope for card payments');
    expect(html).toContain('>61<');
    expect(html).toContain('Say what it means');
    expect(html).toContain('Rename tag pci');
    expect(html).toContain('Delete tag edge');
    expect(html).toContain('one change in each design’s History, in your name');
  });

  it('lists the tags found only in designs, to join the list or merge into a near match', () => {
    const html = render(estate);
    expect(html).toContain('2 tags that could join the list');
    expect(html).toContain('Branch-Leeds and 1 more');
    expect(html).toContain('same as pci?');
    expect(html).toContain('Merge into pci');
    expect(html.match(/Make it the organisation’s/g)?.length).toBe(2);
  });

  it('says when designs are still being counted, and when the list is empty', () => {
    expect(render({ ...estate, behind: 3 })).toContain('3 designs are still being counted');
    expect(render({ ...estate, tags: [] })).toContain('No tags on the list yet');
  });

  it('draws no colour and no emoji', () => {
    const html = render(estate);
    expect(html).not.toMatch(/style="[^"]*colou?r/);
    expect(html).not.toMatch(/\p{Extended_Pictographic}/u);
  });
});

describe('nearTag', () => {
  const list = [tag({}), tag({ id: 't2', name: 'edge' })];
  it('matches the same letters and digits, or one starting with the other', () => {
    expect(nearTag('PCI', list)?.name).toBe('pci');
    expect(nearTag('pci_dss', list)?.name).toBe('pci');
    expect(nearTag('Edge-facing', list)?.name).toBe('edge');
    expect(nearTag('cctv', list)).toBeNull();
    expect(nearTag('pc', list)).toBeNull();
  });
});

describe('the words a change uses', () => {
  it('says how many designs changed and which refused', () => {
    expect(reachedWords('Renamed “pci” to “pci-dss”.', { changed: 2, refused: [] })).toBe(
      'Renamed “pci” to “pci-dss”. Changed in 2 designs, each in its own History.',
    );
    expect(reachedWords('Deleted “x”.', { changed: 0, refused: [{ design: 'd', designName: 'Leeds', why: 'a change freeze' }] })).toBe(
      'Deleted “x”. No design held it. Not changed in Leeds (a change freeze).',
    );
    expect(whereWords({ name: 'x', designs: [{ design: 'd', designName: null, things: 1 }] })).toBe('an unnamed design');
  });

  it('reads the server’s answer, and refuses one of the wrong shape', () => {
    const parsed = parseEstate({
      tags: [{ id: 'a', name: 'pci-dss', meaning: null, designs: 2, things: 3, was: ['pci'] }],
      loose: [{ name: 'pci', designs: [{ design: 'd', designName: null, things: 1 }] }],
      designs: 2,
      behind: 1,
    });
    expect(parsed.tags[0]).toEqual({ id: 'a', name: 'pci-dss', meaning: null, designs: 2, things: 3, was: ['pci'] });
    expect(parsed.loose[0]!.designs[0]!.things).toBe(1);
    expect(parsed.behind).toBe(1);
    expect(() => parseEstate({ tags: [{ id: 'a', name: 'pci', meaning: null, designs: 2, things: 'x' }], loose: [], designs: 1, behind: 0 })).toThrow(/things/);
    expect(() => parseEstate({ tags: [], loose: 'nope', designs: 1, behind: 0 })).toThrow(/loose/);
  });

  it('offers to finish a rename that has not reached a design, by its former name', () => {
    const renamed = tag({ id: 't9', name: 'cards', was: ['pci'] });
    expect(formerOf('PCI', [renamed])).toBe(renamed);
    expect(formerOf('edge', [renamed])).toBeNull();
    const out = render({ ...estate, tags: [renamed], loose: [{ name: 'pci', designs: [{ design: 'd1', designName: 'House', things: 2 }] }] });
    expect(out).toContain('renamed to cards, not reached here yet');
    expect(out).toContain('Merge into cards');
    expect(out).not.toContain('Make it the organisation’s');
  });

  it('lets a tag found only in designs be deleted from every design', () => {
    expect(render(estate)).toContain('aria-label="Delete tag cctv from every design"');
  });
});
