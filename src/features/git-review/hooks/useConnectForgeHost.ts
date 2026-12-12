import { useCallback } from 'react';

import type * as Wire from '@/lib/bindings';

import { useSaveForgeHost, useTestForgeHost, type SaveHostArgs } from '../api/forge';

/**
 * Saves a host with its token and asks the host who the token belongs to, in
 * that order: a token that was kept but isn't accepted is something the
 * person must hear, so the two outcomes are told apart.
 */
export function useConnectForgeHost() {
  const save = useSaveForgeHost();
  const test = useTestForgeHost();
  // Their `mutateAsync` and `reset` keep their identity while the mutations change state.
  const { mutateAsync: saveHost, reset: resetSave } = save;
  const { mutateAsync: testHost, reset: resetTest } = test;

  const connect = useCallback(
    async (host: SaveHostArgs): Promise<Wire.ForgeUserDto> => {
      resetTest();
      await saveHost(host);
      return testHost({ host: host.host });
    },
    [resetTest, saveHost, testHost],
  );

  const reset = useCallback(() => {
    resetSave();
    resetTest();
  }, [resetSave, resetTest]);

  return {
    connect,
    reset,
    pending: save.isPending || test.isPending,
    /** The token was kept, but the host did not accept it. */
    rejected: save.isSuccess && test.isError ? test.error.message : null,
    /** The host could not be saved. */
    failed: save.isError ? save.error.message : null,
  };
}
