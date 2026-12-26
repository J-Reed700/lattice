import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { KnowledgePanel } from '@/features/chat/components/KnowledgePanel';
import type { KnowledgeItemDto } from '@/lib/bindings';

const manageKnowledge = vi.hoisted(() => vi.fn());
vi.mock('@/lib/api', () => {
  const mockApi = { manageKnowledge };
  return { VaultAPI: mockApi, default: mockApi };
});
const fact: KnowledgeItemDto = {
  id:'fact-1',conversationId:'one',conversationTitle:'Garden',label:'Budget is $120',kind:'user_fact',state:'active',scope:'space',
  learnedAt:'2026-09-23T12:00:00Z',validFrom:null,validUntil:null,verifiedAt:null,forgotten:false,supersededBy:null,
  evidence:[{messageId:'m1',sequence:1,role:'user',purpose:'assertion',startByte:0,endByte:14,text:'Budget is $120'}],availabilityReason:'Saved in this conversation',
};
function setup(items:KnowledgeItemDto[] = []) {
  manageKnowledge.mockResolvedValue({ok:true,data:{items,hasMore:false,pool:'space',lastAnswerMemoryIds:items.map(i=>i.id)}});
  render(<QueryClientProvider client={new QueryClient({defaultOptions:{queries:{retry:false},mutations:{retry:false}}})}><KnowledgePanel conversationId="one" /></QueryClientProvider>);
  return userEvent.setup();
}
beforeEach(() => {
  vi.clearAllMocks();
  Element.prototype.scrollIntoView = vi.fn();
  Element.prototype.hasPointerCapture = () => false;
  Element.prototype.releasePointerCapture = vi.fn();
});

describe('saved knowledge controls', () => {
  it('saves the exact authored text with an explicit scope and kind', async () => {
    const user = setup();
    const memoryField = screen.getByLabelText('Memory text');
    expect(memoryField).not.toHaveAttribute('maxlength');
    await user.type(memoryField, 'Never publish before approval.');
    await user.click(screen.getByRole('combobox', { name: 'Memory scope' }));
    await user.click(await screen.findByRole('option', { name: 'All conversations' }));
    await user.click(screen.getByRole('combobox', { name: 'Memory type' }));
    await user.click(await screen.findByRole('option', { name: 'Requirement' }));
    await user.click(screen.getByRole('button', { name: 'Remember' }));
    await waitFor(() => expect(manageKnowledge).toHaveBeenCalledWith(expect.objectContaining({
      action: 'remember',
      conversationId: 'one',
      text: 'Never publish before approval.',
      scope: 'personal',
      kind: 'constraint',
    })));
  });
  it('shows evidence and actual latest-answer inclusion; corrections target the prior item',async()=>{
    const user=setup([fact]);
    expect(await screen.findByText('Included in the latest answer’s initial context')).toBeInTheDocument();
    await user.click(screen.getByRole('button',{name:'Correct'}));
    await user.clear(screen.getByLabelText('Memory text'));
    await user.type(screen.getByLabelText('Memory text'),'Budget is now $240.');
    await user.click(screen.getByRole('button',{name:'Save correction'}));
    await waitFor(()=>expect(manageKnowledge).toHaveBeenCalledWith(expect.objectContaining({action:'correct',itemId:'fact-1',text:'Budget is now $240.'})));
  });
  it('leaves the sharing, dates and check of a foreign shared item to its source',async()=>{
    setup([{...fact,conversationId:'other',availabilityReason:'Shared with this space'}]);
    await screen.findByText(/Open its source conversation to change sharing or dates\./);
    expect(screen.queryByRole('button',{name:'Mark checked'})).not.toBeInTheDocument();
    expect(screen.getByRole('button',{name:'Forget saved item'})).toBeInTheDocument();
    expect(screen.getByRole('button',{name:'Correct'})).toBeInTheDocument();
  });
  it('stores validity days as the reader’s own, through the end of the last one', async () => {
    vi.useFakeTimers({ toFake: ['Date'] });
    vi.setSystemTime(new Date(2026, 9, 20, 15, 30));
    try {
      setup();
      fireEvent.change(screen.getByLabelText('Memory text'), { target: { value: 'Parking permit' } });
      for (const [field, label] of [
        ['knowledge-valid-from', 'Valid from'],
        ['knowledge-valid-until', 'Valid until'],
      ] as const) {
        fireEvent.click(within(screen.getByTestId(field)).getByRole('button', { name: label }));
        fireEvent.click(screen.getByRole('button', { name: 'Today' }));
      }
      fireEvent.click(screen.getByRole('button', { name: 'Remember' }));
      await waitFor(() => expect(manageKnowledge).toHaveBeenCalledWith(expect.objectContaining({
        action: 'remember',
        validFrom: new Date(2026, 9, 20).toISOString(),
        validUntil: new Date(2026, 9, 20, 23, 59, 59, 999).toISOString(),
      })));
    } finally {
      vi.useRealTimers();
    }
  });
  it('refreshes every memory view after a change', async () => {
    manageKnowledge.mockResolvedValue({ok:true,data:{items:[fact],hasMore:false,pool:'space',lastAnswerMemoryIds:[]}});
    const queryClient = new QueryClient({defaultOptions:{queries:{retry:false},mutations:{retry:false}}});
    const invalidate = vi.spyOn(queryClient, 'invalidateQueries');
    render(<QueryClientProvider client={queryClient}><KnowledgePanel conversationId="one" /></QueryClientProvider>);
    fireEvent.click(await screen.findByRole('button', { name: 'Forget saved item' }));
    await waitFor(() => {
      for (const queryKey of [['memory'], ['conversationKnowledge'], ['conversationMemory'], ['hub', 'vaults'], ['hub', 'memoryAccess']]) {
        expect(invalidate).toHaveBeenCalledWith({ queryKey });
      }
    });
  });
  it('retains the correction draft when saving fails',async()=>{
    const user=setup([fact]);await screen.findByText('Budget is $120',{selector:'p'});
    await user.click(screen.getByRole('button',{name:'Correct'}));
    manageKnowledge.mockResolvedValueOnce({ok:false,error:'Memory changed; retry.'});
    await user.click(screen.getByRole('button',{name:'Save correction'}));
    expect(await screen.findByRole('alert')).toHaveTextContent('Memory changed; retry.');
    expect(screen.getByLabelText('Memory text')).toHaveValue('Budget is $120');
  });
});
