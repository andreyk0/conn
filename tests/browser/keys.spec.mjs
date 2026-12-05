// The keys (src/web/app.js, "the keys") and `conn next`, `prev`, `first` and `last`, against a
// real `conn serve`: j and k
// choose a card, o raises its terminal, r opens its reply; in a reply, Escape leaves the text
// box for its lines, j and k move between them, r writes under one and Ctrl+Enter sends. A key
// typed into a text box is always text.

import { expect, test } from './fixtures.mjs';
import { interactive, sessionId, window } from './world.mjs';

const ALPHA = sessionId('1a1a1a1a');
const BETA = sessionId('2b2b2b2b');

const card = (page, id) => page.locator(`article.card[id="${id}"]`);
/// The ids of the cards outlined as chosen.
const chosen = (page) =>
  page.locator('article.card.active').evaluateAll((cards) => cards.map((c) => c.id));

/// Two sessions on a permission prompt, each with its terminal: two inbox cards, alpha's first.
const twoWaiting = async (world) => {
  await world.setSessions([
    interactive({ id: ALPHA, name: 'alpha', status: 'waiting', waitingFor: 'permission prompt' }),
    interactive({ id: BETA, name: 'beta', status: 'waiting', waitingFor: 'permission prompt' }),
  ]);
  await world.setWindows([
    window({ id: 1, title: 'alpha · 1a1a1a1a', focusedAt: 100 }),
    window({ id: 2, title: 'beta · 2b2b2b2b', focusedAt: 50 }),
  ]);
};

const signIn = async (page, world, ids) => {
  await page.goto(world.signIn);
  for (const id of ids) await expect(card(page, id)).toBeVisible();
};

// Mutation: let j run past the last card (red: nothing chosen); drop the modifier guard (red:
// Ctrl+K moves the choice); submit no focus form on o (red: no window raised).
test('j and k choose a card, the choice outlives a reload, and o raises its terminal', async ({
  page,
  world,
}) => {
  const errors = [];
  page.on('pageerror', (error) => errors.push(error.message));
  await twoWaiting(world);
  await signIn(page, world, [ALPHA, BETA]);
  await page.keyboard.press('j');
  expect(await chosen(page)).toEqual([ALPHA]);
  await page.keyboard.press('j');
  expect(await chosen(page)).toEqual([BETA]);
  await page.keyboard.press('j');
  expect(await chosen(page), 'the last card stays chosen').toEqual([BETA]);
  expect(errors, 'no key throws').toEqual([]);
  // With Ctrl it is the browser's key.
  await page.keyboard.press('Control+k');
  expect(await chosen(page)).toEqual([BETA]);
  await page.keyboard.press('k');
  expect(await chosen(page)).toEqual([ALPHA]);
  await page.reload();
  await expect(card(page, ALPHA)).toHaveClass(/\bactive\b/);

  // Held down, o raises once, however often the key repeats.
  await page.keyboard.down('o');
  await page.keyboard.down('o');
  await page.keyboard.down('o');
  await page.keyboard.up('o');
  await expect(card(page, ALPHA).locator('.focus-result')).toHaveAttribute('data-outcome', 'focused');
  await page.waitForTimeout(500);
  expect(await world.focused()).toEqual([1]);
});

// Mutation, each ran red: start from the top when the chosen card is gone; keep one order for
// every page (the session page's click overwrites the inbox's).
test('when the chosen card goes, j goes on from where it was', async ({ page, world }) => {
  const GAMMA = sessionId('3c3c3c3c');
  const waiting = (id, name) =>
    interactive({ id, name, status: 'waiting', waitingFor: 'permission prompt' });
  await world.setSessions([waiting(ALPHA, 'alpha'), waiting(BETA, 'beta'), waiting(GAMMA, 'gamma')]);
  await signIn(page, world, [ALPHA, BETA, GAMMA]);
  const order = await page.locator('article.card[id]').evaluateAll((cards) => cards.map((c) => c.id));
  expect(order).toHaveLength(3);
  const [first, middle, last] = order;
  await page.keyboard.press('j');
  await page.keyboard.press('j');
  expect(await chosen(page)).toEqual([middle]);

  // On the way, the card is clicked on its own page, as when it is acted on there.
  await page.goto(`${world.origin}/sessions/${middle}`);
  await card(page, middle).click({ position: { x: 4, y: 4 } });
  await page.goto(`${world.origin}/`);
  await expect(card(page, middle)).toHaveClass(/\bactive\b/);

  // The middle card's session ends; the page reloads without it.
  await world.setSessions(
    [waiting(ALPHA, 'alpha'), waiting(BETA, 'beta'), waiting(GAMMA, 'gamma')].filter(
      (session) => session.sessionId !== middle,
    ),
  );
  await expect(card(page, middle)).toHaveCount(0, { timeout: 30_000 });
  await expect(card(page, first)).toBeVisible();
  await page.keyboard.press('j');
  expect(await chosen(page)).toEqual([last]);
});

