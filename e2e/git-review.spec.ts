import { expect, type Page } from '@playwright/test';
import {
  AUTH_PATH,
  installGitReviewFixture,
  REPO_ROOT,
  REVIEW_ID,
  ROUTER_PATH,
} from './fixtures/gitReview';
import { argsOf, journeyTest } from './fixtures/shell';

const test = journeyTest(installGitReviewFixture);

async function modKey(page: Page): Promise<'Meta' | 'Control'> {
  return page.evaluate(() => (navigator.platform.toUpperCase().includes('MAC') ? 'Meta' : 'Control'));
}

async function openReview(page: Page) {
  await page.goto(`/review?review=${REVIEW_ID}`);
  await expect(page.getByRole('banner', { name: 'Review toolbar' })).toBeVisible();
  await expect(page.getByRole('group', { name: `${AUTH_PATH}, modified` })).toBeVisible();
  await expect(page.getByRole('group', { name: `${ROUTER_PATH}, modified` })).toBeVisible();
}

test('Review start screen opens a repository, navigates columns with l/h, toggles viewed, and filters files', async ({
  page,
  backend,
}) => {
  backend.state.reviewExists = false;
  await page.goto('/review');
  await expect(page.getByRole('heading', { name: 'Review', exact: true })).toBeVisible();
  await expect(page.getByText('lattice-demo', { exact: true })).toBeVisible();

  await page.getByRole('button', { name: 'Review uncommitted changes' }).click();
  await expect(page).toHaveURL(new RegExp(`/review\\?review=${REVIEW_ID}$`));
  await expect(page.getByRole('banner', { name: 'Review toolbar' })).toContainText('0 of 2 viewed');

  const authColumn = page.getByRole('group', { name: `${AUTH_PATH}, modified` });
  const routerColumn = page.getByRole('group', { name: `${ROUTER_PATH}, modified` });
  await expect(authColumn).toBeVisible();
  await expect(routerColumn).toBeVisible();
  await expect(authColumn.getByLabel(`Contents of ${AUTH_PATH}`)).toContainText('const ttlSeconds = 600;');
  await expect(routerColumn.getByLabel(`Contents of ${ROUTER_PATH}`)).toContainText("'/review'");

  // Keyboard column navigation: l moves to the next column, h moves back.
  await authColumn.locator('header.review-column__header').click();
  await expect(authColumn).toHaveAttribute('data-focused', 'true');
  await page.keyboard.press('l');
  await expect(routerColumn).toHaveAttribute('data-focused', 'true');
  await page.keyboard.press('h');
  await expect(authColumn).toHaveAttribute('data-focused', 'true');

  // Toggle viewed mark on the first file.
  const viewedBox = page.getByRole('checkbox', { name: `Viewed: ${AUTH_PATH}` });
  await viewedBox.click();
  await expect(viewedBox).toBeChecked();
  await expect(page.getByRole('banner', { name: 'Review toolbar' })).toContainText('1 of 2 viewed');
  expect(argsOf(backend, 'git_review_set_viewed').at(-1)).toMatchObject({
    reviewId: REVIEW_ID,
    path: AUTH_PATH,
    viewed: true,
  });

  // Filter files by path text and then clear the filter chip.
  await page.getByRole('button', { name: 'Filter', exact: true }).click();
  await page.getByRole('menuitem', { name: 'Path contains' }).click();
  await page.getByRole('textbox', { name: 'Path contains' }).fill('router');
  await page.getByRole('textbox', { name: 'Path contains' }).press('Enter');
  await expect(routerColumn).toBeVisible();
  await expect(authColumn).toHaveCount(0);
  await expect(page.getByText('1 hidden')).toBeVisible();

  await page.getByRole('button', { name: 'Remove filter: Path contains “router”' }).click();
  await expect(authColumn).toBeVisible();
  await expect(routerColumn).toBeVisible();
});

