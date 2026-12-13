import { useState, type ComponentProps, type ReactNode } from 'react';

import { fireEvent, render, screen } from '@testing-library/react';
import { flushSync } from 'react-dom';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { Composer } from './Composer';

type Props = Record<string, any>;
const h = vi.hoisted(() => ({ props: {} as Record<string, Props>, voice: { phase: 'off', toggle: () => {} } }));
const { stub } = vi.hoisted(() => ({
  stub: (name: string, render?: (props: Props) => ReactNode) => (props: Props) => {
    h.props[name] = props;
    return render ? <>{render(props)}</> : null;
  },
}));

vi.mock('@/features/chat/components/ChatDropStaging', () => ({ ChatDropStaging: stub('ChatDropStaging') }));
vi.mock('@/features/chat/components/ChatModelNotice', () => ({ ChatModelNotice: stub('ChatModelNotice') }));
vi.mock('@/features/chat/components/composer/ChatModelButton', () => ({ ChatModelButton: stub('ChatModelButton') }));
vi.mock('@/features/chat/components/composer/ComposerSuggest', () => ({ ComposerSuggest: stub('ComposerSuggest', (p) => <div role="listbox" aria-label={p.heading} />) }));
vi.mock('@/features/chat/components/composer/FocusChips', () => ({ FocusChips: stub('FocusChips') }));
vi.mock('@/features/chat/components/composer/ModeChips', () => ({ ModeChips: stub('ModeChips') }));
vi.mock('@/features/chat/components/ComposerControls', () => ({ ComposerControls: stub('ComposerControls', () => <p>Turn mode and tools panel</p>) }));
vi.mock('@/features/spaces/components/SpacePickerPopover', () => ({ SpacePickerPopover: stub('SpacePickerPopover', (p) => p.children) }));
vi.mock('@/features/voice/hooks/useVoiceConversation', () => ({ useVoiceConversation: (options: Props) => {
  h.props.voice = options;
  return h.voice;
} }));

const makeComposer = (overrides: Record<string, unknown> = {}) => ({
  input: '',
  setInput: vi.fn(),
  textareaRef: { current: null },
  placeholder: 'Ask anything',
  focusLabel: null,
  suggest: {
    isOpen: false, point: null, items: [], activeIndex: 0, trigger: null,
    syncCaret: vi.fn(), setFocused: vi.fn(), accept: vi.fn(), setActiveIndex: vi.fn(),
  },
  focusDocuments: [{ documentId: 'd1' }, { documentId: 'd2' }],
  applyFocusDocuments: vi.fn(),
  handleSubmit: vi.fn((event: Event) => event.preventDefault()),
  handleKeyDown: vi.fn(),
  isControlsOpen: false,
  setIsControlsOpen: vi.fn(),
  turnMode: 'auto',
  handleTurnModeChange: vi.fn(),
  toolPreferences: {},
  toggleKnowledgeBase: vi.fn(),
  toggleStrictSources: vi.fn(),
  toggleWebTools: vi.fn(),
  toggleWikiTools: vi.fn(),
  toggleDeepResearch: vi.fn(),
  customTools: [],
  enabledToolSet: new Set(),
  toggleCustomTool: vi.fn(),
  composerMode: { knowledgeBase: true, strictSources: false, webSearch: false, wikipedia: false, deepResearch: false },
  enabledCustomToolNames: [],
  removeMode: vi.fn(),
  ...overrides,
});

const attachments = () => ({
  staged: [], isImporting: false, remove: vi.fn(), clear: vi.fn(), pictures: [], isAttachingPictures: false, removePicture: vi.fn(), chooseFiles: vi.fn(),
});

const composerProps = (overrides: Record<string, any> = {}) => {
  const props = {
    composer: makeComposer(overrides.composer),
    attachments: attachments(),
    modelNotice: { hasChatModel: true },
    space: { id: 's-hist', name: 'History', onChange: vi.fn() },
    model: { effective: { label: 'Qwen 9B', seesImages: false } },
    isSending: false,
    isCompacting: false,
    isChatUnavailable: false,
    onCancel: vi.fn(),
    ...overrides,
  };
  if (overrides.composer) props.composer = makeComposer(overrides.composer);
  return props;
};

const renderComposer = (overrides: Record<string, any> = {}) => {
  const props = composerProps(overrides);
  const view = render(<Composer {...(props as unknown as ComponentProps<typeof Composer>)} />);
  return { ...props, unmount: view.unmount };
};

const textarea = () => screen.getByRole('textbox', { name: 'Message composer' });

