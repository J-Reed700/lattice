import type { ReactNode } from 'react';

import { renderHook } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';

import { listenForTurnEnds, useTurnEnds } from '@/features/chat/hooks/useTurnEnds';
import { conversationUiStore } from '@/features/chat/stores/conversationUiStore';
import { ConversationSnapshotProvider } from '@/shared/conversations/conversationsStore';
import type { ConversationsState } from '@/shared/conversations/conversationsStore.types';

interface Props {
  ids: readonly string[];
  onEnd: (conversationId: string) => void;
}

/** What the controller shares while `writing` conversations each have a reply under way. */
const sharedState = (writing: readonly string[]) => turnsState(new Map(writing.map((id) => [id, 'request'])));

/** What the controller shares while each conversation of `turns` writes the turn of its request id. */
const turnsState = (turns: ReadonlyMap<string, string>) =>
  ({ inFlightGenerations: turns }) as unknown as ConversationsState;

/** Mounts the hook for `ids`, with the `writing` conversations mid-reply. */
function mount(ids: readonly string[], writing: readonly string[] = [], onEnd: Props['onEnd'] = vi.fn()) {
  let shared = sharedState(writing);
  let props: Props = { ids, onEnd };
  const wrapper = ({ children }: { children: ReactNode }) => (
    <ConversationSnapshotProvider value={shared}>{children}</ConversationSnapshotProvider>
  );
  const view = renderHook((current: Props) => useTurnEnds(current.ids, current.onEnd), { initialProps: props, wrapper });
  return {
    /** The conversations now mid-reply, with the list as it was. */
    writing(...next: string[]) {
      shared = sharedState(next);
      view.rerender(props);
    },
    /** A different list and/or callback, with the replies as they were. */
    change(next: Partial<Props>) {
      props = { ...props, ...next };
      view.rerender(props);
    },
    /** The turns under way, by conversation and request id, with the list as it was. */
    turns(next: ReadonlyMap<string, string>) {
      shared = turnsState(next);
      view.rerender(props);
    },
    /** The replies and the list changing in one update. */
    both(next: Props, ...nextWriting: string[]) {
      shared = sharedState(nextWriting);
      props = next;
      view.rerender(props);
    },
  };
}

