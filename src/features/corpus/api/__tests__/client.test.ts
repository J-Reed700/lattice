import { beforeEach, describe, expect, it, vi } from 'vitest';

import { corpusApi, corpusVaultClient } from '../client';

const mocks = vi.hoisted(() => ({
  apiCall: vi.fn(),
}));

vi.mock('@/shared/ipc/transport', () => ({
  apiCall: mocks.apiCall,
}));

beforeEach(() => {
  mocks.apiCall.mockReset();
  mocks.apiCall.mockResolvedValue({ ok: true, data: null });
});

describe('corpusApi', () => {
  it('calls corpus_list_sources with no arguments', async () => {
    mocks.apiCall.mockResolvedValueOnce({ ok: true, data: [] });
    const result = await corpusApi.listSources();
    expect(result).toEqual({ ok: true, data: [] });
    expect(mocks.apiCall).toHaveBeenCalledWith('corpus_list_sources');
  });

  it('normalizes optional fields to null when calling corpus_list_entries', async () => {
    await corpusApi.listEntries({
      sourceId: 'explorer:abc123',
      mode: 'flat',
    });
    expect(mocks.apiCall).toHaveBeenCalledWith('corpus_list_entries', {
      request: {
        sourceId: 'explorer:abc123',
        parentPath: '',
        mode: 'flat',
        query: null,
        extension: null,
        sortField: null,
        sortOrder: null,
        cursor: null,
        pageSize: null,
      },
    });
  });

  it('passes explicit pagination, sorting, and filtering parameters to corpus_list_entries', async () => {
    await corpusApi.listEntries({
      sourceId: 'explorer:abc123',
      parentPath: 'src/features',
      mode: 'directory',
      query: 'corpus',
      extension: 'ts',
      sortField: 'modified',
      sortOrder: 'desc',
      cursor: 'd:api',
      pageSize: 100,
    });
    expect(mocks.apiCall).toHaveBeenCalledWith('corpus_list_entries', {
      request: {
        sourceId: 'explorer:abc123',
        parentPath: 'src/features',
        mode: 'directory',
        query: 'corpus',
        extension: 'ts',
        sortField: 'modified',
        sortOrder: 'desc',
        cursor: 'd:api',
        pageSize: 100,
      },
    });
  });

  it('calls corpus_read_entry with sourceId and relative path', async () => {
    await corpusApi.readEntry('explorer:abc123', 'src/main.rs');
    expect(mocks.apiCall).toHaveBeenCalledWith('corpus_read_entry', {
      sourceId: 'explorer:abc123',
      path: 'src/main.rs',
    });
  });

  it('wraps binary IPC ArrayBuffer responses as Uint8Array in readEntryBytes', async () => {
    const buffer = new Uint8Array([0x25, 0x50, 0x44, 0x46]).buffer;
    mocks.apiCall.mockResolvedValueOnce({ ok: true, data: buffer });

    const result = await corpusApi.readEntryBytes('explorer:abc123', 'docs/spec.pdf');
    expect(mocks.apiCall).toHaveBeenCalledWith('corpus_read_entry_bytes', {
      sourceId: 'explorer:abc123',
      path: 'docs/spec.pdf',
    });
    expect(result.ok).toBe(true);
    if (result.ok) {
      expect(result.data).toBeInstanceOf(Uint8Array);
      expect(Array.from(result.data)).toEqual([0x25, 0x50, 0x44, 0x46]);
    }
  });

  it('propagates errors from readEntryBytes without throwing', async () => {
    mocks.apiCall.mockResolvedValueOnce({ ok: false, error: 'Memory admission denied' });
    const result = await corpusApi.readEntryBytes('explorer:abc123', 'huge.bin');
    expect(result).toEqual({ ok: false, error: 'Memory admission denied' });
  });

  it('normalizes optional fields when calling corpus_search_source', async () => {
    await corpusApi.searchSource({
      sourceId: 'explorer:abc123',
      query: 'passage index',
    });
    expect(mocks.apiCall).toHaveBeenCalledWith('corpus_search_source', {
      request: {
        sourceId: 'explorer:abc123',
        query: 'passage index',
        pathPrefix: null,
        cursor: null,
        pageSize: null,
      },
    });
  });

  it('calls corpus_reveal_entry with sourceId and relative path', async () => {
    await corpusApi.revealEntry('explorer:abc123', 'README.md');
    expect(mocks.apiCall).toHaveBeenCalledWith('corpus_reveal_entry', {
      sourceId: 'explorer:abc123',
      path: 'README.md',
    });
  });

  it('exposes matching prefixed vault client methods', () => {
    expect(corpusVaultClient.corpusListSources).toBe(corpusApi.listSources);
    expect(corpusVaultClient.corpusListEntries).toBe(corpusApi.listEntries);
    expect(corpusVaultClient.corpusReadEntry).toBe(corpusApi.readEntry);
    expect(corpusVaultClient.corpusReadEntryBytes).toBe(corpusApi.readEntryBytes);
    expect(corpusVaultClient.corpusSearchSource).toBe(corpusApi.searchSource);
    expect(corpusVaultClient.corpusRevealEntry).toBe(corpusApi.revealEntry);
  });
});
