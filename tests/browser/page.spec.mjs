// The page script (src/web/app.js) against a real `conn serve`: signing in, changes, reloads
// on another tab's change and not while typing, the one build stream per browser, renaming,
// and the mark on the card of the terminal last focused.

import { expect, test } from './fixtures.mjs';
import { interactive, sessionId, window } from './world.mjs';

const ALPHA = sessionId('1a1a1a1a');
const BETA = sessionId('2b2b2b2b');

/// Two sessions waiting on a permission prompt: two inbox cards, whatever any gist says.
const twoWaiting = async (world) => {
  await world.setSessions([
    interactive({ id: ALPHA, name: 'alpha', status: 'waiting', waitingFor: 'permission prompt' }),
    interactive({ id: BETA, name: 'beta', status: 'waiting', waitingFor: 'permission prompt' }),
  ]);
};

const card = (page, id) => page.locator(`article.card[id="${id}"]`);
const pinButton = (page, id) => card(page, id).locator('.pin-toggle button');

/// Signs `page` in and waits for the server's first listing to show both cards: a session's
/// page asked for before that is a page saying there is no such session, which never reloads.
const signIn = async (page, world) => {
  await page.goto(world.signIn);
  await expect(card(page, ALPHA)).toBeVisible();
  await expect(card(page, BETA)).toBeVisible();
};

/// A mark that lives in the page's window until it reloads.
const markPage = (page) =>
  page.evaluate(() => {
    window.notReloaded = true;
  });
/// Whether the page reloaded since it was marked; a page caught navigating has not finished
/// reloading, and is asked again.
const reloaded = (page) =>
  page.evaluate(() => window.notReloaded !== true).catch(() => false);

test('signing in sets the cookie and lands on the inbox with the waiting cards', async ({
  page,
  world,
}) => {
  await twoWaiting(world);
  await signIn(page, world);
  await expect(page).toHaveURL(`${world.origin}/`);
  const cookies = await page.context().cookies(world.origin);
  expect(cookies.map((cookie) => cookie.name)).toEqual([`conn-${world.port}`]);
});

test('a page without the cookie is refused', async ({ page, world }) => {
  const reply = await page.goto(`${world.origin}/`);
  expect(reply.status()).toBe(401);
});

// Mutation: send a change without `X-Conn-Token` (red, as is the rename test).
test('a change is sent with the write token and the page reloads to show it', async ({
  page,
  world,
}) => {
  await twoWaiting(world);
  await signIn(page, world);
  await expect(pinButton(page, ALPHA)).toHaveAttribute('aria-pressed', 'false');
  await pinButton(page, ALPHA).click();
  await expect(pinButton(page, ALPHA)).toHaveAttribute('aria-pressed', 'true');
});

// Mutation: drop the `typing` hold from `reading()` (red: the page reloads under the field).
test("another tab's change reloads this page, but not while something is typed in it", async ({
  context,
  world,
}) => {
  await twoWaiting(world);
  const watching = await context.newPage();
  const acting = await context.newPage();
  await signIn(watching, world);
  await acting.goto(`${world.origin}/sessions/${ALPHA}`);

  await markPage(watching);
  await pinButton(acting, ALPHA).click();
  await expect.poll(() => reloaded(watching)).toBe(true);
  await expect(pinButton(watching, ALPHA)).toHaveAttribute('aria-pressed', 'true');

  // Typing holds the page: the change waits until the field lets go of the focus.
  await watching.goto(`${world.origin}/sessions/${BETA}`);
  const field = watching.locator('input.rename');
  await field.fill('half a na');
  await markPage(watching);
  await acting.goto(`${world.origin}/sessions/${BETA}`);
  await pinButton(acting, BETA).click();
  await expect(pinButton(acting, BETA)).toHaveAttribute('aria-pressed', 'true');
  // The watching tab has had the build and asked for its fingerprint: give it time to reload,
  // which it must not.
  await watching.waitForTimeout(3_000);
  expect(await reloaded(watching)).toBe(false);
  await expect(field).toHaveValue('half a na');
  await field.blur();
  await expect.poll(() => reloaded(watching)).toBe(true);
  await expect(pinButton(watching, BETA)).toHaveAttribute('aria-pressed', 'true');
});

