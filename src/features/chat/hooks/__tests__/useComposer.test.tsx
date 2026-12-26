import type { FormEvent } from 'react';

import { act, renderHook } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { WEB_TOOL_NAMES } from '@/features/chat/components/composer/toolNames';
import { useComposer } from '@/features/chat/hooks/useComposer';
import { useStagedPicturesStore } from '@/features/chat/images/stagedPictures';
import type { ChatImage } from '@/types/conversation';

const store = vi.hoisted(() => ({
  conversations: [{ id: 'conversation-1', spaceId: 'space-thesis' }],
  spaces: [{ id: 'space-thesis', name: 'Thesis', toolPreferencesJson: JSON.stringify({ webSearch: true }) }],
  composerDraft: null as string | null,
  setComposerDraft: vi.fn(),
  sendMessage: vi.fn(),
}));

vi.mock('@/shared/conversations/conversationsStore', () => ({
  useConversationsStore: (select: (state: unknown) => unknown) => select(store),
}));
vi.mock('@/shared/settings/useSettingsQuery', () => ({ useSettingsQuery: () => ({ data: undefined }) }));
vi.mock('@/features/chat/hooks/useSpaceDocuments', () => ({
  useSpaceDocuments: () => ({ documents: [], isLoading: false }),
}));

const submit = { preventDefault: () => {} } as FormEvent;

function render(
  attachments: Parameters<typeof useComposer>[0]['attachments'] = { staged: [], importStaged: vi.fn(), takePictures: () => [] },
  conversationId = 'conversation-1',
) {
  return renderHook(({ id }) =>
    useComposer({
      conversationId: id,
      conversationSpaceId: 'space-thesis',
      conversationSpaceName: 'Thesis',
      isSending: false,
      isCompacting: false,
      isChatUnavailable: false,
      canCompact: true,
      onCompact: vi.fn(),
      attachments,
    }),
  { initialProps: { id: conversationId } });
}

beforeEach(() => {
  vi.clearAllMocks();
  useStagedPicturesStore.setState({ byConversation: {} });
  store.sendMessage.mockResolvedValue(undefined);
});

describe('sendSpoken', () => {
  it('sends the words as a turn, with the switches and pictures, and leaves the draft', async () => {
    const pictures = [{ id: 'picture-1' }] as never;
    const { result } = render({ staged: [], importStaged: vi.fn(), takePictures: () => pictures });
    store.sendMessage.mockResolvedValue('answered');
    act(() => result.current.setInput('half a thought'));

    let outcome: unknown;
    await act(async () => {
      outcome = await result.current.sendSpoken('What is a monad?');
    });

    expect(outcome).toBe('answered');
    expect(store.sendMessage).toHaveBeenCalledWith('What is a monad?', 'conversation-1', expect.anything(), undefined, undefined, pictures);
    expect(result.current.input).toBe('half a thought');
  });

  it('never runs spoken words as a command', async () => {
    const { result } = render();
    await act(async () => {
      await result.current.sendSpoken('/compact');
    });
    expect(store.sendMessage).toHaveBeenCalledWith('/compact', 'conversation-1', expect.anything(), undefined, undefined, undefined);
  });

  it('brings staged files along, and sends nothing when they fail to import', async () => {
    const importStaged = vi.fn().mockResolvedValueOnce({ names: ['a.pdf'], documentIds: ['d1'] }).mockResolvedValueOnce(null);
    const { result } = render({ staged: [{}] as never, importStaged, takePictures: () => [] });

    await act(async () => {
      await result.current.sendSpoken('Read this.');
    });
    expect(store.sendMessage).toHaveBeenCalledWith('Read this.', 'conversation-1', expect.anything(), ['a.pdf'], ['d1'], undefined);

    let outcome: unknown = 'unset';
    await act(async () => {
      outcome = await result.current.sendSpoken('And this.');
    });
    expect(outcome).toBeUndefined();
    expect(store.sendMessage).toHaveBeenCalledTimes(1);
  });

  it.each([
    ['no conversation', { conversationId: null }],
    ['an unavailable model', { isChatUnavailable: true }],
    ['compacting', { isCompacting: true }],
  ])('does not send during %s', async (_label, options) => {
    const { result } = renderHook(() =>
      useComposer({
        conversationId: 'conversation-1',
        conversationSpaceId: 'space-thesis',
        conversationSpaceName: 'Thesis',
        isSending: false,
        isCompacting: false,
        isChatUnavailable: false,
        canCompact: true,
        onCompact: vi.fn(),
        attachments: { staged: [], importStaged: vi.fn(), takePictures: () => [] },
        ...options,
      }),
    );

    await expect(result.current.sendSpoken('Hello.')).resolves.toBeUndefined();
    expect(store.sendMessage).not.toHaveBeenCalled();
  });
});

