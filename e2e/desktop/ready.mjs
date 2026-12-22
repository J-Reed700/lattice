/**
 * Waits until the app's page answers and exposes the Tauri API, then gives
 * later scripts `scriptTimeout` milliseconds each.
 *
 * WebDriver attaches while the window is still loading, and the driver can
 * lose the reply to a script sent then: it keeps the result in a variable on
 * the page and polls for it until the script timeout. So the question is asked
 * again rather than waited on. Each try only reads one property, so 5 s
 * without an answer means the reply is not coming; a page that is merely slow
 * is asked again until the 30 s are up.
 */
export async function waitForPage(browser, scriptTimeout) {
  await browser.setTimeout({ script: 5_000, implicit: 0 });
  await browser.waitUntil(async () => browser.execute(() => Boolean(window.__TAURI__?.core)), { timeout: 30_000 });
  await browser.setTimeout({ script: scriptTimeout });
}