// Mutation: have every tab `listen()` without the lock (red: no tab holds it).
test('one tab of the browser holds the build stream, and another takes it when it closes', async ({
  context,
  world,
}) => {
  await twoWaiting(world);
  // The tab of each build stream opened, in order. Playwright does not report a stream ending
  // when its tab reloads, so who holds one now is read from the lock that decides it.
  const openedBy = [];
  context.on('request', (request) => {
    if (new URL(request.url()).pathname === '/events') openedBy.push(request.frame().page());
  });
  /// The `conn.events` lock as the browser sees it: how many tabs hold it, how many wait.
  const lock = (page) =>
    page
      .evaluate(async () => {
        const { held, pending } = await navigator.locks.query();
        const named = (locks) => locks.filter((lock) => lock.name === 'conn.events').length;
        return { held: named(held), pending: named(pending) };
      })
      .catch(() => null); // Caught reloading: asked again.

  const first = await context.newPage();
  await signIn(first, world);
  const second = await context.newPage();
  await second.goto(`${world.origin}/sessions`);
  await expect(card(second, ALPHA)).toBeVisible();
  // One holds it and the other waits; sampled over a few seconds, through any reload (a tab
  // that reloads lets go, and the one waiting takes it).
  for (let sample = 0; sample < 6; sample += 1) {
    await expect.poll(() => lock(second)).toEqual({ held: 1, pending: 1 });
    await second.waitForTimeout(500);
  }

  // Closing the tab that opened the latest stream hands the stream to the other.
  const holder = openedBy.at(-1);
  const other = holder === first ? second : first;
  const before = openedBy.length;
  await holder.close();
  await expect.poll(() => openedBy.slice(before)).toContain(other);
  await expect.poll(() => lock(other)).toEqual({ held: 1, pending: 0 });
});

test('a session renamed on its page is named so on its page and its card', async ({
  page,
  world,
}) => {
  await twoWaiting(world);
  await signIn(page, world);
  await page.goto(`${world.origin}/sessions/${ALPHA}`);
  const field = page.locator('input.rename');
  await expect(field).toHaveValue('alpha');
  await field.fill('Parser rework');
  await page.getByRole('button', { name: 'Rename' }).click();
  await expect(page.locator('main > h2').first()).toHaveText(/^Parser rework/);
  await expect(field).toHaveValue('Parser rework');
  await page.goto(`${world.origin}/`);
  await expect(card(page, ALPHA).locator('a.name')).toHaveText('Parser rework');

  // Empty, it takes the name away, the listing's included: with no ticket, title or prompt to
  // name it by, the session is called by its id's first block.
  await page.goto(`${world.origin}/sessions/${ALPHA}`);
  await page.locator('input.rename').fill('');
  await page.getByRole('button', { name: 'Rename' }).click();
  await expect(page.locator('main > h2').first()).toHaveText('1a1a1a1a');
  await expect(page.locator('input.rename')).toHaveValue('');
});

// Mutation: listen for another event than `focus` (red: the mark moves only on a reload).
test('the card of the terminal focused last is marked, and the mark follows the focus', async ({
  page,
  world,
}) => {
  await twoWaiting(world);
  await world.setWindows([
    window({ id: 1, title: 'alpha · 1a1a1a1a', focusedAt: 200 }),
    window({ id: 2, title: 'beta · 2b2b2b2b', focusedAt: 100 }),
  ]);
  await signIn(page, world);
  await expect(card(page, ALPHA)).toHaveClass(/\bterminal\b/);
  await expect(card(page, BETA)).not.toHaveClass(/\bterminal\b/);

  await world.setWindows([
    window({ id: 1, title: 'alpha · 1a1a1a1a', focusedAt: 200 }),
    window({ id: 2, title: 'beta · 2b2b2b2b', focusedAt: 300 }),
  ]);
  // The browser window getting the focus is what asks again, with no reload.
  await markPage(page);
  await page.evaluate(() => window.dispatchEvent(new Event('focus')));
  await expect(card(page, BETA)).toHaveClass(/\bterminal\b/);
  await expect(card(page, ALPHA)).not.toHaveClass(/\bterminal\b/);
  expect(await reloaded(page)).toBe(false);
});

