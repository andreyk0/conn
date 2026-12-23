# conn

`conn` is a single-binary local tool for one developer running many Claude Code terminal
sessions. A hook logs session events, a small site on 127.0.0.1 shows what is waiting on you
(one card per session that is, links resolved, pull-request state from `gh`), and `replay` and
`snapshot` report on historical transcripts and write resume commands to a file. How it decides
what is waiting, and what it reads and writes, is in [docs/design.md](docs/design.md).

## Install

```
cargo install --path . --locked
```

This puts `conn` in `~/.cargo/bin`. It needs Rust 1.99 or newer. `gh` (signed in) is optional and
gives the pull-request states; `niri` is optional and gives the "Open terminal" button and the
mark on the card of the terminal you were last in;
`notify-send` is optional and gives the desktop notification.

## Configure

`~/.config/conn/config.toml` (or the file `CONN_CONFIG` names) says which Jira project keys, Jira
host and Slack host count as links in session text. Copy [docs/config.example.toml](docs/config.example.toml)
and replace its placeholder hosts and prefixes with your own. The file is read at launch. Where
there is no Jira, leave out the `[jira]` section (or leave it empty): no key becomes a link and the
work items page says Jira is not configured. Where there is no Slack, leave out `[slack]` (or leave
it empty) too: a Slack URL is then an ordinary link. `[reviews]` reads Slack, so it needs `[slack]`.

## Register the hook

```
conn hook --print-settings
```

prints the `hooks` fragment that registers this binary for `SessionStart`, `UserPromptSubmit` and
`Stop`, and `conn guard` as a `PreToolUse` hook before the Jira tools that change a ticket. Paste
it into `~/.claude/settings.json` yourself; `conn` never edits that file. The hook appends one
line per event to `events.jsonl` in the state directory; the guard is described under "Who owns
what". Neither ever fails the agent that runs it.

## Who owns what

When sessions share a ticket, a rollout or a follow-up, they say which of them owns it, so news
reaches the owner instead of whoever is nearest. A session runs these itself (it knows its id from
Claude Code's environment; `--session <id>` acts for another, from a terminal):

```
conn claim ABC-123                 # this session owns the ticket; also rollout:<name>, topic:<name>
conn claim --take ABC-123          # take it over from a session that may still run (when told to)
conn release ABC-123
conn who [ABC-123]                 # the owner, or everything owned, rolling out and waited on
conn wait rollout:checkout --then "re-run the Dev checks, move ABC-123"
conn wait --until 2026-11-06T09:00 --then "read the overnight export"
conn wait ABC-124 --then "rebase on it"   # until its owner releases it; also topic:<name>
conn wait pr:example-org/infra#42 --then "apply it"   # until it is merged or closed
conn wait --for "the vendor to pick a time" --then "apply the change"
conn wait --clear
conn rollout start checkout --ships ABC-123
conn rollout finish checkout --outcome shipped        # or rolled-back, abandoned; --note "..."
```

The **Map** page draws all of this as a graph (see "The map" below). Under the drawing it lists
where the work collided: tickets and Slack threads more than one session wrote to over the last
week, or tickets written to by a session that did not own them, read from the transcripts. Each
is one line naming its writers, with each write's time, session and first words folded beneath.
A session that took part in one within the last day gets a red warning on its line. Then comes
the whole ledger: every wait (a finished one marked "wait over"), each rollout with the tickets
it ships and whom it reports to, every claim with its owner and the owner's wait, deferred close
checks, and the ledger's latest entries. Every other page follows it: inbox cards, session rows,
search results and the map's list say what each session owns and what it waits on; a session's own
page adds what it declared; the work items show each item's owner (an unowned one says so, with
the sessions that mention it folded beneath), and the map names a ticket's owner.

