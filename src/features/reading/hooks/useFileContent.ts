import { useQuery } from '@tanstack/react-query';

import { useApi } from '@/contexts/ApiContext';
import type { CorpusSourceRef } from '@/types/corpus';

import { corpusTextQueryOptions, sourceTextQueryOptions } from './readSourceFile';

const EMPTY_CORPUS_REF: CorpusSourceRef = { sourceId: '', entryPath: '' };

export function useFileContent(
  filePath: string | undefined,
  enabled = true,
  corpusRef?: CorpusSourceRef,
) {
  const api = useApi();
  const useCorpus = Boolean(corpusRef?.sourceId && corpusRef.entryPath);
  const fileActive = !useCorpus && Boolean(filePath) && enabled;
  const corpusActive = useCorpus && enabled;

  const fileQuery = useQuery({
    ...sourceTextQueryOptions(filePath ?? '', api),
    enabled: fileActive,
  });

  const corpusQuery = useQuery({
    ...corpusTextQueryOptions(corpusRef ?? EMPTY_CORPUS_REF, api),
    enabled: corpusActive,
  });

  if (useCorpus) {
    if (!corpusActive) {
      return {
        content: '',
        isLoading: false,
        error: null,
        isTooLarge: false,
        isBinary: false,
        maxTextBytes: null as number | null,
      };
    }
    return {
      content: corpusQuery.data?.text ?? '',
      isLoading: corpusQuery.isPending,
      error: corpusQuery.isError
        ? corpusQuery.error instanceof Error
          ? corpusQuery.error.message
          : 'Failed to load file'
        : null,
      isTooLarge: Boolean(corpusQuery.data?.tooLarge),
      isBinary: Boolean(corpusQuery.data?.binary),
      maxTextBytes: corpusQuery.data?.maxTextBytes ?? null,
    };
  }

  if (!fileActive) {
    return {
      content: '',
      isLoading: false,
      error: null,
      isTooLarge: false,
      isBinary: false,
      maxTextBytes: null as number | null,
    };
  }
  return {
    content: fileQuery.data ?? '',
    isLoading: fileQuery.isPending,
    error: fileQuery.isError
      ? fileQuery.error instanceof Error
        ? fileQuery.error.message
        : 'Failed to load file'
      : null,
    isTooLarge: false,
    isBinary: false,
    maxTextBytes: null as number | null,
  };
}
