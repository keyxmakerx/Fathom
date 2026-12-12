import type { ReactNode } from 'react';

import { RailCount, RailDot, SideRail, type SideRailGroup } from '../ui/SideRail';
import './console.css';

/** The console's sections (ADR-0068 point 5, ADR-0108). */
export type ConsoleSection = 'health' | 'accounts' | 'issued' | 'security' | 'history' | 'engines' | 'firmware' | 'ai' | 'server' | 'mail';

export interface ConsoleMarks {
  /** Health has something amber on it. */
  healthAttention?: boolean;
  /** Requests and seats in Accounts that wait on this admin. */
  accountsWaiting?: number;
  /** Security flags nobody has answered. */
  openFlags?: number;
  /** Invitations made this session: the entry appears only then. */
  anyMinted?: boolean;
}

/** The rail, in order: Health on its own at the top, then the groups the mockup settled (Sign-offs, admin rework,
 * choice 2 A: Firmware and AI are entries of their own under "What it runs"). A function so a runner with no DOM
 * can check the order. */
export function consoleRail(marks: ConsoleMarks): SideRailGroup<ConsoleSection>[] {
  const item = (key: ConsoleSection, label: string, mark?: ReactNode, pickerNote?: string) => ({
    key,
    label,
    mark,
    pickerNote,
    testId: `console-tab-${key}`,
  });
  const waiting = marks.accountsWaiting ?? 0;
  const flags = marks.openFlags ?? 0;
  return [
    { items: [item('health', 'Health', marks.healthAttention ? <RailDot title="Needs you" /> : undefined, marks.healthAttention ? 'needs you' : undefined)] },
    {
      heading: 'People',
      items: [
        item('accounts', 'Accounts', waiting > 0 ? <RailCount n={waiting} title={`${waiting} waiting on you`} /> : undefined, waiting > 0 ? `${waiting} waiting` : undefined),
        ...(marks.anyMinted ? [item('issued', 'Invitations')] : []),
      ],
    },
    {
      heading: 'Watch',
      items: [
        item('security', 'Security', flags > 0 ? <RailCount n={flags} title={`${flags} to look at`} /> : undefined, flags > 0 ? `${flags} to look at` : undefined),
        item('history', 'History'),
      ],
    },
    { heading: 'What it runs', items: [item('engines', 'Engines'), item('firmware', 'Firmware'), item('ai', 'AI')] },
    { heading: 'Settings', items: [item('server', 'Server'), item('mail', 'Mail')] },
  ];
}

export function consoleSections(marks: ConsoleMarks): ConsoleSection[] {
  return consoleRail(marks).flatMap((g) => g.items.map((i) => i.key));
}

export interface ConsoleRailProps {
  current: ConsoleSection;
  onSelect: (section: ConsoleSection) => void;
  marks: ConsoleMarks;
}

export function ConsoleRail({ current, onSelect, marks }: ConsoleRailProps) {
  return <SideRail<ConsoleSection> label="Admin" groups={consoleRail(marks)} current={current} onSelect={onSelect} />;
}