// Mutation, each ran red: take Escape in every text box (the search box keeps its text);
// leave a typed box on Escape (the rename box loses the focus).
test('Escape leaves a box only when that loses nothing: a search box clears first, a typed one stays', async ({ page, world }) => {
  await twoWaiting(world);
  await signIn(page, world, [ALPHA, BETA]);
  await page.goto(`${world.origin}/sessions`);
  const filter = page.locator('#filter');
  await filter.fill('zz');
  await filter.press('Escape');
  await expect(filter).toHaveValue('');
  await expect(filter).toBeFocused();
  await page.keyboard.press('Escape');
  await expect(filter).not.toBeFocused();

  // A box typed in keeps the focus, which keeps the page from reloading over it.
  await page.goto(`${world.origin}/sessions/${BETA}`);
  const rename = page.locator('input.rename');
  await expect(rename).toHaveValue('beta');
  await rename.press('Escape');
  await expect(rename, 'an unchanged box is left').not.toBeFocused();
  await rename.fill('half a na');
  await rename.press('Escape');
  await expect(rename).toBeFocused();
  await expect(rename).toHaveValue('half a na');
});

// Mutation: send Escape to the mark at the slot's block number taken as a place in the page
// (red: the list item's mark, which follows the code block nested in it, is focused).
test('Escape from a reply goes to the line it answers, wherever the mark of that line sits', async ({
  page,
  world,
}) => {
  await world.setSessions([interactive({ id: ALPHA, name: 'alpha', status: 'idle' })]);
  await world.setTurn({
    id: ALPHA,
    name: 'alpha',
    text: '- the item\n\n  ```\n  the code\n  ```\n- second',
  });
  await world.restart();
  await signIn(page, world, [ALPHA]);
  const region = card(page, ALPHA).locator('.replyable');
  await page.keyboard.press('j');
  await page.keyboard.press('r');
  await page.keyboard.press('Escape');
  // The first mark in the page is the code block's: the item's ends its words, after it.
  const first = region.locator('.reply-mark').first();
  await expect(first).toBeFocused();
  const block = await first.getAttribute('data-block');
  await page.keyboard.press('r');
  await expect(region.locator(`.reply-slot[data-block="${block}"] textarea`)).toBeFocused();
  await page.keyboard.press('Escape');
  await expect(region.locator(`.reply-mark[data-block="${block}"]`)).toBeFocused();
});

// Mutation, each ran red: let a key typed into a text box act (r opens a slot, the text loses
// it); leave Escape in the box; make j skip no line; send nothing on Ctrl+Enter.
test('a reply is written from the keys, its keys typed as text, and sent with Ctrl+Enter', async ({
  context,
  page,
  world,
}) => {
  await context.grantPermissions(['clipboard-read', 'clipboard-write']);
  await world.setSessions([interactive({ id: ALPHA, name: 'alpha', status: 'idle' })]);
  await world.setWindows([window({ id: 1, title: 'alpha · 1a1a1a1a', focusedAt: 100 })]);
  await world.setTurn({
    id: ALPHA,
    name: 'alpha',
    text: 'First point.\n\n- item one\n- item two\n\nLast line.',
  });
  await world.restart();
  await signIn(page, world, [ALPHA]);
  const region = card(page, ALPHA).locator('.replyable');

  await page.keyboard.press('j');
  await page.keyboard.press('r');
  const general = region.locator('textarea.reply-general');
  await expect(general).toBeFocused();
  await page.keyboard.type('ok jk or r?');
  await expect(general).toHaveValue('ok jk or r?');
  await expect(region.locator('.reply-slot')).toHaveCount(0);

  // Out of the box onto the first line, then two lines down: the second item.
  await page.keyboard.press('Escape');
  const marks = region.locator('.reply-mark');
  await expect(marks.nth(0)).toBeFocused();
  await expect(page.locator('.keys-bar')).toBeVisible();
  await page.keyboard.press('j');
  await page.keyboard.press('j');
  await expect(marks.nth(2)).toBeFocused();
  await page.keyboard.press('r');
  const slot = region.locator('.reply-slot textarea');
  await expect(slot).toBeFocused();
  await page.keyboard.type('yes, j then k');
  await page.keyboard.press('Control+Enter');

  await expect(region).not.toHaveClass(/\bcomposing\b/);
  const sent = await page.evaluate(() => navigator.clipboard.readText());
  expect(sent).toBe('> item two\nyes, j then k\n\nok jk or r?');
  await expect.poll(() => world.focused()).toEqual([1]);
});

