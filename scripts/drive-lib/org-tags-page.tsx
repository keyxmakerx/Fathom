// Throwaway page for drive-org-tags.mjs, copied into client/src/ only while it runs: Steward › Tags
// (sign-off d86) beside the real Steward rail, drawn from what the server would answer. The real
// page component and the real styles; only the data is made up here.
import { StrictMode } from 'react';
import { createRoot } from 'react-dom/client';

import './index.css';
import './components/organisation/organisation.css';
import { OrgTagsView } from './components/organisation/OrgTagsPage';
import { shownRail } from './components/organisation/stewardRail';
import { SideRail } from './components/ui/SideRail';
import type { TagEstate } from './api/orgTags';

const data: TagEstate = {
  tags: [
    { id: 't1', name: 'pci', meaning: 'In scope for card payments', designs: 4, things: 61, was: [] },
    { id: 't2', name: 'edge', meaning: 'Faces the internet', designs: 9, things: 23, was: [] },
    { id: 't3', name: 'critical', meaning: 'An outage stops a site', designs: 7, things: 40, was: ['outage'] },
  ],
  loose: [
    { name: 'cctv', designs: [{ design: 'd1', designName: 'House', things: 6 }] },
    { name: 'pci-dss', designs: [{ design: 'd2', designName: 'Branch-Leeds', things: 3 }] },
    { name: 'outage', designs: [{ design: 'd3', designName: 'Branch-York', things: 2 }] },
  ],
  designs: 12,
  behind: 0,
};

const notice = new URLSearchParams(location.search).get('notice');

function Page() {
  return (
    <div className="org">
      <SideRail
        label="Steward"
        current="tags"
        onSelect={() => undefined}
        groups={shownRail({ waitingReady: true, organisationSteward: true }).map((group) => ({
          heading: group.heading,
          items: group.entries.map((entry) => ({ key: entry.page, label: entry.label })),
        }))}
      />
      <div className="org__body">
        <OrgTagsView
          data={data}
          busy={false}
          notice={notice}
          refusal={null}
          onCreate={() => undefined}
          onEdit={() => undefined}
          onDelete={() => undefined}
          onJoin={() => undefined}
          onMerge={() => undefined}
          onClear={() => undefined}
        />
      </div>
    </div>
  );
}

createRoot(document.getElementById('root')!).render(
  <StrictMode>
    <Page />
  </StrictMode>,
);
