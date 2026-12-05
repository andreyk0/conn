// A world for one test: a real `conn serve` over a scratch Claude directory and state
// directory, with the programs it runs (`claude`, `niri`, `gh`, `acli`, `notify-send`,
// `xdg-open`) replaced by stubs first on its PATH. `claude agents` and `niri msg windows` print
// what the test last set; the others fail or do nothing, so nothing leaves the machine.

import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { chmod, mkdir, mkdtemp, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const here = path.dirname(fileURLToPath(import.meta.url));
const BINARY = process.env.CONN_BIN ?? path.resolve(here, '../../target/debug/conn');
/// How long the server may take to print its sign-in URL; a debug build starts in well under a
/// second.
const START_MS = 10_000;
/// How long Ctrl-C may take: the server ends its build streams and has nothing else to wait for.
const STOP_MS = 5_000;

/// A session's id whose first block is `block` (eight hex digits): the block is what a terminal
/// title is matched by, so each session of a world needs its own.
export const sessionId = (block) => `${block}-0000-4000-8000-000000000001`;

/// One entry of `claude agents --json --all`, in the shape Claude Code prints.
export const interactive = ({ id, name, status = 'idle', waitingFor }) => ({
  pid: 1, // Never looked up: the listing is what says the session runs.
  cwd: `/home/dev/${name}`,
  kind: 'interactive',
  startedAt: Date.now() - 600_000,
  sessionId: id,
  name,
  status,
  ...(waitingFor ? { waitingFor } : {}),
});

/// One kitty window of `niri msg --json windows`; `focusedAt` is in seconds, or absent for a
/// window never focused.
export const window = ({ id, title, focusedAt }) => ({
  id,
  title,
  app_id: 'kitty',
  pid: 5000 + id,
  workspace_id: 1,
  is_focused: false,
  is_floating: false,
  is_urgent: false,
  focus_timestamp: focusedAt === undefined ? null : { secs: focusedAt, nanos: 0 },
  layout: {},
});

const script = (body) => `#!/bin/sh\n${body}\n`;

export class World {
  constructor(dir, port) {
    this.dir = dir;
    this.port = port;
    this.origin = `http://127.0.0.1:${port}`;
  }

  /// Starts a server on `port` over an empty world: no session, no window.
  static async start(port) {
    const dir = await mkdtemp(path.join(tmpdir(), 'conn-browser-'));
    const world = new World(dir, port);
    for (const sub of ['bin', 'claude/projects', 'claude/sessions', 'state', 'home']) {
      await mkdir(path.join(dir, sub), { recursive: true });
    }
    await world.setSessions([]);
    await world.setWindows([]);
    const stubs = {
      claude: script(
        `[ "$1 $2 $3" = "agents --json --all" ] && exec cat '${dir}/listing.json'\nexit 1`,
      ),
      niri: script(`exec cat '${dir}/windows.json'`),
      gh: script('echo "a stub: no GitHub here" >&2\nexit 1'),
      acli: script('echo "a stub: no Jira here" >&2\nexit 1'),
      'notify-send': script('exit 0'),
      'xdg-open': script('exit 0'),
    };
    for (const [name, body] of Object.entries(stubs)) {
      const file = path.join(dir, 'bin', name);
      await writeFile(file, body);
      await chmod(file, 0o755);
    }
    await writeFile(
      path.join(dir, 'config.toml'),
      `[paths]\nclaude_dir = "${dir}/claude"\nstate_dir = "${dir}/state"\n`,
    );
    await world.#serve();
    return world;
  }

  /// The sessions `claude agents` lists from now on; the server reads them at its next poll.
  async setSessions(sessions) {
    await writeFile(path.join(this.dir, 'listing.json'), JSON.stringify(sessions));
  }

  /// The windows `niri` lists from now on.
  async setWindows(windows) {
    await writeFile(path.join(this.dir, 'windows.json'), JSON.stringify(windows));
  }

  async #serve() {
    this.server = spawn(BINARY, ['serve', '--port', String(this.port)], {
      env: {
        ...process.env,
        PATH: `${path.join(this.dir, 'bin')}:${process.env.PATH}`,
        HOME: path.join(this.dir, 'home'),
        CONN_CONFIG: path.join(this.dir, 'config.toml'),
      },
      stdio: ['ignore', 'pipe', 'pipe'],
    });
    this.log = '';
    this.server.stderr.on('data', (chunk) => {
      this.log += chunk;
    });
    let out = '';
    const signIn = new Promise((resolve, reject) => {
      this.server.stdout.on('data', (chunk) => {
        out += chunk;
        if (out.includes('\n')) resolve(out.split('\n')[0]);
      });
      this.server.on('exit', (code) => reject(new Error(`conn serve exited (${code}): ${this.log}`)));
    });
    this.signIn = await within(signIn, START_MS, 'conn serve printed no sign-in URL');
  }

  /// Ctrl-C, then the directory is removed. Fails when the server outlives `STOP_MS`.
  async stop() {
    try {
      if (this.server && this.server.exitCode === null) {
        const exited = once(this.server, 'exit');
        this.server.kill('SIGINT');
        try {
          await within(exited, STOP_MS, `conn serve did not stop in ${STOP_MS} ms of Ctrl-C`);
        } catch (error) {
          this.server.kill('SIGKILL');
          throw error;
        }
      }
    } finally {
      await rm(this.dir, { recursive: true, force: true });
    }
  }
}

const within = (promise, ms, message) => {
  let timer;
  const timeout = new Promise((_, reject) => {
    timer = setTimeout(() => reject(new Error(message)), ms);
  });
  return Promise.race([promise, timeout]).finally(() => clearTimeout(timer));
};