/// Alpha's turn end and beta's permission prompt in the inbox; alpha chosen with a click, then
/// put on a wait, which takes its card out of the queue: the page keeps it, shown in its place.
/// The hold outlives the page's own reloads.
const heldAlpha = async (page, world) => {
  await world.setSessions([
    interactive({ id: ALPHA, name: 'alpha', status: 'idle' }),
    interactive({ id: BETA, name: 'beta', status: 'waiting', waitingFor: 'permission prompt' }),
  ]);
  await world.setTurn({ id: ALPHA, name: 'alpha', text: 'Ready for review.' });
  await world.restart();
  await signIn(page, world);
  await card(page, ALPHA).locator('.cwd').click();
  await world.wait(ALPHA, 'rollout:ship');
  const kept = page.locator('[data-held]').filter({ has: card(page, ALPHA) });
  await expect(kept).toBeVisible();
  await page.reload();
  await expect(kept).toBeVisible();
  return kept;
};

// Mutation: drop `onLookAway(letGo)` (red: the card is still kept after the reload).
test('the card kept in the inbox goes once the window loses the focus', async ({ page, world }) => {
  const kept = await heldAlpha(page, world);
  await page.evaluate(() => window.dispatchEvent(new Event('blur')));
  await page.reload();
  await expect(card(page, BETA)).toBeVisible();
  await expect(kept).toBeHidden();
});

// Mutation: drop the `visibilitychange` listener from `onLookAway` (red: still kept).
test('the card kept in the inbox goes once its tab is hidden', async ({ page, world }) => {
  const kept = await heldAlpha(page, world);
  // A headless page is never hidden: the tab is made to say it is, for this one event.
  await page.evaluate(() => {
    Object.defineProperty(document, 'visibilityState', { value: 'hidden', configurable: true });
    document.dispatchEvent(new Event('visibilitychange'));
    delete document.visibilityState;
  });
  await page.reload();
  await expect(card(page, BETA)).toBeVisible();
  await expect(kept).toBeHidden();
});

// Mutation: drop the let-go on a page other than the inbox (red: kept on coming back).
test('the card kept in the inbox goes once another page is opened', async ({ page, world }) => {
  const kept = await heldAlpha(page, world);
  await page.goto(`${world.origin}/sessions`);
  await page.goto(`${world.origin}/`);
  await expect(card(page, BETA)).toBeVisible();
  await expect(kept).toBeHidden();
});

// Mutation: drop `stopPropagation` (red: the click chooses the card again, kept after the
// reload); drop `letGo()` from the button (red: likewise).
test("the kept card's Done lets it go at once and for good", async ({ page, world }) => {
  const kept = await heldAlpha(page, world);
  await kept.getByRole('button', { name: 'Done' }).click();
  await expect(kept).toBeHidden();
  await page.reload();
  await expect(card(page, BETA)).toBeVisible();
  await expect(kept).toBeHidden();
});

// Mutation: record `answer.open` instead of what the click makes of it, or do not apply what
// was kept (red).
test('a question opened or closed stays so when the page reloads', async ({ page, world }) => {
  await twoWaiting(world);
  const answer = (minute, question) => ({
    session: ALPHA,
    asked: `2026-12-01T10:0${minute}:00Z`,
    at: `2026-12-01T10:0${minute}:30Z`,
    question,
    prompt: 'typed words',
    answer: 'Because of the reason.',
  });
  await world.setAnswers([answer(1, 'The older one'), answer(2, 'The newer one')]);
  await signIn(page, world);
  await page.goto(`${world.origin}/sessions/${ALPHA}`);
  const question = (title) => page.locator('details.answer', { hasText: title });
  await expect(question('The older one')).not.toHaveAttribute('open', '');
  await question('The older one').locator('summary').click();
  await question('The newer one').locator('summary').click();
  await question('The newer one').locator('summary').click();
  await markPage(page);
  await page.reload();
  expect(await reloaded(page)).toBe(true);
  await expect(question('The older one')).toHaveAttribute('open', '');
  await expect(question('The newer one')).not.toHaveAttribute('open', '');
  await expect(question('The older one').locator('.you-asked')).toHaveText('typed words');
});

const pastSession = (n) => sessionId(`3c3c3c${n.toString(16).padStart(2, '0')}`);