The hook also names each session's terminal: its title becomes its gist's headline (else its
directory's name), then ` · ` and the first block of its id, such as `Map labels · 0a1b2c3d`. The
id is what "Open terminal" finds the window by, so another `sessionTitle` hook would only fight it.
Every page calls a session by that headline too (without one, by a ticket it owns, Claude Code's
own title for it, or its first prompt). A name you give a session takes the headline's place, on
every page and in its terminal's title from its next prompt: type it in the field under the heading of the session's page (empty, it
takes the name away), or `/rename` the session in Claude Code, which the hook records at the next
prompt. The later of the two wins. The id block stays, so two sessions given one name still have
different titles.

The hook tells every session how this works when it starts (and after a compaction), with what it
owns; and at each prompt, if it waits, what on, or that the wait is over and what it said it would
do next. Nobody has to relay "the rollout landed".

A claim on something another running session owns is refused with the owner's name, and so is a
second rollout of the same thing while one runs. A rollout that ships a ticket another session
owns is told to report to that owner and leave the ticket alone. The guard refuses a Jira comment,
transition, edit or worklog on a ticket another running session owns, and tells the agent whom to
send it to.

## Serve

```
conn serve
```

listens on `127.0.0.1:7357` (`--port` changes it) and prints one line: the sign-in URL,
`http://127.0.0.1:7357/?t=<token>`. Open it once (`--open` hands it to the default browser
through `xdg-open`); the server answers with a cookie and sends the browser to the inbox. The token is generated at each launch, so a restart prints a new URL and the
old cookie stops working. One `conn serve` runs per state directory: a second one started by
mistake exits at once, naming the process id of the one already running.

### What the inbox shows

A queue of what needs you, oldest first, which you empty by doing it: one card per session that
is

- **blocked** on a question, a permission prompt or another wait only you can end; or
- whose latest turn **ended** with no later prompt typed by you, and asks your decision or your
  move (or has no gist yet, so it is shown until one says otherwise).

A card leaves when you answer the session or press **Done**, or when its gist or its session's
wait says it no longer needs you; the card you last clicked stays put, saying so, while you are
on it. The rest is
counted under the queue ("Also on the Sessions page: 1 waiting on others, 1 FYI"): finished turns
that only report or wait on others, a session whose declared wait (see "Who owns what") on a
rollout, ticket, topic or time has not come, and quota holds. A `--for` wait
and one on a pull request hide nothing: the words, or the merge, may well be your move, so the card
goes where its gist says. A declared wait that
is over puts the card back in the queue; a question
is yours whatever the session waits on; and once you prompt a waiting session, its next turn is
placed by what it says, not by the wait it declared before.

The **Sessions** page, next to the inbox, draws the same card for every live session in a fixed
order (pinned first, then by when the process started), so a session is found where it was. Each
card carries landmarks for finding your place again: a coloured shape drawn from the session id,
the directory it works in, and your latest prompt to it. Cards that appeared since the window
last lost focus are outlined, and the page keeps your scroll place across its reloads. A
session's own page opens with its card, unfolded.

Under the card, a session's own page keeps **your questions and its answers**, newest first, so
an answer can be found after the terminal scrolls past it: a line per question, which opens on
what you typed and the reply. conn finds them itself, with nothing for the session to do: once a
turn has ended, a tool-less Haiku run reads what you typed and the reply, and keeps the pair if
you asked to understand something ("why two locks?", not "carry on" or "how are we doing?"). It
reads each finished turn of the last three days once (at most a session's last fifty prompts back), while a conn page was viewed in the last
hour. An answer given only halfway through a longer turn is missed. The questions never put a
card in the inbox.

Each card opens with its **gist**: a line or two on what the session is building, fixing or
looking into, with a badge for what the card waits on (your decision, your move, waiting on
others, FYI). A tool-less Haiku run writes it once per card, about $0.002, while a conn page was
viewed in the last hour; the Sessions page shows each session's latest gist on its card.

Each card shows the assistant's text as markdown, the links in it as chips (pull requests with
their state, Jira keys, Slack threads, documents), and buttons to open the session's terminal,
mark the card done or pin the session. A path to a local `.md` file under the config's
`[files] roots` (a scratchpad brief, a plan) opens the file, rendered, in a pop-up; a path to a
local `.html` file there opens it in your default browser, through `xdg-open`.

With a `[reviews]` section, pull requests someone asked you to approve in the listed Slack
conversations, by URL (`repo#12` is not enough), are inbox cards too, marked apart from sessions
and placed after them.
The channels are read through Claude's Slack connector in a shut-in headless run (no shell or
file tools, no hooks, no transcript), about $0.003 a channel, every five minutes while a conn page
was viewed in the last hour. Each card is classified once per commit: fixed rules (CI, access
control, secrets, migrations, removed infrastructure, size) that a model cannot overrule, then a
tool-less model that may add flags; a card that needs a look says why in a highlighted box.
**Approve** approves the commit the card showed (a newer push is refused), then puts 👍 on the
message that asked. **Dismiss** takes a card out of the inbox, say when someone else will look,
until a newer message asks again; it stays out across restarts, and the Review log can restore it.
Every approval, its 👍 and every dismissal is in `reviews-journal.jsonl` in the state directory
and on the Review log page, with Retry for a 👍 that failed.