// Mutation: drop the Escape case from the line keys (red: the bar still says lines).
test('Escape on the lines goes back to the cards, where j and k move cards again', async ({
  page,
  world,
}) => {
  await world.setSessions([
    interactive({ id: ALPHA, name: 'alpha', status: 'idle' }),
    interactive({ id: BETA, name: 'beta', status: 'waiting', waitingFor: 'permission prompt' }),
  ]);
  await world.setTurn({ id: ALPHA, name: 'alpha', text: 'One.\n\nTwo.' });
  await world.restart();
  await signIn(page, world, [ALPHA, BETA]);
  // Hold the page: a reload between keys would start the keys over.
  await page.locator('#hold').check();
  await page.locator('body').click({ position: { x: 1, y: 1 } });
  // Beta's card, blocked since its session started, has waited longer than alpha's turn.
  const order = await page.locator('article.card[id]').evaluateAll((cards) => cards.map((c) => c.id));
  expect(order).toEqual([BETA, ALPHA]);
  await page.keyboard.press('j');
  await page.keyboard.press('j');
  expect(await chosen(page)).toEqual([ALPHA]);
  await page.keyboard.press('r');
  await page.keyboard.press('Escape');
  await expect(card(page, ALPHA).locator('.reply-mark').first()).toBeFocused();
  await expect(page.locator('.keys-bar')).toContainText('Reply lines');
  // j here moves the line, not the card.
  await page.keyboard.press('j');
  await expect(card(page, ALPHA).locator('.reply-mark').nth(1)).toBeFocused();
  expect(await chosen(page)).toEqual([ALPHA]);
  await page.keyboard.press('Escape');
  await expect(page.locator('.keys-bar')).toBeHidden();
  await page.keyboard.press('k');
  expect(await chosen(page)).toEqual([BETA]);
  // The reply stays open as a draft.
  await expect(card(page, ALPHA).locator('.replyable')).toHaveClass(/\bcomposing\b/);
});

// Mutation, each ran red: start after nothing (alpha twice); stop at the end instead of
// wrapping; exit 0 on an empty inbox; map prev to next, first to next, last to previous.
test('conn next, prev, first and last raise the card the walk names, wrapping', async ({
  world,
}) => {
  const empty = await world.walk('next');
  expect(empty.code).toBe(1);
  expect(empty.stderr).toContain('The inbox is empty.');

  await twoWaiting(world);
  // Focused last: a terminal that is no session's.
  await world.setWindows([
    window({ id: 1, title: 'alpha · 1a1a1a1a', focusedAt: 100 }),
    window({ id: 2, title: 'beta · 2b2b2b2b', focusedAt: 50 }),
    window({ id: 3, title: '~/work', focusedAt: 150 }),
  ]);
  // The server reads the listing at its next poll.
  await expect
    .poll(async () => (await world.walk('next')).stdout)
    .toBe('alpha · 1a1a1a1a (1 of 2 in the inbox)\n');
  expect((await world.focused()).at(-1)).toBe(1);
  // From that terminal (the stub's focus moves nothing), prev starts at the other end.
  expect((await world.walk('prev')).stdout).toBe('beta · 2b2b2b2b (2 of 2 in the inbox)\n');

  // From alpha's terminal, beta's; from beta's, round to alpha's.
  await world.setWindows([
    window({ id: 1, title: 'alpha · 1a1a1a1a', focusedAt: 200 }),
    window({ id: 2, title: 'beta · 2b2b2b2b', focusedAt: 50 }),
  ]);
  const second = await world.walk('next');
  expect(second.code).toBe(0);
  expect(second.stdout).toBe('beta · 2b2b2b2b (2 of 2 in the inbox)\n');
  // From alpha's terminal the first card is alpha's own, where next would go on to beta.
  expect((await world.walk('first')).stdout).toBe('alpha · 1a1a1a1a (1 of 2 in the inbox)\n');
  // From alpha's terminal, prev wraps round to beta.
  expect((await world.walk('prev')).stdout).toBe('beta · 2b2b2b2b (2 of 2 in the inbox)\n');
  await world.setWindows([
    window({ id: 1, title: 'alpha · 1a1a1a1a', focusedAt: 200 }),
    window({ id: 2, title: 'beta · 2b2b2b2b', focusedAt: 300 }),
  ]);
  const wrapped = await world.walk('next');
  expect(wrapped.stdout).toBe('alpha · 1a1a1a1a (1 of 2 in the inbox)\n');
  // From beta's terminal the last card is beta's own, where prev and next would go to alpha.
  expect((await world.walk('last')).stdout).toBe('beta · 2b2b2b2b (2 of 2 in the inbox)\n');
  expect((await world.focused()).slice(-5)).toEqual([2, 1, 2, 1, 2]);
});