/// The Dormant page over 55 ended sessions, `project-1` the newest, once it shows the fifty it
/// draws.
const openDormant = async (page, world) => {
  for (let n = 1; n <= 55; n += 1) {
    await world.setTurn({ id: pastSession(n), name: `project-${n}`, text: `Finished ${n}.`, endedAgo: 60 * n });
  }
  await world.restart();
  await page.goto(world.signIn);
  await page.goto(`${world.origin}/dormant`);
  // Read a batch at a time after the start; the page reloads as they come.
  await expect(page.locator('#filtered .row')).toHaveCount(50);
  await expect(page.locator('#filtered')).toContainText('of 55 dormant');
  // The first read of the plan's usage changes the header of every page once.
  await expect(page.locator('.usage')).toBeVisible();
};

// The page draws the newest fifty of its rows; the filter asks the server for the rest. The
// rows it brings work as the page's own: their Copy button copies.
// Mutation: do not ask the server (red, the oldest never shows); do not swap what it answers
// (red); bind Copy to the buttons the page was drawn with (red).
test('the dormant filter finds a session the page does not draw', async ({ page, world }) => {
  await openDormant(page, world);
  const oldest = page.locator('#filtered .row', { hasText: 'project-55' });
  await expect(oldest).toHaveCount(0);
  await page.locator('#filter').fill('PROJECT-55');
  await expect(oldest).toBeVisible();
  await expect(page.locator('#filtered .row')).toHaveCount(1);
  await expect(page).toHaveURL(`${world.origin}/dormant?filter=PROJECT-55`);
  await page.context().grantPermissions(['clipboard-read', 'clipboard-write']);
  await oldest.locator('button.copy').first().click();
  await expect
    .poll(() => page.evaluate(() => navigator.clipboard.readText()))
    .toContain(`--resume ${pastSession(55)}`);
  await page.locator('#filter').fill('');
  await expect(page.locator('#filtered .row')).toHaveCount(50);
});

// What a build changed in the header while one types comes with the filter's answer, which keeps
// the page from reloading for it; "hold" stays as it was ticked.
// Mutation: leave the header (red, no Inbox count); take the drawn "hold" (red, unticked).
test('the filter brings the header up to date', async ({ page, world }) => {
  await openDormant(page, world);
  const inbox = page.locator('nav a', { hasText: 'Inbox' });
  await expect(inbox).toHaveText('Inbox');
  await page.locator('#hold').check();
  await twoWaiting(world);
  await expect
    .poll(async () => (await page.request.get(`${world.origin}/dormant`)).text())
    .toContain('Inbox (2)');
  await expect(inbox).toHaveText('Inbox');
  await page.locator('#filter').fill('project-55');
  await expect(inbox).toHaveText('Inbox (2)');
  await expect(page.locator('#hold')).toBeChecked();
  await expect(page.locator('#freshness')).toHaveClass(/held/);
});

// An answer that comes after a later one is dropped, and the page, now showing what the server
// draws for the new address, is not reloaded for the change.
// Mutation: show whichever answer comes last (red, project-54); leave the fingerprint the page
// was drawn with (red, it reloads).
test('a late filter answer is dropped and filtering reloads nothing', async ({ page, world }) => {
  await openDormant(page, world);
  let release;
  const held = new Promise((resolve) => {
    release = resolve;
  });
  let late;
  await page.route('**/dormant?filter=project-54', async (route) => {
    await held;
    await route.continue();
    late = true;
  });
  const asked = page.waitForRequest('**/dormant?filter=project-54');
  await page.locator('#filter').fill('project-54');
  await asked;
  await page.locator('#filter').fill('project-55');
  const row = page.locator('#filtered .row');
  await expect(row).toHaveCount(1);
  await expect(row).toContainText('project-55');
  const answered = page.waitForResponse('**/dormant?filter=project-54');
  release();
  await (await answered).finished();
  expect(late).toBe(true);
  await markPage(page);
  await page.locator('#filter').blur();
  // Two builds, two seconds apart, are each asked about.
  for (let build = 0; build < 2; build += 1) {
    await page.waitForResponse('**/fingerprint?page=*project-55');
  }
  await expect(row).toContainText('project-55');
  expect(await reloaded(page)).toBe(false);
});