The card you clicked last (to open its terminal, say) is outlined in orange, so coming back to the
page finds it again; each browser tab remembers its own. The card of the session whose terminal
you were last in carries a blue bar down its right side: when the browser window gets the focus,
the page asks niri which terminal was focused last, so coming back from a terminal marks the
session you just left.

The header's right side shows the plan's rate-limit windows (five hours, the week, and any
model's own weekly allowance) as small meters, amber from 75% and red from 90%, each followed by
when it resets (↻3h 5m for the five hours, ↻Fri 15:00 for a week). They are read once a minute while a conn page was viewed in the last hour, with
the token Claude Code keeps in `~/.claude/.credentials.json`, through `curl` (which must be
installed). When a read fails, the last numbers stay, dimmed, with the reason as their title.

**Done** marks the card you were looking at, not the session: the button posts the moment that
card appeared. A card marked done leaves the inbox and stays on the Sessions page; the session's
next turn end or wait is a new card, back in the inbox.

The tab's icon, an orange "c", carries a blue dot while the inbox holds anything, so a pinned tab
that shows only its icon still says whether something waits.

Every page follows the model live: conn rebuilds it every two seconds, and an open page hears of
each build over a server-sent event stream (`/events`), which one tab of the browser holds and
passes on to the others, so many open tabs do not use up the browser's connections to conn.
After each build a page asks whether it changed (`/fingerprint`), and reloads as soon as what it would
show has changed and nothing you are doing would be lost (typing, an expanded card, "hold"), so a
new card, and the icon's dot, arrive within a couple of seconds, in a hidden tab too. The ages it
prints ("3 min ago") move on a slower reload, about once a minute.

An empty inbox says "Nothing needs you." only when every source was read and every session
could be classified. Otherwise it says what was not read, and a session whose state could not be
told is counted ("N sessions could not be classified") with a link to `/sessions`, which shows the
reason for each.

### Keys

The pages take a few keys, shown in a bar at the bottom by `?` (which the tab remembers):

- `j` and `k` choose the next and the previous card, as a click does; `o` raises the chosen
  card's terminal and `r` opens its reply.
- In a reply, `Escape` leaves the text box for the ↩ marks: `j` and `k` move between the lines,
  and `r` or `Enter` opens a reply under the line. `Ctrl+Enter` sends, from a text box or a
  mark, and `Escape` from a mark goes back to the cards.

A key does nothing while you type in a text box, so `o`, `j`, `k` and `r` are text there, and
nothing with `Ctrl`, `Alt` or `Meta` held is taken, apart from `Ctrl+Enter`. `Escape` leaves a
box only where that loses nothing: a reply's boxes, kept as a draft, and a box you have not
changed (a search box's first `Escape` clears it, the next one leaves it).

### From compositor keys: `conn next`, `prev`, `first`, `last`

```
conn next    # the card after the one whose terminal was focused last
conn prev    # the card before it
conn first   # the card waiting longest
conn last    # the newest card
```

each raises the terminal of a card in the inbox, skipping sessions that do not run in a terminal
(a card whose window cannot be found is not skipped: it is named, with why). `next` and `prev`
start from the terminal focused last, wherever the focus is now, and wrap round; from a terminal
with no card, they start at the first or the last card. They ask the running `conn serve`, over
the socket `serve.sock` in the state directory, and print the card's name and place ("Schema
question · 1a2b3c4d (2 of 3 in the inbox)"); with nothing to raise they say why and exit 1.
Bound to keys in niri, they walk the inbox without the browser; as on the page, `j` goes down
the inbox, towards the newer cards, so `Shift+J` goes to the bottom:

```
binds {
    Mod+J       { spawn "conn" "next"; }
    Mod+K       { spawn "conn" "prev"; }
    Mod+Shift+J { spawn "conn" "last"; }
    Mod+Shift+K { spawn "conn" "first"; }
}
```

### The map

The map page draws the active sessions as a dependency graph in three columns: the sessions, the
rollouts, then the tickets, topics and Slack threads. An edge is only something that matters:
what a session owns, the rollout it runs or waits on (green once the wait is over), the tickets a
rollout ships, a ticket it waits on, a ticket Jira says blocks another (read with `acli` for the
map's own tickets), and, in red, a ticket or thread it wrote to in the last day where another
session wrote too. A ticket two sessions merely mention is not drawn. A session's colour says what it is
doing (moving, on you, waiting on others, idle) and a ticket's where it stands (blocking,
waiting, moving, done); a ticket whose owner has ended is shaded. Click any node for a card with
its details (a session's gist, line and terminal button; a ticket's summary, owner, rollout and
writes; a rollout's state, what it ships and who waits on it). Under the drawing come the week's
collisions, the active sessions tied to nothing, and the whole ledger (see "Who owns what").

### Two tokens

The sign-in URL carries the **read** token, which becomes the cookie and admits reading pages. A
change (seen, pin, focus, refresh) also needs the **write** token, which appears only in the
rendered page and which the page's script sends as `X-Conn-Token`. It is never in a cookie or a
URL, so a request that carries only the cookie cannot change anything.

## Replay and snapshot

```
conn replay --since 2026-01-01
```

runs the same derivations over the transcripts under `~/.claude` (from that date, or all of them)
and prints hit-rate tables, so a rule is judged on real history.

```
conn snapshot --out ~/sessions.md
```

writes a markdown file of every session with a resume command, so a crash costs a few pastes. It
refuses a memory-backed location, where the file would not survive the crash.

## Development

`just check` runs the formatter check, clippy and the tests. `just install` puts the release
build at `~/.cargo/bin/conn`; a running `conn serve` keeps the old binary until restarted.

`just browser` tests the page script in Playwright, which needs Node; `just check` does not.
Each test starts a real `conn serve` over a scratch world (`tests/browser/world.mjs`): a Claude
directory and state directory of its own, and stubs for `claude`, `niri`, `gh`, `acli`,
`notify-send` and `xdg-open` first on its `PATH`, so nothing it does leaves the machine.

The tests include a leak check (`tests/no_leaks.rs`) that keeps personal and company data out
of commits. It fails when a committable file, staged or in the working tree, holds your home
path, your git email or an email address outside the reserved example domains (`example.com`,
`.test`, …). To have it look for names too, list them in `~/.config/conn/leak-denylist`, one
per line: employer, colleagues, hosts, projects, repositories, channels (without their `#`),
and `abc-` to catch the ticket keys `ABC-…`; a line starting with `#` is a comment. Without
that file the names are not checked, and the test says so.

## License

[MIT](LICENSE).