test('inline discussions support creating a thread, replying, resolving, and reopening', async ({ page, backend }) => {
  await openReview(page);
  const authColumn = page.getByRole('group', { name: `${AUTH_PATH}, modified` });
  const routerColumn = page.getByRole('group', { name: `${ROUTER_PATH}, modified` });
  await expect(routerColumn.getByLabel(`Contents of ${ROUTER_PATH}`)).toContainText("'/review'");

  // Navigate to the router column so it scrolls fully into view, then press `c` to start a discussion on its change.
  await authColumn.locator('header.review-column__header').click();
  await page.keyboard.press('l');
  await expect(routerColumn).toHaveAttribute('data-focused', 'true');
  await page.keyboard.press('c');

  const composer = routerColumn.getByRole('form', { name: 'Comment' });
  await expect(composer).toBeVisible();
  await composer.getByRole('button', { name: 'Question', exact: true }).click();
  await composer.getByRole('textbox', { name: 'Comment' }).fill('Should this route stay behind a feature flag?');
  await composer.getByRole('button', { name: 'Post', exact: true }).click();

  const thread = routerColumn.getByRole('article', { name: /Discussion on line 4 \(head\), open/ });
  await expect(thread).toBeVisible();
  await expect(thread).toContainText('Should this route stay behind a feature flag?');
  expect(argsOf(backend, 'git_review_add_discussion').at(-1)).toMatchObject({
    reviewId: REVIEW_ID,
    kind: 'question',
    body: 'Should this route stay behind a feature flag?',
  });

  // Reply to the thread.
  await thread.getByRole('button', { name: 'Reply', exact: true }).click();
  const replyForm = thread.getByRole('form', { name: 'Reply' });
  await replyForm.getByRole('textbox', { name: 'Reply' }).fill('Verified — it is ready to ship.');
  await replyForm.getByRole('button', { name: 'Reply', exact: true }).click();
  await expect(thread).toContainText('Verified — it is ready to ship.');
  expect(argsOf(backend, 'git_review_add_comment').at(-1)).toMatchObject({
    body: 'Verified — it is ready to ship.',
  });

  // Resolve and then reopen the discussion.
  await thread.getByRole('button', { name: 'Resolve', exact: true }).click();
  const resolvedThread = routerColumn.getByRole('article', { name: /Discussion on line 4 \(head\), resolved/ });
  await expect(resolvedThread).toBeVisible();
  await expect(resolvedThread.getByRole('button', { name: 'Reopen', exact: true })).toBeVisible();
  expect(argsOf(backend, 'git_review_set_discussion_state').at(-1)).toMatchObject({ state: 'resolved' });

  await resolvedThread.getByRole('button', { name: 'Reopen', exact: true }).click();
  await expect(thread).toBeVisible();
  await expect(thread.getByRole('button', { name: 'Resolve', exact: true })).toBeVisible();
  expect(argsOf(backend, 'git_review_set_discussion_state').at(-1)).toMatchObject({ state: 'open' });
});

test('code tangents let a reviewer ask about a change and show the inline tangent conversation', async ({
  page,
  backend,
}) => {
  await openReview(page);
  const authColumn = page.getByRole('group', { name: `${AUTH_PATH}, modified` });
  const routerColumn = page.getByRole('group', { name: `${ROUTER_PATH}, modified` });
  await expect(routerColumn.getByLabel(`Contents of ${ROUTER_PATH}`)).toContainText("'/review'");

  // Navigate to the router column so it scrolls fully into view, then press `t` to ask a code tangent.
  await authColumn.locator('header.review-column__header').click();
  await page.keyboard.press('l');
  await expect(routerColumn).toHaveAttribute('data-focused', 'true');
  await page.keyboard.press('t');

  const popover = page.getByRole('dialog', { name: /Ask about .*src\/router\.ts/ });
  await expect(popover).toBeVisible();
  await popover.getByLabel('Your question').fill('Why is /review added to ROUTES?');
  await popover.getByRole('button', { name: 'Ask', exact: true }).click();

  await expect(popover).toHaveCount(0);
  const tangentCard = routerColumn.getByRole('region', { name: /Tangent on .*src\/router\.ts/ });
  await expect(tangentCard).toBeVisible();
  await expect(tangentCard).toContainText('Explanation for: Why is /review added to ROUTES?');
  expect(argsOf(backend, 'create_code_tangent')).toHaveLength(1);
  expect(argsOf(backend, 'create_code_tangent')[0]).toMatchObject({
    request: {
      anchor: {
        root: REPO_ROOT,
        path: ROUTER_PATH,
        startLine: 4,
        surface: 'review',
        reviewId: REVIEW_ID,
      },
    },
  });
});

