import { render, screen } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { RoleOverview } from './RoleOverview';

const mocks = vi.hoisted(() => ({ roles: vi.fn() }));
vi.mock('./ModelRolesContext', () => ({ useModelRoles: mocks.roles }));

const roles = (overrides: Record<string, unknown>) => ({
  models: [{ model_id: 'embed', model_name: 'Embedder', is_active_for_embedding: true }],
  llmSettings: { learningModel: null, verifierModel: null },
  activeModels: null,
  activeModelsFailed: false,
  isLoading: false,
  ...overrides,
});

const held = () => screen.getAllByRole('term').map((term) => [term.textContent, term.nextElementSibling?.textContent]);

describe('RoleOverview', () => {
  beforeEach(() => vi.clearAllMocks());

  it('still says what the other roles run on when Chat and Utility could not be read', () => {
    mocks.roles.mockReturnValue(roles({ activeModelsFailed: true }));
    render(<RoleOverview />);
    expect(Object.fromEntries(held())).toMatchObject({
      Chat: "Couldn't check",
      Utility: "Couldn't check",
      Embedding: 'Embedder',
    });
    expect(screen.queryByText('…')).not.toBeInTheDocument();
  });

  it('waits only for Chat and Utility while they are being read', () => {
    mocks.roles.mockReturnValue(roles({}));
    render(<RoleOverview />);
    expect(held().filter(([, model]) => model === '…').map(([role]) => role)).toEqual(['Chat', 'Utility']);
  });
});