describe('the composer', () => {
  it('opens a conversation with the switches its space saved', () => {
    const { result } = render();

    expect(result.current.toolPreferences.webSearch).toBe(true);
    expect(result.current.toolPreferences.enabledTools).toEqual([...WEB_TOOL_NAMES]);
  });

  it('runs a typed slash command instead of sending it', async () => {
    const { result } = render();
    act(() => result.current.setInput('/web'));

    await act(async () => { await result.current.handleSubmit(submit); });

    expect(store.sendMessage).not.toHaveBeenCalled();
    expect(result.current.toolPreferences.webSearch).toBe(false);
    expect(result.current.input).toBe('');
  });

  it('attaches staged files first and sends the message with their ids', async () => {
    const importStaged = vi.fn().mockResolvedValue({ names: ['a.pdf'], documentIds: ['doc-a'] });
    const { result } = render({ staged: [{ path: '/tmp/a.pdf', name: 'a.pdf' }], importStaged, takePictures: () => [] });
    act(() => result.current.setInput('What does it say?'));

    await act(async () => { await result.current.handleSubmit(submit); });

    expect(importStaged).toHaveBeenCalled();
    expect(store.sendMessage).toHaveBeenCalledWith(
      'What does it say?',
      'conversation-1',
      expect.objectContaining({ webSearch: true, turnMode: 'auto' }),
      ['a.pdf'],
      ['doc-a'],
      undefined,
    );
    expect(result.current.input).toBe('');
  });

  it('sends the staged pictures with the message, already stored', async () => {
    const picture = {
      id: '0123456789abcdef0123456789abcdef', ref: 'att-1', fileName: '0123456789abcdef0123456789abcdef.jpg',
      mime: 'image/jpeg', width: 800, height: 600, byteSize: 1000, caption: 'pad.jpg', sourceUrl: null,
      sourceTitle: null, origin: 'attachment' as const, license: null, attribution: null, originalName: 'pad.jpg',
    };
    const importStaged = vi.fn();
    const { result } = render({ staged: [], importStaged, takePictures: () => [picture] });
    act(() => result.current.setInput('What is this?'));

    await act(async () => { await result.current.handleSubmit(submit); });

    expect(importStaged).not.toHaveBeenCalled();
    expect(store.sendMessage).toHaveBeenCalledWith(
      'What is this?', 'conversation-1', expect.anything(), undefined, undefined, [picture],
    );
  });

  it('keeps the draft when the staged files could not be attached', async () => {
    const importStaged = vi.fn().mockResolvedValue(null);
    const takePictures = vi.fn(() => []);
    const { result } = render({ staged: [{ path: '/tmp/a.pdf', name: 'a.pdf' }], importStaged, takePictures });
    act(() => result.current.setInput('What does it say?'));

    await act(async () => { await result.current.handleSubmit(submit); });

    expect(store.sendMessage).not.toHaveBeenCalled();
    expect(takePictures).not.toHaveBeenCalled();
    expect(result.current.input).toBe('What does it say?');
    expect(result.current.isImportingAttachments).toBe(false);
  });

  it('tracks isImportingAttachments during slow importStaged and blocks double submission', async () => {
    let resolveImport: ((value: { names: string[]; documentIds: string[] } | null) => void) | undefined;
    const importStaged = vi.fn(
      () => new Promise<{ names: string[]; documentIds: string[] } | null>((resolve) => {
        resolveImport = resolve;
      }),
    );
    const { result } = render({ staged: [{ path: '/tmp/slow.pdf', name: 'slow.pdf' }], importStaged, takePictures: () => [] });
    act(() => result.current.setInput('Read slow file'));

    let pendingSubmit: Promise<void> | undefined;
    act(() => {
      pendingSubmit = result.current.handleSubmit(submit);
    });
    expect(result.current.isImportingAttachments).toBe(true);

    // Second submit while importing must be ignored.
    await act(async () => { await result.current.handleSubmit(submit); });
    expect(importStaged).toHaveBeenCalledTimes(1);

    await act(async () => {
      resolveImport?.({ names: ['slow.pdf'], documentIds: ['doc-slow'] });
      await pendingSubmit;
    });

    expect(result.current.isImportingAttachments).toBe(false);
    expect(store.sendMessage).toHaveBeenCalledTimes(1);
  });

  it('prevents a stale import finally block from clearing a newly switched conversation import state', async () => {
    let resolveConvA: ((value: null) => void) | undefined;
    let resolveConvB: ((value: { names: string[]; documentIds: string[] } | null) => void) | undefined;
    const importStaged = vi
      .fn()
      .mockImplementationOnce(() => new Promise<null>((resolve) => { resolveConvA = resolve; }))
      .mockImplementationOnce(() => new Promise<{ names: string[]; documentIds: string[] } | null>((resolve) => { resolveConvB = resolve; }));
    const { result, rerender } = render({ staged: [{ path: '/tmp/a.pdf', name: 'a.pdf' }], importStaged, takePictures: () => [] });

    act(() => result.current.setInput('From conv A'));
    let submitA: Promise<void> | undefined;
    act(() => { submitA = result.current.handleSubmit(submit); });
    expect(result.current.isImportingAttachments).toBe(true);

    rerender({ id: 'conversation-2' });
    expect(result.current.isImportingAttachments).toBe(false);

    act(() => result.current.setInput('From conv B'));
    let submitB: Promise<void> | undefined;
    act(() => { submitB = result.current.handleSubmit(submit); });
    expect(result.current.isImportingAttachments).toBe(true);

    // Resolving old conv-A import must NOT clear conv-B's isImportingAttachments!
    await act(async () => {
      resolveConvA?.(null);
      await submitA;
    });
    expect(result.current.isImportingAttachments).toBe(true);

    await act(async () => {
      resolveConvB?.({ names: ['a.pdf'], documentIds: ['doc-b'] });
      await submitB;
    });
    expect(result.current.isImportingAttachments).toBe(false);
    expect(store.sendMessage).toHaveBeenCalledTimes(1);
    expect(store.sendMessage).toHaveBeenCalledWith(
      'From conv B', 'conversation-2', expect.anything(), ['a.pdf'], ['doc-b'], undefined,
    );
  });

  it('sends a query-mode turn with every source switched on', () => {
    const { result } = render();
    act(() => result.current.handleTurnModeChange('query'));

    expect(result.current.resolveEffectiveToolPreferences()).toMatchObject({
      turnMode: 'query',
      knowledgeBase: true,
      webSearch: true,
    });
  });
});

