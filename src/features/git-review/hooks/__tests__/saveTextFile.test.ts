import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import { saveTextFile } from '../saveTextFile';

describe('saving text as a file', () => {
  const originalCreate = URL.createObjectURL;
  const originalRevoke = URL.revokeObjectURL;

  beforeEach(() => vi.useFakeTimers());
  afterEach(() => {
    vi.useRealTimers();
    vi.restoreAllMocks();
    URL.createObjectURL = originalCreate;
    URL.revokeObjectURL = originalRevoke;
  });

  it('offers the text as a download under the name given, and lets the address go afterwards', () => {
    const create = vi.fn(() => 'blob:review-1');
    const revoke = vi.fn();
    URL.createObjectURL = create;
    URL.revokeObjectURL = revoke;
    const downloaded: Array<{ href: string; download: string; attached: boolean }> = [];
    vi.spyOn(HTMLAnchorElement.prototype, 'click').mockImplementation(function click(this: HTMLAnchorElement) {
      downloaded.push({ href: this.href, download: this.download, attached: document.body.contains(this) });
    });

    saveTextFile('fix-the-parser-comments.md', '# Comments\n');

    expect(create).toHaveBeenCalledTimes(1);
    const blob = (create.mock.calls[0] as unknown as [Blob])[0];
    expect(blob.type).toBe('text/markdown;charset=utf-8');
    expect(blob.size).toBe('# Comments\n'.length);
    expect(downloaded).toEqual([{ href: 'blob:review-1', download: 'fix-the-parser-comments.md', attached: true }]);
    // The link is not left in the page.
    expect(document.querySelector('a[download]')).toBeNull();
    expect(revoke).not.toHaveBeenCalled();
    vi.advanceTimersByTime(1000);
    expect(revoke).toHaveBeenCalledWith('blob:review-1');
  });
});
