import { beforeEach, describe, expect, it, vi } from 'vitest';

import { ErrorCode } from '@/types/api/errorCodes';
import { ApiRequestError } from '@/types/api/result';

import { captureWebPageSnapshot, getWebPageSnapshot, listWebPageSnapshots } from '../api';

const mocks = vi.hoisted(() => ({
  apiCall: vi.fn(),
}));

vi.mock('@/shared/ipc/transport', () => ({
  apiCall: mocks.apiCall,
}));

describe('reading snapshot API', () => {
  beforeEach(() => {
    mocks.apiCall.mockReset();
  });

  it('routes all three snapshot commands through apiCall', async () => {
    mocks.apiCall
      .mockResolvedValueOnce({ ok: true, data: null })
      .mockResolvedValueOnce({ ok: true, data: { id: 'snap-1' } })
      .mockResolvedValueOnce({ ok: true, data: [{ id: 'snap-1' }] });

    expect(await getWebPageSnapshot('c1', 'https://example.org')).toBeNull();
    expect(await captureWebPageSnapshot('c1', 'https://example.org')).toEqual({ id: 'snap-1' });
    expect(await listWebPageSnapshots('c1')).toEqual([{ id: 'snap-1' }]);

    expect(mocks.apiCall).toHaveBeenNthCalledWith(1, 'get_web_page_snapshot', {
      conversationId: 'c1',
      url: 'https://example.org',
    });
    expect(mocks.apiCall).toHaveBeenNthCalledWith(2, 'capture_web_page_snapshot', {
      conversationId: 'c1',
      url: 'https://example.org',
    });
    expect(mocks.apiCall).toHaveBeenNthCalledWith(3, 'list_web_page_snapshots', {
      conversationId: 'c1',
    });
  });

  it('preserves structured ApiRequestError code and details on failure', async () => {
    mocks.apiCall.mockResolvedValueOnce({
      ok: false,
      error: 'Snapshot blocked',
      details: {
        code: ErrorCode.PERMISSION_DENIED,
        message: 'Snapshot blocked',
        details: 'HTTP 403',
      },
    });

    await expect(captureWebPageSnapshot('c1', 'https://example.org')).rejects.toMatchObject({
      name: ErrorCode.PERMISSION_DENIED,
      message: 'Snapshot blocked',
      code: ErrorCode.PERMISSION_DENIED,
      details: 'HTTP 403',
    });

    mocks.apiCall.mockResolvedValueOnce({
      ok: false,
      error: 'Not found',
      details: { code: ErrorCode.NOT_FOUND, message: 'Not found' },
    });
    await expect(getWebPageSnapshot('c1', 'https://example.org')).rejects.toBeInstanceOf(ApiRequestError);
  });
});