describe('useTurnEnds', () => {
  it('calls once with the conversation whose turn ended', () => {
    const onEnd = vi.fn();
    const host = mount(['soup'], ['soup'], onEnd);
    expect(onEnd).not.toHaveBeenCalled();

    host.writing();
    expect(onEnd).toHaveBeenCalledTimes(1);
    expect(onEnd).toHaveBeenCalledWith('soup');

    host.change({ ids: ['soup'] });
    host.writing();
    expect(onEnd).toHaveBeenCalledTimes(1);
  });

  it('calls once for each conversation as its own turn ends', () => {
    const onEnd = vi.fn();
    const host = mount(['soup', 'bread'], ['soup', 'bread'], onEnd);

    host.writing('bread');
    expect(onEnd.mock.calls).toEqual([['soup']]);
    host.writing();
    expect(onEnd.mock.calls).toEqual([['soup'], ['bread']]);
  });

  it('calls for a conversation that starts and ends while another keeps writing', () => {
    const onEnd = vi.fn();
    const host = mount(['soup', 'bread'], ['soup'], onEnd);

    host.writing('soup', 'bread');
    expect(onEnd).not.toHaveBeenCalled();
    host.writing('soup');
    expect(onEnd.mock.calls).toEqual([['bread']]);
  });

  it('calls for a turn that ends in the same update as another conversation’s begins', () => {
    const onEnd = vi.fn();
    const host = mount(['soup', 'bread'], ['soup'], onEnd);

    host.writing('bread');
    expect(onEnd.mock.calls).toEqual([['soup']]);
  });

  it('ignores a conversation that never wrote, and one that is not in the list', () => {
    const onEnd = vi.fn();
    const host = mount(['soup', 'bread'], [], onEnd);

    host.writing('bread', 'elsewhere');
    host.writing('elsewhere');
    host.writing();
    expect(onEnd.mock.calls).toEqual([['bread']]);
  });

  it('says nothing for a conversation that leaves the list while it writes', () => {
    const onEnd = vi.fn();
    const host = mount(['soup', 'bread'], ['soup', 'bread'], onEnd);

    host.change({ ids: ['bread'] });
    host.writing('bread');
    expect(onEnd).not.toHaveBeenCalled();

    host.both({ ids: [], onEnd }, 'bread');
    host.writing();
    expect(onEnd).not.toHaveBeenCalled();
  });

  it('says nothing for a conversation that leaves the list in the update its turn ends', () => {
    const onEnd = vi.fn();
    const host = mount(['soup'], ['soup'], onEnd);

    host.both({ ids: [], onEnd });
    expect(onEnd).not.toHaveBeenCalled();
  });

  it('says nothing when a conversation joins the list, and calls once its turn then ends', () => {
    const onEnd = vi.fn();
    const host = mount([], ['soup'], onEnd);

    host.change({ ids: ['soup'] });
    expect(onEnd).not.toHaveBeenCalled();
    host.writing();
    expect(onEnd.mock.calls).toEqual([['soup']]);
  });

  it('calls once for a conversation the list names twice', () => {
    const onEnd = vi.fn();
    const host = mount(['soup', 'soup'], ['soup'], onEnd);

    host.writing();
    expect(onEnd.mock.calls).toEqual([['soup']]);
  });

  it('calls for a turn that ends in the update the same conversation’s next turn begins', () => {
    const onEnd = vi.fn();
    const host = mount(['soup'], [], onEnd);

    host.turns(new Map([['soup', 'first']]));
    host.turns(new Map([['soup', 'second']]));
    expect(onEnd.mock.calls).toEqual([['soup']]);
    host.turns(new Map());
    expect(onEnd.mock.calls).toEqual([['soup'], ['soup']]);
  });

  it('calls the newest callback, and only once, when it changes mid-turn', () => {
    const first = vi.fn();
    const second = vi.fn();
    const host = mount(['soup'], ['soup'], first);

    host.change({ onEnd: second });
    expect(first).not.toHaveBeenCalled();
    expect(second).not.toHaveBeenCalled();

    host.writing();
    expect(first).not.toHaveBeenCalled();
    expect(second.mock.calls).toEqual([['soup']]);

    host.change({ onEnd: first });
    expect(first).not.toHaveBeenCalled();
    expect(second).toHaveBeenCalledTimes(1);
  });
});

describe('listenForTurnEnds', () => {
  afterEach(() => conversationUiStore.setState({ inFlightGenerations: new Map() }));

  it('hears every turn that ends, in any conversation, until it stops listening', () => {
    const listener = vi.fn();
    const stop = listenForTurnEnds(listener);

    conversationUiStore.setState({ inFlightGenerations: new Map([['soup', 'r1'], ['bread', 'r2']]) });
    expect(listener).not.toHaveBeenCalled();
    conversationUiStore.setState({ inFlightGenerations: new Map([['bread', 'r2']]) });
    expect(listener.mock.calls).toEqual([['soup']]);
    conversationUiStore.setState({ activeConversationId: 'bread' });
    expect(listener.mock.calls).toEqual([['soup']]);

    stop();
    conversationUiStore.setState({ inFlightGenerations: new Map() });
    expect(listener.mock.calls).toEqual([['soup']]);
  });

  it('hears a turn that ends in the update another conversation’s turn begins', () => {
    const listener = vi.fn();
    const stop = listenForTurnEnds(listener);

    conversationUiStore.setState({ inFlightGenerations: new Map([['soup', 'r1']]) });
    conversationUiStore.setState({ inFlightGenerations: new Map([['bread', 'r2']]) });
    stop();

    expect(listener.mock.calls).toEqual([['soup']]);
  });
});
