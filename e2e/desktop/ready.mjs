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
function isScriptTimeout(error) {
  const name = String(error?.name ?? '').toLowerCase();
  const message = String(error?.message ?? '').toLowerCase();
  return (
    name.includes('script timeout') ||
    message.includes('script timeout') ||
    message.includes('script execution timed out')
  );
}

export async function waitForPage(browser, scriptTimeout) {
  await browser.setTimeout({ script: 5_000, implicit: 0 });
  let fatalError = null;
  await browser.waitUntil(
    async () => {
      try {
        return await browser.execute(() => Boolean(window.__TAURI__?.core));
      } catch (error) {
        if (isScriptTimeout(error)) return false;
        fatalError = error;
        return true;
      }
    },
    { timeout: 30_000 },
  );
  if (fatalError) throw fatalError;
  await browser.setTimeout({ script: scriptTimeout, implicit: 0 });
}