describe('the unsent text', () => {
  it('is still there when the pane comes back', () => {
    const first = render();
    act(() => first.result.current.setInput('half a question'));
    first.unmount();

    expect(render().result.current.input).toBe('half a question');
  });

  it('belongs to its own conversation', () => {
    const { result, rerender } = render();
    act(() => result.current.setInput('for the first chat'));

    rerender({ id: 'conversation-2' });
    expect(result.current.input).toBe('');
    act(() => result.current.setInput('for the second chat'));

    rerender({ id: 'conversation-1' });
    expect(result.current.input).toBe('for the first chat');
  });

  it('is gone once sent', async () => {
    const first = render();
    act(() => first.result.current.setInput('What does it say?'));
    await act(async () => { await first.result.current.handleSubmit(submit); });
    first.unmount();

    expect(render().result.current.input).toBe('');
  });

  it('re-stages taken pictures when sendMessage returns busy or throws', async () => {
    const picture: ChatImage = {
      id: '0123456789abcdef0123456789abcdef',
      ref: 'att-1',
      fileName: '0123456789abcdef0123456789abcdef.png',
      mime: 'image/png',
      width: 100,
      height: 100,
      byteSize: 1200,
      caption: '',
      sourceUrl: null,
      sourceTitle: null,
      origin: 'attachment',
      license: null,
      attribution: null,
    };
    const { result } = render({ staged: [], importStaged: vi.fn(), takePictures: () => [picture] });
    store.sendMessage.mockResolvedValueOnce('busy');
    act(() => result.current.setInput('Look at this'));

    await act(async () => {
      await result.current.handleSubmit(submit);
    });
    expect(useStagedPicturesStore.getState().byConversation['conversation-1']).toEqual([picture]);

    useStagedPicturesStore.setState({ byConversation: {} });
    store.sendMessage.mockRejectedValueOnce(new Error('ipc crashed'));
    act(() => result.current.setInput('Retry this'));

    await act(async () => {
      await expect(result.current.handleSubmit(submit)).rejects.toThrow('ipc crashed');
    });
    expect(useStagedPicturesStore.getState().byConversation['conversation-1']).toEqual([picture]);
  });
});
