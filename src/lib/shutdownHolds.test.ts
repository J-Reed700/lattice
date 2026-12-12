import { afterEach, describe, expect, it, vi } from 'vitest';

import { heldForShutdown, registerShutdownHold } from './shutdownHolds';

const unregister: Array<() => void> = [];
function register(hold: () => boolean) {
  const remove = registerShutdownHold(hold);
  unregister.push(remove);
  return remove;
}
afterEach(() => { unregister.splice(0).forEach(remove => remove()); });

describe('shutdown holds', () => {
  it('keep nothing open when there are none', () => {
    expect(heldForShutdown()).toBe(false);
  });

  it('keep the app open when any of them is, and let every one of them start its question', () => {
    const idle = vi.fn(() => false);
    const asking = vi.fn(() => true);
    const another = vi.fn(() => true);
    register(idle); register(asking); register(another);
    expect(heldForShutdown()).toBe(true);
    expect(idle).toHaveBeenCalledOnce();
    expect(asking).toHaveBeenCalledOnce();
    expect(another).toHaveBeenCalledOnce();
  });

  it('are asked each time, so a hold that is settled lets the next close through', () => {
    let open = true;
    register(() => open);
    expect(heldForShutdown()).toBe(true);
    open = false;
    expect(heldForShutdown()).toBe(false);
  });

  it('do not keep the app open on a fault, and do not skip the others', () => {
    register(() => { throw new Error('Not mounted'); });
    const sibling = vi.fn(() => true);
    register(sibling);
    expect(heldForShutdown()).toBe(true);
    expect(sibling).toHaveBeenCalledOnce();
    unregister.splice(0).forEach(remove => remove());
    register(() => { throw new Error('Not mounted'); });
    expect(heldForShutdown()).toBe(false);
  });

  it('unregister idempotently', () => {
    const hold = vi.fn(() => true);
    const remove = register(hold);
    remove(); remove();
    expect(heldForShutdown()).toBe(false);
    expect(hold).not.toHaveBeenCalled();
  });
});
