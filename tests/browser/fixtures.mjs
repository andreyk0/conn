// The `world` fixture: each test gets its own server on its own port, stopped after it.

import { test as base, expect } from '@playwright/test';

import { World } from './world.mjs';

/// Ports from 7400 up: each worker takes its own hundred, each test the next one. The default
/// port (7357) and the preview's (7358) stay free.
const PORT_BASE = 7400;
const PORTS_PER_WORKER = 100;
let started = 0;

export const test = base.extend({
  // The empty pattern is Playwright's: it reads which fixtures this one needs from it.
  world: async ({}, use, testInfo) => {
    const port = PORT_BASE + testInfo.workerIndex * PORTS_PER_WORKER + (started % PORTS_PER_WORKER);
    started += 1;
    const world = await World.start(port);
    try {
      await use(world);
    } finally {
      if (testInfo.status !== testInfo.expectedStatus) {
        await testInfo.attach('conn serve stderr', { body: world.log, contentType: 'text/plain' });
      }
      await world.stop();
    }
  },
});

export { expect };