describe('Composer', () => {
  beforeEach(() => {
    h.props = {};
    h.voice = { phase: 'off', toggle: () => {} };
  });

  it('wires typing, caret and focus to the composer state', () => {
    const { composer } = renderComposer();
    fireEvent.change(textarea(), { target: { value: 'Who built Hadrian’s Wall?' } });
    expect(composer.setInput).toHaveBeenCalledWith('Who built Hadrian’s Wall?');
    fireEvent.keyUp(textarea(), { key: 'a' });
    fireEvent.click(textarea());
    expect(composer.suggest.syncCaret).toHaveBeenCalledTimes(3);
    fireEvent.focus(textarea());
    fireEvent.blur(textarea());
    expect(composer.suggest.setFocused.mock.calls).toEqual([[true], [false]]);
    fireEvent.keyDown(textarea(), { key: 'Enter' });
    expect(composer.handleKeyDown).toHaveBeenCalled();
    expect(textarea()).toHaveAttribute('aria-expanded', 'false');
    expect(textarea()).not.toHaveAttribute('aria-controls');
  });

  it('lists commands under the caret', () => {
    renderComposer({ composer: { suggest: { ...makeComposer().suggest, isOpen: true, point: { x: 1, y: 2 }, activeIndex: 2, trigger: { kind: 'slash' } } } });
    expect(screen.getByRole('listbox', { name: 'Commands' })).toBeInTheDocument();
    expect(h.props.ComposerSuggest.emptyLabel).toBe('No command matches.');
    expect(textarea()).toHaveAttribute('aria-activedescendant', 'composer-suggest-list-2');
    expect(textarea()).toHaveAttribute('aria-controls', 'composer-suggest-list');
  });

  it('names the space when mentioning documents', () => {
    const suggest = { ...makeComposer().suggest, isOpen: true, point: { x: 1, y: 2 }, trigger: { kind: 'mention' } };
    renderComposer({ composer: { suggest } });
    expect(screen.getByRole('listbox', { name: 'Documents in History' })).toBeInTheDocument();
    expect(h.props.ComposerSuggest.emptyLabel).toBe('Looking…');
  });

  it('says which documents a chat without a space can read', () => {
    const suggest = { ...makeComposer().suggest, isOpen: true, point: { x: 1, y: 2 }, trigger: { kind: 'mention' } };
    renderComposer({ composer: { suggest }, space: null });
    expect(screen.getByRole('listbox', { name: 'Documents this chat can read' })).toBeInTheDocument();
    expect(h.props.SpacePickerPopover).toBeUndefined();
  });

  it('removes focus documents one at a time or all at once', () => {
    const { composer } = renderComposer();
    h.props.FocusChips.onRemove('d1');
    expect(composer.applyFocusDocuments).toHaveBeenCalledWith([{ documentId: 'd2' }]);
    h.props.FocusChips.onClear();
    expect(composer.applyFocusDocuments).toHaveBeenLastCalledWith([]);
  });

  it('opens the controls and attaches files', () => {
    const props = renderComposer({ composer: { isControlsOpen: true, composerMode: { knowledgeBase: true, strictSources: true, webSearch: false, wikipedia: false, deepResearch: false } } });
    expect(screen.getByText('Turn mode and tools panel')).toBeInTheDocument();
    expect(h.props.ComposerControls.onToggleWebTools).toBe(props.composer.toggleWebTools);
    expect(h.props.ComposerControls.onToggleStrictSources).toBe(props.composer.toggleStrictSources);
    expect(h.props.ModeChips.strictSources).toBe(true);
    fireEvent.click(screen.getByRole('button', { name: 'Composer controls' }));
    fireEvent.click(screen.getByRole('button', { name: 'Add files to this conversation' }));
    expect(props.attachments.chooseFiles).toHaveBeenCalled();
  });

  it('names the space it searches, or the documents it is pinned to', () => {
    const first = renderComposer();
    expect(screen.getByRole('button', { name: 'Searching History. Change space' })).toBeInTheDocument();
    first.unmount();
    renderComposer({ composer: { focusLabel: '2 documents in History' } });
    expect(screen.getByRole('button', { name: '2 documents in History. Change space' })).toBeInTheDocument();
  });

  it('warns about pictures only for a model that cannot see them', () => {
    const first = renderComposer();
    expect(h.props.ChatDropStaging.blindModelName).toBe('Qwen 9B');
    first.unmount();
    const second = renderComposer({ model: { effective: { label: 'Qwen VL', seesImages: true } } });
    expect(h.props.ChatDropStaging.blindModelName).toBeNull();
    second.unmount();
    renderComposer({ model: { effective: null } });
    expect(h.props.ChatDropStaging.blindModelName).toBeNull();
  });

  it('puts a mic beside Send, and leaves everything else as it was until it is pressed', () => {
    const toggle = vi.fn();
    h.voice = { phase: 'off', toggle };
    const send = vi.fn();
    const fill = vi.fn();
    renderComposer({ composer: { conversationId: 'c1', sendSpoken: send, fill } });

    expect(h.props.voice).toEqual({ conversationId: 'c1', send, fill });
    expect(screen.queryByRole('status')).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'Start a voice conversation' }));
    expect(toggle).toHaveBeenCalledOnce();
  });

  it('says where a voice conversation has got to in place of the hint', () => {
    h.voice = { phase: 'listening', toggle: vi.fn() };
    renderComposer({ isSending: true });
    expect(screen.getByRole('status')).toHaveTextContent('Listening…');
    expect(screen.queryByText('Generating…')).not.toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'End the voice conversation' })).toBeInTheDocument();
  });

  it('shows a hint, sends, and waits for the model', () => {
    const first = renderComposer({ composer: { input: 'Why?' } });
    expect(screen.getByText('↵ send · ⇧↵ new line')).toBeInTheDocument();
    fireEvent.submit(textarea().closest('form')!);
    expect(h.props.ChatModelButton.effective.label).toBe('Qwen 9B');
    first.unmount();
    renderComposer({ composer: { input: 'Why?' }, isChatUnavailable: true });
    expect(screen.getByRole('button', { name: 'Send message' })).toBeDisabled();
  });

  it('waits while compacting, and stops a running answer', () => {
    const first = renderComposer({ composer: { input: 'Why?' }, isCompacting: true });
    expect(screen.getByText('Compacting context…')).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Send message' })).toHaveAttribute('title', 'Waiting for the context to finish compacting');
    first.unmount();
    const props = renderComposer({ isSending: true });
    expect(screen.getByText('Generating…')).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'Stop generating response' }));
    expect(props.onCancel).toHaveBeenCalled();
  });

  it.each([
    { button: 'Stop generating response', waitingFor: 'answer' },
    { button: 'Cancel attaching files', waitingFor: 'files' },
  ])('never sends the draft from a $button click that ends the wait', ({ button, waitingFor }) => {
    const handleSubmit = vi.fn((event: Event) => event.preventDefault());
    function Harness() {
      const [waiting, setWaiting] = useState(true);
      const stopWaiting = () => flushSync(() => setWaiting(false));
      const props = composerProps({
        composer: { input: 'Keep this question', handleSubmit },
        attachments: { ...attachments(), isImporting: waiting && waitingFor === 'files', cancelImport: stopWaiting },
        isSending: waiting && waitingFor === 'answer',
        onCancel: stopWaiting,
      });
      return <Composer {...(props as unknown as ComponentProps<typeof Composer>)} />;
    }
    render(<Harness />);
    fireEvent.click(screen.getByRole('button', { name: button }));
    expect(screen.getByRole('button', { name: 'Send message' })).toBeEnabled();
    expect(handleSubmit).not.toHaveBeenCalled();
  });

  it('disables editing and offers a clickable Cancel attaching files button while staged files import', () => {
    const cancelImport = vi.fn();
    renderComposer({
      composer: { input: 'Why?', isImportingAttachments: true },
      attachments: { staged: [{ path: '/tmp/a.pdf', name: 'a.pdf' }], isImporting: true, cancelImport },
    });

    expect(screen.getByText('Attaching files…')).toBeInTheDocument();
    expect(textarea()).toBeDisabled();
    const cancel = screen.getByRole('button', { name: 'Cancel attaching files' });
    expect(cancel).toBeEnabled();
    expect(cancel).toHaveAttribute('aria-busy', 'true');
    fireEvent.click(cancel);
    expect(cancelImport).toHaveBeenCalledTimes(1);
    expect(h.props.ChatDropStaging.onCancelImport).toBe(cancelImport);
  });

  it('keeps active composer statuses visible at narrow chat widths while hiding only the passive shortcut hint', () => {
    const sending = renderComposer({ isSending: true });
    const sendingStatus = screen.getByRole('status');
    expect(sendingStatus).toHaveTextContent('Generating…');
    expect(sendingStatus.className).toContain('inline-flex');
    expect(sendingStatus.className).not.toContain('hidden');
    sending.unmount();

    const compacting = renderComposer({ isCompacting: true });
    const compactingStatus = screen.getByRole('status');
    expect(compactingStatus).toHaveTextContent('Compacting context…');
    expect(compactingStatus.className).not.toContain('hidden');
    compacting.unmount();

    const attaching = renderComposer({
      composer: { isImportingAttachments: true },
      attachments: { ...attachments(), isImporting: true },
    });
    const attachingStatus = screen.getByRole('status');
    expect(attachingStatus).toHaveTextContent('Attaching files…');
    expect(attachingStatus.className).not.toContain('hidden');
    attaching.unmount();

    renderComposer({ composer: { input: 'Draft question' } });
    const hint = screen.getByText('↵ send · ⇧↵ new line').parentElement!;
    expect(hint.className).toContain('hidden @lg:inline-flex');
  });
});