test('Edit mode guards unsaved changes on leave, saves with shortcut, and leaves cleanly after save', async ({
  page,
  backend,
}) => {
  await openReview(page);
  const mod = await modKey(page);
  const editButton = page.getByRole('banner', { name: 'Review toolbar' }).getByRole('button', { name: /^Edit\b/ });
  const authColumn = page.getByRole('group', { name: `${AUTH_PATH}, modified` });

  // Enter Edit mode via shortcut.
  await page.keyboard.press(`${mod}+e`);
  await expect(editButton).toHaveAttribute('aria-pressed', 'true');
  const editor = authColumn.getByLabel(`Contents of ${AUTH_PATH}`);
  await expect(editor).toHaveAttribute('contenteditable', 'true');
  expect(argsOf(backend, 'explorer_read_file').some((args) => args.path === AUTH_PATH)).toBe(true);

  // Type an edit into the file so the buffer becomes dirty.
  await editor.getByText('export interface Session {').click();
  await page.keyboard.press('Enter');
  await page.keyboard.type('// edited in review');
  const saveButton = authColumn.getByRole('button', { name: `Save ${AUTH_PATH}` });
  await expect(saveButton).toBeVisible();

  // Attempt to leave Edit mode while dirty: the unsaved-edits guard blocks leaving.
  await editButton.click();
  const guardDialog = page.getByRole('dialog', { name: 'Save your changes to this file?' });
  await expect(guardDialog).toBeVisible();
  await expect(guardDialog).toContainText('auth.ts');

  // Cancel keeps the user in Edit mode with their dirty edit intact.
  await guardDialog.getByRole('button', { name: 'Cancel', exact: true }).click();
  await expect(guardDialog).toHaveCount(0);
  await expect(editButton).toHaveAttribute('aria-pressed', 'true');
  await expect(editor).toContainText('// edited in review');

  // Save with Cmd/Ctrl+S and verify disk save + clean dirty state.
  await editor.getByText('// edited in review').click();
  await page.keyboard.press(`${mod}+s`);
  await expect(saveButton).toHaveCount(0);
  const saves = argsOf(backend, 'explorer_save_file');
  expect(saves).toHaveLength(1);
  expect(saves[0]).toMatchObject({
    root: REPO_ROOT,
    path: AUTH_PATH,
    expectedFingerprint: 'fp-auth-1',
  });
  expect(String(saves[0].text)).toContain('// edited in review');
  await expect(page.getByText('Your saved edits join the review when you leave Edit or refresh.')).toBeVisible();

  // Leaving Edit mode now exits cleanly without the unsaved dialog and refreshes the review.
  await editButton.click();
  await expect(page.getByRole('dialog', { name: 'Save your changes to this file?' })).toHaveCount(0);
  await expect(editButton).toHaveAttribute('aria-pressed', 'false');
  expect(argsOf(backend, 'git_review_refresh').length).toBeGreaterThanOrEqual(1);
  await expect(authColumn.getByLabel(`Contents of ${AUTH_PATH}`)).toContainText('// edited in review');
});

test('applying a suggestion writes to disk and supports Undo from the toast', async ({ page, backend }) => {
  await openReview(page);
  const authColumn = page.getByRole('group', { name: `${AUTH_PATH}, modified` });
  const suggestionThread = authColumn.getByRole('article', { name: /Discussion on line 7 \(head\), open/ });
  await expect(suggestionThread).toContainText('Bump the default session TTL to 15 minutes.');

  await suggestionThread.getByRole('button', { name: 'Apply', exact: true }).click();

  await expect.poll(() => argsOf(backend, 'explorer_save_file').length).toBe(1);
  const firstSave = argsOf(backend, 'explorer_save_file')[0];
  expect(firstSave).toMatchObject({
    root: REPO_ROOT,
    path: AUTH_PATH,
    expectedFingerprint: 'fp-auth-1',
  });
  expect(String(firstSave.text)).toContain('const ttlSeconds = 900;');
  expect(String(firstSave.text)).not.toContain('const ttlSeconds = 600;');

  await expect(page.getByText('Applied the suggestion')).toBeVisible();
  const undoButton = page.getByRole('button', { name: 'Undo', exact: true });
  await expect(undoButton).toBeVisible();

  await undoButton.click();
  await expect.poll(() => argsOf(backend, 'explorer_save_file').length).toBe(2);
  const undoSave = argsOf(backend, 'explorer_save_file')[1];
  expect(undoSave).toMatchObject({
    root: REPO_ROOT,
    path: AUTH_PATH,
    expectedFingerprint: 'fp-src-auth-ts-2',
  });
  expect(String(undoSave.text)).toContain('const ttlSeconds = 600;');
  await expect(page.getByText('Took the suggestion back')).toBeVisible();
});
