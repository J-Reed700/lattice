import { describe, expect, it, vi } from 'vitest';

import { registerReloadGuard, requestWindowReload } from './reloadGuard';

describe('reloadGuard', () => {
  it('reloads immediately when no guards are registered', async () => {
    const reload = vi.fn();

    await requestWindowReload(reload);

    expect(reload).toHaveBeenCalledOnce();
  });

  it('aborts the reload when a guard returns false', async () => {
    const reload = vi.fn();
    const second = vi.fn().mockResolvedValue(true);
    const unregisterFirst = registerReloadGuard(async () => false);
    const unregisterSecond = registerReloadGuard(second);
    try {
      await requestWindowReload(reload);

      expect(reload).not.toHaveBeenCalled();
      expect(second).not.toHaveBeenCalled();
    } finally {
      unregisterFirst();
      unregisterSecond();
    }
  });

  it('reloads once every guard resolves true', async () => {
    const reload = vi.fn();
    const first = vi.fn().mockResolvedValue(true);
    const second = vi.fn().mockReturnValue(true);
    const unregisterFirst = registerReloadGuard(first);
    const unregisterSecond = registerReloadGuard(second);
    try {
      await requestWindowReload(reload);

      expect(first).toHaveBeenCalledOnce();
      expect(second).toHaveBeenCalledOnce();
      expect(reload).toHaveBeenCalledOnce();
    } finally {
      unregisterFirst();
      unregisterSecond();
    }
  });

  it('stops asking a guard once it is unregistered', async () => {
    const reload = vi.fn();
    const guard = vi.fn().mockResolvedValue(false);
    const unregister = registerReloadGuard(guard);
    unregister();

    await requestWindowReload(reload);

    expect(guard).not.toHaveBeenCalled();
    expect(reload).toHaveBeenCalledOnce();
  });

  it('proceeds with reload if a guard throws so the user is not trapped on an error screen', async () => {
    const reload = vi.fn();
    const unregister = registerReloadGuard(async () => {
      throw new Error('guard boom');
    });
    try {
      await requestWindowReload(reload);

      expect(reload).toHaveBeenCalledOnce();
    } finally {
      unregister();
    }
  });

  it('coalesces concurrent reload requests while a guard is pending', async () => {
    const reload = vi.fn();
    let resolveGuard: ((allowed: boolean) => void) | null = null;
    const guard = vi.fn(
      () =>
        new Promise<boolean>((resolve) => {
          resolveGuard = resolve;
        }),
    );
    const unregister = registerReloadGuard(guard);
    try {
      const firstCall = requestWindowReload(reload);
      const secondCall = requestWindowReload(reload);

      expect(guard).toHaveBeenCalledOnce();
      resolveGuard!(true);
      await Promise.all([firstCall, secondCall]);

      expect(reload).toHaveBeenCalledOnce();
    } finally {
      unregister();
    }
  });
});
