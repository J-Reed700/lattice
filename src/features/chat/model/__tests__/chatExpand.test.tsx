import { useState } from 'react';

import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';

import { TooltipProvider } from '@/components/ui/tooltip';

import { BoundChatColumn, type BoundChatThreads } from '../../components/BoundChatColumn';
import { ChatExpandButton } from '../../components/ChatExpandButton';
import {
  CHAT_EXPAND_ACTION_LABEL,
  CHAT_EXPAND_STAGES,
  DEFAULT_CHAT_EXPAND_STAGE,
  chatExpandActionLabel,
  cycleChatExpandStage,
  halfChatWidthPx,
  isChatExpanded,
  isChatWidescreen,
  type ChatExpandStage,
} from '../chatExpand';

vi.mock('../../components/ChatPanel', () => ({
  ChatPanel: () => <div data-testid="chat-panel">ChatPanel</div>,
}));

vi.mock('../../components/tangents/TangentConversation', () => ({
  ScopedConversationProvider: ({ children }: { children: React.ReactNode }) => children,
}));

describe('chatExpand model', () => {
  it('cycles compact -> half -> wide -> compact', () => {
    expect(DEFAULT_CHAT_EXPAND_STAGE).toBe('compact');
    expect(CHAT_EXPAND_STAGES).toEqual(['compact', 'half', 'wide']);
    expect(cycleChatExpandStage('compact')).toBe('half');
    expect(cycleChatExpandStage('half')).toBe('wide');
    expect(cycleChatExpandStage('wide')).toBe('compact');
  });

  it('derives expanded and widescreen flags and distinct action labels', () => {
    expect(isChatExpanded('compact')).toBe(false);
    expect(isChatExpanded('half')).toBe(true);
    expect(isChatExpanded('wide')).toBe(true);

    expect(isChatWidescreen('compact')).toBe(false);
    expect(isChatWidescreen('half')).toBe(false);
    expect(isChatWidescreen('wide')).toBe(true);

    expect(chatExpandActionLabel('compact')).toBe('Expand chat halfway');
    expect(chatExpandActionLabel('half')).toBe('Expand chat to widescreen');
    expect(chatExpandActionLabel('wide')).toBe('Collapse chat');
    expect(new Set(Object.values(CHAT_EXPAND_ACTION_LABEL)).size).toBe(3);
  });

  it('computes clamped 50% split width and falls back cleanly before layout measurement', () => {
    expect(halfChatWidthPx(1440, 340, 960, 440)).toBe(720);
    expect(halfChatWidthPx(1000, 340, 520, 440)).toBe(500);
    expect(halfChatWidthPx(1800, 340, 800, 440)).toBe(800);
    expect(halfChatWidthPx(600, 340, 280, 440)).toBe(340);
    expect(halfChatWidthPx(0, 340, 900, 440)).toBe(440);
  });
});

describe('ChatExpandButton', () => {
  function Harness() {
    const [stage, setStage] = useState<ChatExpandStage>(DEFAULT_CHAT_EXPAND_STAGE);
    return (
      <TooltipProvider delayDuration={0}>
        <ChatExpandButton stage={stage} onCycle={() => setStage(cycleChatExpandStage)} />
      </TooltipProvider>
    );
  }

  it('cycles through all three stages via click and keyboard with distinct aria labels and pressed state', async () => {
    const user = userEvent.setup();
    render(<Harness />);

    const compactButton = screen.getByRole('button', { name: 'Expand chat halfway' });
    expect(compactButton).toHaveAttribute('data-expand-stage', 'compact');
    expect(compactButton).not.toHaveAttribute('aria-pressed');

    await user.click(compactButton);
    const halfButton = screen.getByRole('button', { name: 'Expand chat to widescreen' });
    expect(halfButton).toHaveAttribute('data-expand-stage', 'half');
    expect(halfButton).toHaveAttribute('aria-pressed', 'true');

    halfButton.focus();
    await user.keyboard('{Enter}');
    const wideButton = screen.getByRole('button', { name: 'Collapse chat' });
    expect(wideButton).toHaveAttribute('data-expand-stage', 'wide');
    expect(wideButton).toHaveAttribute('aria-pressed', 'true');

    await user.keyboard(' ');
    const restoredButton = screen.getByRole('button', { name: 'Expand chat halfway' });
    expect(restoredButton).toHaveAttribute('data-expand-stage', 'compact');
    expect(restoredButton).not.toHaveAttribute('aria-pressed');
  });
});

describe('BoundChatColumn expand button', () => {
  it('renders ChatExpandButton and cycles compact -> half -> wide -> compact', async () => {
    const user = userEvent.setup();
    const threads: BoundChatThreads = {
      threads: [{ id: 't1', title: 'Folder chat', updatedAt: '2026-12-01T00:00:00Z' }],
      activeId: 't1',
      preparing: false,
      error: null,
      select: vi.fn(),
      create: vi.fn().mockResolvedValue(undefined),
      rename: vi.fn().mockResolvedValue(true),
      remove: vi.fn().mockResolvedValue(true),
      retry: vi.fn(),
    };

    function BoundHarness() {
      const [stage, setStage] = useState<ChatExpandStage>('compact');
      return (
        <TooltipProvider delayDuration={0}>
          <BoundChatColumn
            threads={threads}
            listHeading="Threads"
            openingLabel="Opening…"
            expandStage={stage}
            onCycleExpand={() => setStage(cycleChatExpandStage)}
          />
        </TooltipProvider>
      );
    }

    render(<BoundHarness />);

    await user.click(screen.getByRole('button', { name: 'Expand chat halfway' }));
    expect(screen.getByRole('button', { name: 'Expand chat to widescreen' })).toHaveAttribute('data-expand-stage', 'half');

    await user.click(screen.getByRole('button', { name: 'Expand chat to widescreen' }));
    expect(screen.getByRole('button', { name: 'Collapse chat' })).toHaveAttribute('data-expand-stage', 'wide');

    await user.click(screen.getByRole('button', { name: 'Collapse chat' }));
    expect(screen.getByRole('button', { name: 'Expand chat halfway' })).toHaveAttribute('data-expand-stage', 'compact');
  });
});
