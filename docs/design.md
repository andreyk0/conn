# conn: design

`conn` helps one developer who runs many Claude Code terminal sessions at once and loses track of
which are waiting on them, and of which session owns what they share. It is one executable with
these subcommands.

- **`conn hook`** runs as a Claude Code hook (`SessionStart`, `UserPromptSubmit`, `Stop`). It reads
  one JSON payload on stdin and appends it, with the received-at time, to an append-only JSONL
  event log, and answers a start or a prompt with the session's title (the name it was given, else
  its gist's headline, then ` · ` and the first block of its id, which "Open terminal" matches the
  window by; a `/rename` newer than the session's latest naming is recorded first, but not the
  hook's own title, which a resumed session reports back as if the user had typed it) and its place
  in the coordination ledger. It is fast and never fails the agent that runs it.
- **`conn serve`** serves a small server-rendered HTML site on 127.0.0.1. Its inbox is a queue of
  what needs the human: one card per session waiting on them, oldest first, gone once answered or
  marked done; the Sessions page draws the same card for every live session. A card opens with the session's gist and whom the card
  waits on, with the links in the card's text resolved (Jira keys, Slack permalinks, GitHub pull
  requests, document URLs) and pull-request state from the `gh` CLI. Each card offers an "open
  terminal" action (window title match under the niri compositor) or a resume command; the card
  of the session whose terminal was focused last is marked, by the same title match. Dormant
  sessions (process gone, transcript on disk) are listed with resume commands, and the open ones
  are saved, automatically and on request, to resume after a crash or a reboot. Beside the inbox:
  a map of the active sessions as a dependency graph of what they own, run, wait on and collided
  over; the user's open Jira work items with the session that owns each;
  who owns what across the sessions; pull requests someone asked the user in Slack to approve (as inbox cards, approvable in
  one click, or dismissed until asked again) and the approvals and dismissals made that way; a search over the prompts the sessions hold; and,
  where configured, the follow-ups: what is due, who should act on it and the prompt to hand
  them; and, where configured, the GCP PAM entitlements the user may request, each with the
  grant held and its time left, requested in one click for a length PAM accepts (break-glass
  ones listed apart). A click is recorded at once and sent to PAM in the background, so the row
  shows "requesting…" with its form greyed out across reloads, then the grant or why it
  failed; one Slack message asks for every grant awaiting approval.
  `--open` hands the sign-in URL to the default browser.
- **`conn replay`** runs the same derivations over the historical transcripts and prints hit-rate
  tables, so a rule is judged on real history before it is trusted live.
- **`conn snapshot`** writes a markdown file of sessions and their resume commands, so a crash costs
  a few pastes.
- **`conn claim`, `release`, `who`, `wait`, `rollout`, `defer` and `remind`** are run by the sessions
  themselves to keep the coordination ledger, and **`conn guard`** runs as a `PreToolUse` hook on
  Jira writes to hold them to it. See "The coordination ledger".

## Questions and answers

An answer to something the user asked scrolls past with everything the session does after it. A
session's page keeps the user's questions to it under its card, newest first: a line each, which
opens on what they typed and the reply.

conn finds them itself; no session takes part. When a turn has ended, what the user typed since
the turn before and the reply that ended it make an *exchange*, read from the transcript rather
than from the pending card, which is gone once the user types again. A tool-less Haiku run reads
each exchange once and gives the question a title, or says there is none: an instruction, a
decision and "how are we doing?" are not kept. A question mark would not tell them apart.

- The reply is kept as the user saw it, up to a bound. An answer given halfway through a turn and
  not repeated at its end is missed: the run reads only the reply that ended the turn.
- Every verdict is a line of `answers.jsonl`, "no question" included, so nothing is judged twice.
  Lines without `asked` are answers that sessions pinned themselves under an earlier conn; they
  are listed too, and a turn that has one is not judged. `conn answer`, which pinned them, does
  nothing and stays for the sessions that were told to run it.
- Runs happen while a page was viewed in the last hour, for turns that ended in the last three
  days, the newest first, four at a time. A run that cannot be made stops all of them for ten
  minutes; an exchange that got no verdict, or none that could be written down, waits ten minutes
  too, and twice as long after each further failure, up to four hours. Only a session's last fifty
  prompts are held, so a turn with more than fifty typed since is not judged. The latest run and
  the file each have a row on the health page.
- Questions place no card and notify no one: the inbox holds what needs the user, and an answer
  they may already have read in the terminal does not.

## The coordination ledger

Sessions that share a ticket, a rollout or a follow-up step on each other when nothing says which
of them owns it: two sessions moving one ticket in the same minute, news reaching the wrong one,
two rollouts of one repository finding each other through git. None of this can be read out of
the transcripts reliably (whether a session waits on a rollout, and what it means to do after, is
prose), so the sessions declare it, in `ledger.jsonl`:

- **Claims.** `conn claim <subject>` makes the session the owner of a ticket (`ABC-123`), a
  rollout (`rollout:<name>`) or a named piece of follow-up (`topic:<name>`). A subject has one
  owner. Claiming one that a session which may still be running owns is refused, naming the
  owner, unless `--take`; one whose owner has ended passes over and records from whom.
- **Waits.** `conn wait` says what an idle session is idle for: the next finish of a rollout, a
  ticket or topic until it is released (its owner's part is done), a pull request, a time, or
  something said in words, and, always, what it does next. One wait per session; a new one replaces it. A wait on a
  ticket draws the chain on the map: the waiting session, the ticket, its owner. A release is a
  rollout, even one only the user can run, so a session waits on `rollout:<name>`; a `--for` wait
  whose words name a rollout the ledger knows ("ship CHECKOUT to Prod" names `checkout`) is kept, and the
  answer gives the `conn wait rollout:<name>` to run instead. A wait on a ticket, or a time or
  words wait about one (`--ticket ABC-123`), is also over once Jira resolves the ticket (Done,
  Won't Do, any resolution), whoever closes it: `conn serve` reads the resolution of each ticket
  a standing wait names and saves the closed ones, so the hook tells the waiting session too.
  A wait on a pull request (`pr:<owner>/<repo>#<n>`) is over once GitHub has it merged or closed
  without merging, and says which. `conn serve` keeps the pull requests waits name fresh, ahead
  of the ones on screen and within the same bound, until they are merged: a closed one can be opened again, and its wait then
  stands again. For the same reason a close ends only the waits begun before conn read it. One GitHub has no record of ends no wait. Follow-ups then offers the prompt to go
  on, as for every wait that is over; conn itself never writes to a session.
- **What a card waits on.** While a session's wait lasts, its finished turn sits below the cards
  that need the user now, and the card's badge says the wait instead of the gist's reading of the
  card, since the session declared it: "Waits on release: checkout" for a release nobody runs (often
  the user's to start), "Release running: checkout" once someone runs it, and "Waiting on:
  <what>" for a ticket, topic or time. A `--for` wait and one on a pull request place nothing: conn cannot
  see whose move the words describe, or whether the merge is the user's to make, so the turn is
  placed by its gist as if no wait were declared, with the wait as the badge's tooltip. The map colours a waiting
  session the same way (below). A wait
  speaks for the session's cards only until the user next prompts it: the turn a later prompt
  starts is placed by what it says, like any other, so a wait the session forgot to clear never
  hides a later decision. The wait itself stays listed until it is cleared or over.
- **Rollouts.** `conn rollout start <name> --ships ABC-1` and `conn rollout finish <name>
  --outcome …`. A second start while a run is under way in a session that may still be running
  is refused. A wait on a rollout is over at its first finish after the wait began. A rollout
  that ships a ticket another session owns is told to report to that owner and leave the ticket
  to it: release sessions roll out; the session that owns a ticket moves it.
- **Deferrals.** `conn defer ABC-1 --until <time> --check "<what to check then>"` says a
  shipped ticket's exit criteria cannot be checked before that time: a week of clean metrics, a
  month-end run. One per ticket; a new one replaces it, and one for a time already past is
  refused, since the check is due. Written by the session that ships the ticket or by a close
  check that finds it is too soon, so a ticket costs at most one early check.
- **Reminders.** `conn remind --at <time> --check "<what to check then>"` asks to be reminded
  of something at a time, and prints the reminder's short id (`r3`). It is independent of the
  session's wait and of where its card sits: the inbox, the waits and the pending rule never
  read it. A session holds any number, a new one replaces none, and one for a time already past
  is refused, since the check is due. `conn remind --done <id>`, from any session, ends one.
  Until its time a reminder is listed on the Follow-ups page, soonest first; from then it is a
  due row for the session that set it (a new session in its directory when that one is gone),
  whose prompt says what to check and ends with the `--done` command. The human can answer it on
  the page as well: **Done** ends it (one still to come too), and **Snooze** puts it off by an
  hour, a day or a week from the click. Either is a ledger line under the session that set the
  reminder, marked as the human's.
- **The guard.** `conn guard`, registered before the Jira tools that comment on, transition, edit
  or log work on a ticket, refuses the call when another session that may still be running owns
  the ticket, and tells the agent who it is. It lets through anything it cannot read or decide:
  it stops a known collision and must never be the reason a session cannot work.

- **Reminders.** `conn hook` prints, for `SessionStart`, how the ledger is used and what the
  session owns, and for `SessionStart` and `UserPromptSubmit`, the session's wait: still on, or
  over with what it said it would do next. Claude Code adds that text to the session's context,
  which is how a waiting session learns its rollout landed without anyone relaying it. `Stop`
  gets nothing.

- **The nudge.** A prompt also gets one paragraph when the session's last reply promised
  something for later and the session registered nothing for it: `conn remind` for a check
  at a later time, `conn wait rollout:<name>` for a next step that waits on a release. The
  gist's `later` says which (see *A card's gist*); the hook only reads the stored gist, so
  it costs no model call. It nudges when the gist is `Written` and classified `check` or
  `release`, and was written for a turn end's card (a question or a permission card is read
  from other text, so its gist keeps no `later`); its `covers` is the final reply of the
  session's latest turn before this prompt: after the turn's last stop but one (or its
  prompt) and at or before its Stop, which the hook finds in the tail of the event log (the
  newest 8 MiB, the one place a turn's start and end are both recorded); the session wrote no
  act of the matching kind between that turn's prompt and its end (check: `remind`, `defer`
  or any `wait`; release: a rollout `wait` or `rollout start`); it has no standing wait,
  which the hook already speaks about; and, for a check, it holds no reminder or deferral
  whose time has not come. That last rule keeps a reply restating a registered check from
  being nudged again, at a price: while one is pending, a genuinely new promise of the same
  session is not nudged either, since the gist cannot tell the two apart. A gist stored
  before `later` existed is unclassified and never nudges; a gist of an earlier turn never
  nudges; and only the first prompt after a turn end can, since a later prompt has a later
  turn in front of it. Anything the hook cannot read (the gists, the ledger, the log) means
  no nudge, and never a failed prompt.

- **Collisions.** What sessions declare is compared with what their transcripts say they did.
  Each successful Jira comment, transition, edit or worklog, and each Slack post, is read from
  the transcript's tool calls (a refused or failed call is not a write). Over the last week, a
  ticket or Slack thread that two sessions or more wrote to, or a ticket written to by a session
  that did not own it at the time, is a collision: the map lists each under its drawing, with its writes,
  and a session's line warns of one it took part in within the last day. Posts to a channel
  outside a thread are left out.
- **On the pages.** Wherever a session is shown (a card on the inbox or the Sessions page, a
  session row on the dormant page, a search result, the map's list), a highlighted line says what
  it owns and what it waits on; the session's own page adds what it declared, newest first. Wherever a ticket is
  shown (the work items, the map's anchors and their tips), its owner is named. The map page
  holds the whole ledger: the graph first, since it is what is looked at, then the collisions,
  then every wait, rollout, claim and deferred close check, and the latest entries.

"May still be running" is the registry's verdict: a process that cannot be checked counts as
running, so nothing is taken from a session that may be working. The commands that write take an
exclusive `flock` on the ledger from their read to their append, so two sessions claiming one
ticket at once are decided in turn.

## The pending rule

A session is pending when its latest turn end has no later human-typed prompt in that session,
whoever started the turn. The turn end is the later of the event log's last `Stop` and the
transcript's last assistant turn end; the prompt is the later of the event log's and the
transcript's last human-typed prompt. A turn end at the prompt's own instant is not after it.

A turn started by a scheduled wake-up, a peer session or a coordinator is still waiting on the
human once it ends, so the trigger never filters a card out; nor does it order one.

## The inbox and the Sessions page

The inbox is a queue of work for the human, emptied by doing it. A card is in it while it is
**on the human** and not marked done:

- **On the human**: a question the session asked, open or ending its turn, or a wait only the
  human ends (a permission prompt, a sandbox request, an open dialog), whatever wait the session
  declared; a finished turn whose declared wait is over; or a finished turn with no wait whose
  gist asks a **decision** or a **move**, or has no gist yet: an unread card fails open.
- **Elsewhere**, counted under the inbox by why ("Also on the Sessions page: 1 waiting on others,
  1 FYI."): a wait on the human's release of a rollout not yet started, a wait on others or a
  card whose gist says so, a card that only reports (**FYI**), and a quota hold, which nothing
  the human does ends and which raises no notification.

Cards are oldest first, by when each began waiting, and nothing else moves them: a card does not
jump because another arrived, and it leaves only because it was answered, the human pressed
**Done**, or what places it changed (its gist arrived, its session's wait began or ended). A
card that leaves on its own while it is the one the human last clicked in the inbox stays where
it was, saying it no longer needs them, until the page loads with another card clicked; any
other such card simply goes, and the page keeps the reader's place around it. Done holds until the session waits anew (a later turn end or a new wait), which brings the card
back.

The Sessions page, next to the inbox, draws the same card for every live session, waiting or
not, in a fixed order: pinned sessions first, the earliest pin first, then by when the process
started. A session's card does not move as its state changes; its badge says the state. A count
of what the sessions are doing heads the list ("2 blocked · 1 idle · 3 running"). A session's own
page opens with its card, its text whole rather than folded, followed by what it owns, its
declarations and the turn ends before the one on the card.

Cues that let the human pick the work back up after looking away, and that never move what they
mark:

- **A mark per session**: a coloured shape (8 colours, 6 shapes) drawn from the session id, the
  same on every card, so a session is recognised before its name is read. Two sessions can share
  a mark; it is a landmark, not an identifier.
- **Where it works and what you last said**: the working directory, and the human's latest
  prompt to the session with its age ("You, 12 min ago: …").
- **Since you looked away**: when the window loses focus or the tab is hidden (never when the page
  reloads itself), the page notes the time and the cards on it; until the next time, a card not
  among them is outlined, and a line counts the cards that came and went. A card marked done
  does not count as gone, nor, where it stays on the page, as new.
- **No movement the human did not cause**: the page reloads in place, keeping the scroll
  position anchored to the card at the top of the window; a page read from its top stays at its
  top, so a card arriving above is seen.
- **Reload on change, not on a timer**: the poller announces each model build on a server-sent
  event stream (`GET /events`) that says only the build time. One tab per browser holds it (a
  Web Lock) and passes each build to the others (a `BroadcastChannel`): a browser keeps at most
  six HTTP/1.1 connections to a host, and a stream per tab would starve the tabs' own requests.
  A holder whose stream is refused (conn restarted with new tokens) lets the lock go and queues
  for it again; the tabs take turns, and the first try after the browser is signed in to the
  new launch holds.
  On each build a page asks `GET /fingerprint?page=<the page's path>` for the build time and a
  fingerprint of the page rendered with every clock held to one instant, and asks once on load
  for a build it may have missed. The page carries its own fingerprint and reloads when the
  answer differs, so a build that changed only times does not reload it. What depends on the
  clock alone (ages, a deferred check falling due) moves on a reload about once a minute. Asking
  for a fingerprint counts as viewing the page, as a reload does: viewed means open in a tab,
  looked at or not.
- **An empty inbox says so**: "Nothing needs you.", under the same calm rule as every page.

## What a session is doing

[`classify`](../src/pending/mod.rs) is the one function that turns the evidence about a session
into an activity and, for some, a card. The first line that applies decides. A session whose
liveness cannot be told is `Unknown` before any line is read.

1. Live, with an unanswered `AskUserQuestion`: **Blocked** on input, card with the question.
2. Live, and the supervisor's listing says the process is waiting: **Blocked** on what it reports,
   card naming the wait.
3. Live, and the latest turn end is after the last human prompt: **Watching** when a task listed by
   the `Stop` hook is still running or the listing says the process is busy, else **Idle**; card
   with the turn's text. When the listing could not be read but the process is alive, this line
   still applies and the activity says the listing was unavailable.
4. Live otherwise: **Running**, no card.
5. Not live: **Dormant**, no card, resumed with `claude --resume`. When the supervisor still
   lists it as a background session, its state is said beside it ("background session is
   done"); whether it is listed, or the listing could be read, changes nothing else. When a
   complete walk of the projects directory found no transcript for it, it is **Gone** instead:
   it is listed with the dormant sessions, says there is nothing to resume (and, for a
   background session, that `claude rm` removes its record), and offers no resume command. A
   transcript not found while the walk is incomplete leaves it Unknown.
6. Anything else is **Unknown** with its reason: the listing failed for a live process, the
   process table could not be read, the sources disagree, a transcript tail could not be
   followed, a state this code does not know. An Unknown session has no card and is counted
   wherever the page speaks of calm.

Every session row and card has a pushpin in its top right corner that pins and unpins the
session: grey while it is not, yellow while it is. Pinned sessions head the session lists in pin order,
and the Dormant page lists its pinned sessions under their own heading, all of them, so a session
pinned and closed on Friday is first on that page on Monday, with its resume command. The map
draws pinned dormant sessions beside the live ones, marked pinned, however long ago they ran.

Every page calls a session by one name: the one it was given, else its latest gist's headline,
else the summary of a ticket it owns, else the title Claude Code gave it, else its first prompt,
else its id. So do the saves and the snapshot. The search looks in the first two and Claude Code's.

The Dormant page draws the newest fifty sessions besides the pinned. Its filter looks through all
of them: the page asks the server for the list with what was typed (`/dormant?filter=…`) once
the typing pauses, and swaps the list in place.

A card's two or more merged pull requests are folded into their count, after the links that may
still need something.

## A card's gist

Each card opens with a line or two saying what its session is building, fixing or looking into,
and what the card waits for: **your decision**, **your move**, **waiting on others**, or **FYI**
(it only reports). Where the card itself says, a rule decides the wait: a question is a decision,
a permission prompt or another harness wait is a move, a quota hold asks nothing. For a finished
turn the model's reading is used, and only for the card it was written for. The Sessions page
shows each session's latest gist on its card, and its filter finds a session by it.

A tool-less Haiku run (`claude -p --tools "" --strict-mcp-config`, no hooks, no transcript)
writes the gist once per card, from the session's latest eight prompts, the card's text and the
session's previous gist. It is told to keep the previous gist word for word while it still fits,
so the line follows the work as it moves and does not churn while it stays. Runs happen only
while a page was viewed in the last hour, two at a time; a failed run is tried again after ten
minutes, and the card shows the failure beside the earlier gist, if any. The gist is redacted,
escaped and cut to 200 characters; the run has no tools, so the text it reads can only change
what it writes.

The run also classifies **what the reply leaves for later**, `later`: `check` (something will
be checked or done at a later time or after a scheduled event), `release` (the next step waits
on a release, rollout or deploy someone else runs, the user included) or `none` (anything else,
in particular a next step that is the user's own answer, review, merge, apply or approval,
whose prompt brings the session back). Only a turn end's reply is classified, and the run
reads that reply's start and end, where a promise for later usually sits, when it is too long
to read whole. An answer without `later` keeps its gist, unclassified; one with another value
is refused like any other malformed answer. A gist stored before it was asked carries no
`later` either and is not rewritten as `none`; the hook's nudge reads it (see *Reminders*).

## Replying from a card

A finished turn's text can be answered line by line without leaving the page. Composing is a
mode the human switches the card into with its **Reply** button; until then a click on the text
does nothing but what it would anywhere. In the mode the card's text opens in full and every
block of it (a paragraph, a list item, a heading, a code block, a table row) shows a ↩ that
opens a reply under that block. The message quotes each answered block on one line (an ordered
item led by its number, cut at 160 characters), in the text's order, with the reply under it;
a reply left empty says "This one.", which picks that line; the general text comes last.

**Copy & open terminal** copies the message and raises the session's terminal, as "Open
terminal" does; the human pastes it and presses Enter. A session with no terminal to raise
gets **Copy reply**, to paste after resuming it. The server takes no part: nothing is sent to
a session, so who can make a session act is unchanged.

Only the turn the session waits on takes a reply (its pending card's turn; on the session's
own page, that one turn end and no older one), and an open question's card: there each option
is a block quoted by its label, and a ↩ left empty picks it. Picks with nothing written copy
nothing: the terminal is raised and the hint names the options to choose in its dialog, since a
paste there becomes the question's typed answer. With anything written, the message is copied
and pasted as that typed answer. A harness prompt (a permission, a sandbox request) is answered
in the terminal. The draft is kept in the tab's session storage under the session and the
instant its turn ended or its question was asked, so a reload brings it back and the next one
starts clean; the page does not reload while a card is in the mode.

The mode works from the keyboard too, as two levels the focus itself marks, so no hidden state
can disagree with what the page shows. On the cards, `j`/`k` choose one (the same choice a click
makes) and `r` switches it into the mode; `Escape` in a reply's text box moves the focus to the
↩ of the line it answers (from the general box, the first), and on the ↩ marks `j`/`k` move the focus between lines, `r` or `Enter` opens a reply there,
and `Escape` returns to the cards. No key acts while the focus is in a text entry, and none with
`Ctrl`, `Alt` or `Meta` held, except `Ctrl+Enter`, which sends. Outside a reply, `Escape`
leaves only a box whose text is as the page drew it: a focused box holds the page against its
reloads, so leaving one typed in would lose the text at the next.

## Follow-ups

With a `[followups]` section, the Follow-ups page lists what is due and who is best placed to
act on it. Each thing due is found by a rule over what conn already reads, never a model's reading, most
pressing first:

1. **Someone asked**: a listed work item has comments by others after the user's latest, whatever
   they marked seen (seeing a question is not answering it).
2. **A wait is over** and its session is not at work: idle, dormant, or gone.
3. **A release is pending**: sessions wait on the next finish of a rollout nobody runs.
4. **An owner is gone**: a topic, or a listed work item, claimed by a session with no process and
   no transcript. A dormant owner is not due by itself: it can be resumed when something
   happens. An item waiting for its close check is not listed for it: the check takes it over.
5. **Close checks**: one sweep over the listed work items in a status the config's
   `close_statuses` names that are ready for their check. One is not ready while a running
   rollout says it ships it (still going out), while a session that may be running owns it (it
   holds the context and closes it itself; the guard would refuse the sweep's writes), or while
   its deferral's time has not come. A dormant or gone owner does not hold it: its claim passes
   to the sweep. One session checks each item in turn, closes what holds, records `conn defer`
   for what can only be checked later, and leaves an item another running session owns to that
   session; an item whose deferral is over comes with what was to be checked. One session per
   sweep, not per item, because each check is short and a session's start is not. The items not
   ready are listed under "Not yet" with why, outside the count.

A ticket's other reasons are listed with it. Everything due of one session, running or gone, is
one entry: each thing is listed with its reason, and one prompt, numbered in the same order, hands
them all over, because a session takes them in one message. An entry stands where its most
pressing thing would. Close checks and tickets nobody owned belong to no session and are never
joined. Each entry names who acts and hands them the prompt the one way that reaches them: the
owning session's terminal (copied, the terminal raised), the owning session's resume command with
the prompt, or a new session's command, told to `conn claim` the ticket first. The new session
starts in the gone owner's directory or, when that is unknown, in that of a session that named the
ticket. A pending release has no prompt: a person starts it. The nav counts the entries. Like the
reply composer, the page starts nothing.

## The work map

The map page draws the active sessions as a dependency graph. Two sessions mentioning one ticket
say little about who depends on whom, so mentions are not edges; an edge is only what bears on
who does what next:

- **owns**: a session's claims in the coordination ledger;
- **runs** and **waits on**: a session's rollout, and a session's wait on one (green once over);
- **ships**: a running rollout to each ticket it said it ships;
- **collided**: a session to a ticket or Slack thread it wrote to within the last day where
  another session wrote too, or while another owned it (see "The coordination ledger");
- **blocks**: a ticket to one its Jira links say it blocks ("Blocks", "Depends On"), while
  neither is done, and one end is on the map. Read for the map's own tickets (claimed, shipped,
  collided) and for the work items with a blocking link, one ticket at a time with
  `acli jira workitem view`, since the search refuses the links field; a ticket it
  blocks is marked blocked, and the blocker sits beside it, so a chain reads across: a session,
  the ticket it owns or waits on, the ticket blocking that, and that ticket's owner.

Three columns, the sessions, the rollouts, then the tickets, topics and threads; the sessions keep
the inbox's order, grouped so that sessions sharing a thing sit together, and each thing sits at
the mean row of what points at it, so most edges run straight across. A session's colour is its
**motion**: blocked on the user (a question or a prompt, a card asking a decision or a move, a
background run stopped or failed), waiting on the user's release (its wait is on a rollout
nobody runs), waiting on others (its card or its wait says so), moving, idle. A ticket's
is its **progress**, read as before from what the sessions link: a pull request's checks and
reviews, a work item's status name. A thing whose owner has ended is shaded: nobody is on it. A
rollout sessions wait on that nobody runs is a **pending release**, drawn with how many wait in
the release colour its waiting sessions share: the work held until someone releases it, the
user's move but not an urgent one. Its card, its row in the ledger beneath the drawing and the
Follow-ups page say the same, and a rollout only waited on, never started, is listed too.

The page is server-rendered SVG with no script. Each node links to its detail card, which the
style sheet shows while the URL's fragment names it: a session's gist, ledger line and terminal
button; a ticket's summary and status, owner, the rollout shipping it and its writes; a
rollout's state, what it ships and who waits on it. Active sessions tied to nothing are listed
under the drawing.

## Work items

With a `[jira]` section (a host and the project prefixes), the work items page lists the user's
open Jira work items, read with `acli jira workitem search`, by status section (In Progress, To
Do, then by name), each with the session that owns it in the coordination ledger; an item no
session owns says so, with the sessions whose text names its key folded beneath. The list is kept in
`jira-work-items.json`, so a restart shows the last good list at once; it is read again when it is
ten minutes old or the user asks, and a failed read is shown beside the list it did not replace.
Without the section there is no Jira and no page.

An epic (a type at Jira's hierarchy level 1 or above, whatever its name) is tinted and tagged,
with how many of its children are done out of all (`2/5` and a bar), where the map's tip shows
it too; its children are read with `acli jira workitem search --jql "parent = <epic>"`, since
the search refuses the `parent` field. Within a status section an epic's items sit under it like
files under a directory, one level deep; items of an epic in another status, or not assigned to
the user, sit under a line naming that epic. Each item's epic comes from the per-item view the
comments are read with (`--fields key,comment,parent`), so it costs no call of its own and
follows the same changed-item asks; an item not viewed yet sits at the top. An item that waits on an open ticket by a "Blocks" or
"Depends On" link recedes to the end of its section and names the tickets it waits for: one
search finds the user's open items with such a link, and each one's links are read as the map's
are, so a link to a done ticket does not count. An item whose links are not read yet reads as
ready; the health page says how the reads stand.

A listed item wears a badge counting the comments the user has not seen, wherever a page shows
its key (the work items table, link chips, "owns" lines, the map and its ledger). A comment
is unseen when someone else wrote it after the later of the user's own latest comment on the
item, since replying means they read the thread, and the item's "seen" mark. Marking a card done
marks the unseen comments the card showed on the tickets its session owns, up to the newest
one's time as the page showed it, so a comment that arrived since stays unseen. An item no
session owns is cleared only by a reply. A thread Jira returns only part of shows "?", since its
latest comments are not known.

The search refuses the comment field, so comments are read one item at a time with `acli jira
workitem view`. Every two minutes the reader asks the search which listed items changed (JQL
filters on `updated` though the search will not return it), looking two minutes further back
than its last ask, and reads those and any never read, at most twenty a minute. The first pass
reads every listed item once. The reads are kept in `jira-comments.json`, with the commenters
recorded only as the user or not, so a restart does not read them all again. The user's account
id is the assignee of the items a `currentUser()` query returns.

## Saved sessions

A crash or a forced reboot ends every session at once; the Sessions page keeps what was open so
each can be resumed after. A save holds each session's title, gist, directory, last activity and
resume command, the command made while the session ran, since only a live process tells the
launch flags it repeats.

- **The automatic save**, one slot, follows the open sessions. A session that starts running
  joins at once: no crash starts one. One that stops leaves only after a minute, and only while
  `systemctl is-system-running` answers `running` or `degraded`: a shutdown stops the sessions,
  then conn, within that minute, and systemd answers `stopping` meanwhile, so the save keeps
  what the reboot took. A crash writes nothing new. A session that cannot be classified neither
  joins nor leaves, and nothing changes until a read of the listing, the registry and every
  transcript is complete, since a partial read makes running sessions look stopped.
- **On a new boot** (`/proc/sys/kernel/random/boot_id` differs from the save's, or either cannot
  be read), the old automatic save is kept as a "before reboot" save and the automatic save
  starts over from what runs.
- **Kept saves**: "Save now" keeps the running sessions; at most ten, newest first, an eleventh
  pushes out the oldest; each has a delete.

A save's page lists its sessions with the command that resumes each, marking the ones running
again. Saves live in `saves/` under the state directory: `auto.json` and one `<millis>.json` per
kept save; a file that cannot be read is listed and left alone.

Ending a session with `/exit` is not told apart from closing its terminal: either leaves after
the minute. Claude Code's `SessionEnd` hook says `prompt_input_exit` for the first, and would
let it leave at once; it is not read.

## Review requests

With a `[reviews]` section naming Slack channels, pull requests linked by URL in those channels'
messages of the last two days, thread replies among them, that still wait on the user (open, written
by someone else, not yet approved by the user at their current commit) are inbox cards, after the
sessions' cards. A `repo#12` or `owner/repo#12` is not a request: people write it to mention, and
the owner of the first is a guess. Review requests are immediate: an older one has been answered,
given to someone else or asked again, and the new ask is a new message. A channel is read through
the claude.ai Slack connector in a headless `claude -p` run that may call only the read tool, with
the sending tools denied; what the tool returned is read from the run's event stream, never from the
model's reply, and a run that did not call the tool is a failure, never an empty channel. A channel
is read 25 messages a page, at most four pages, because Claude Code replaces a tool result over its
size cap with a note about it; an answer that is not a message list, that note included, is a
problem the page names, never an empty channel. Each pull request is then read with `gh`. The queue
is read every five minutes while a page was viewed in the last hour; at most forty pull requests per
read.

Each request is classified once per commit. Rules over its files and diff flag what always
deserves a look (CI workflows, CODEOWNERS, access control, secrets, migrations, removed
infrastructure, destroyable data, grants to anyone, more than 400 changed lines); then a tool-less
Haiku run reads the diff and may add flags. A rule's flag stands whatever the model says, and a
model that could not answer leaves the request unclassified, never routine.

**Approve** approves the commit the card showed and nothing newer: the request is read again, and
a new commit, or a pull request that no longer waits, refuses the click. The approval is
`gh pr review --approve` as the user, recorded in the append-only `reviews-journal.jsonl` before
the outcome is shown; then a 👍 is added to the Slack message that asked, in the background, and
that outcome is journalled too.

**Dismiss** leaves a request waiting but takes its card out of the inbox. What is dismissed is the
ask, the pull request and the message that asked: a newer message asking for the same pull request
is a new ask and brings the card back, a new commit does not. The dismissal is journalled before
the card goes, so a refused write changes nothing, and the journal is read back at start-up; a
dismissal is forgotten once its message is past the two-day lookback of the queue last read, since
that message no longer asks. The inbox says how many cards are dismissed. The review log, at
`/approvals`, lists the journal: each approval with Retry for a 👍 that failed, each dismissal with
Restore while it stands.

## Sources and precedence

Three sources describe a session's process, each possibly absent; the transcript, Claude Code's own
file and read-only, is always present for a known session.

- **The registry and `/proc`**: an entry written by a process, checked against the process table.
  It is the direct observation of liveness and wins when it has an opinion: alive or gone, whatever
  the listing says.
- **The supervisor's listing** (`claude agents --json --all`): what the process is doing (waiting,
  busy) and background sessions. When it says there is a process and the registry has no entry, the
  session is live. When neither source can be read, liveness is unknown. A failed attempt is
  covered by the last good listing for a minute, and the health line still reports the failure.
- **The hook event log**: sees a turn end or a prompt the moment it happens; the transcript sees it
  a moment later. The builder takes the later of the two for the prompt and for the turn end.

## Health and "never calm"

Every source is read, failed or not yet read; the model carries each state with its time, and a
failure is never only logged. The model's health holds the listing, the registry, the event log and
its lines without a usable event, transcript discovery, the count of transcripts found, passed over,
unreadable and with lines that yielded no record, the scan progress, the transcripts whose tail
could not be followed on the latest poll, the pull-request readings (fresh, not found, stale,
failed, not asked yet), `seen.json`, links that could not be written as a URL, listed sessions without an id, the
desktop notification, the Jira work items and the review queue where they are configured, the gist
runs, the plan usage read, the coordination ledger, the questions and answers and the session names (each
with its unreadable lines), and the number of sessions that are `Unknown`.
The work items, the review queue, the gists, the ledger and the plan usage are not what the inbox's calm depends
on, so the header's health line does not list them; the health page does. The usage gauges in
the header keep the last numbers read when a later read fails, dimmed, with the failure as their
title.

**Calm is never shown by default.** An empty inbox says "Nothing needs you." only when no
source failed or was never read, the transcript scan is complete, no transcript tail is at fault,
no gh reading failed outright, the notification daemon works, and no session is `Unknown`.
GitHub answering that a pull request does not exist (or is not visible to the account) is an
answer, not a failure: the chip says "not found" and the header stays calm, since a placeholder
link in a session's text would otherwise hold it for as long as the session is listed.
Otherwise the page lists exactly what is missing. The header's health line and the inbox's empty
state name the unclassified sessions ("N sessions could not be classified") and link to the
sessions page, where each shows its reason; the health page has a row for every field.

## Text from outside

Transcript text, titles, questions, error text from `gh` and every other string that comes from
outside is untrusted in two ways, and each has a witness.

- **`Redacted`** is text in which no credential of a known shape is left (access keys, API and
  GitHub tokens, bearer credentials, JWTs, private keys, environment assignments whose name says
  secret). Its one constructor applies the patterns. Assistant text is redacted where it is read from
  the transcript or the hook, so nothing downstream holds the unmasked text; the few strings the
  model still holds plain are redacted once at the view boundary, and every view helper takes
  `Redacted`. Redaction is best effort and the page's footer says so.
- **`SafeUrl`** is an `https://` URL with a non-empty authority, no userinfo and no whitespace,
  control or backslash characters. It is the only way a URL becomes an `href`. A link whose
  destination is refused is shown as its text, and the number refused is carried to the health line.

Assistant text is markdown. The renderer folds a markdown parser's event stream into `maud` markup
directly: headings (cut off at the fourth level, below the card's own title), paragraphs, emphasis,
code, lists, task lists, block quotes, tables, rules and breaks. Raw HTML in the text is shown as
text, an image is its alt text, and no string of HTML is ever written, so `maud`'s unescaped
writers are banned. Text runs are redacted again after the parser decodes entities and escapes,
and pass through the link extractor, so Jira keys, Slack permalinks and pull-request references
in prose become anchors. A list continuing a key (`ABC-123, 134 and 345`, `ABC-581/694`) links
each bare number under the key's prefix, when it has as many digits as the key's own and is not
part of a date, count or version; a bare `#123` is always a pull request.

An absolute path to a `.md` file under the configured `[files] roots`, in prose or as a whole code
span (the way agents write a scratchpad brief), opens the file in a pop-up, with a button to open
it in a window of its own. It is not a link in the model's sense: no chip. The server reads such
a file only at `/file?path=`, behind the read cookie, and only when the path
as written lies under a root (checked before the file system is asked anything) and the path its
symbolic links resolve to is still a `.md` file under a resolved root, a regular file, UTF-8 and at
most 2 MiB. Its text is redacted and drawn by the same markdown renderer.

A path to an `.html` (or `.htm`) file under the roots, written the same ways, is drawn as a button
that looks like a link. A page cannot link to a `file://` URL (the browser refuses to leave `http`
for it), and serving the file would put HTML that maud never escaped on the site's origin, so the
server never reads it: the click POSTs `/open-file` with the path (the write token, as any
change), the server makes the same checks as for a `.md` file (under a root as written and as
resolved, still `.html`, a regular file), and launches the desktop's opener (`xdg-open`) on the
resolved path, which opens it in the default browser as a `file://` page with its relative
images and styles. The file page of a `.md` file carries no write token, so such a button works
in the file's pop-up but not on its page of its own.

## Access

The server binds 127.0.0.1 only. Two tokens are generated at each launch, each of its own type, so
one cannot be offered where the other is required.

- The **read** token is printed in the sign-in URL and becomes the cookie `conn-<port>`
  (`HttpOnly; SameSite=Strict`). It admits reads. A browser keeps one cookie per host whatever
  the port, so the port in the name keeps a second server, on another port, from signing the
  browser out of the first.
- The **write** token is rendered into each page's `data-write-token` attribute and sent by the page's
  script as `X-Conn-Token`. It is in no cookie and no URL.

Admission is one function that decides in this order and says why it refused: `Host` is a loopback
name with the server's port (400); the cookie is the read token (401); a change also carries the
server's own `Origin` (403) and the write token in the header (403). The read token in the header
of a change is refused. Comparisons take the same time wherever the texts differ. Every response
forbids caching, framing and sniffing, and its content security policy allows the page its own
style sheet and scripts and its own origin and nothing else. A change is a form post whose fields are parsed into a
typed action at the boundary; a field that fails names itself in the 400.

`conn next`, `prev`, `first` and `last` reach the server another way: the Unix socket
`serve.sock` in the state directory, one JSON line each way. It takes no token, because the
directory is the user's alone (`0700`) and the socket says so too (`0600`): who can reach it can
already read every file the server keeps. It admits one kind of request, which raises an inbox
card's terminal (the next, the previous, the first or the last), as an "Open terminal" click
does. The server replaces a socket file left by a dead server at start (it holds the
directory's lock, so none other is alive) and removes its own when it stops on Ctrl-C; one a
killed server leaves answers nobody, which the commands report as no server, until the next
start replaces it.

## What it does to the world

The site reads and shows. It never sends input to, resumes or kills a session. It acts on the
world in one way only, on the human's click: approving a review request, which approves the pull
request on GitHub and adds a 👍 to the Slack message that asked (Retry adds a 👍 that failed).

- **Files it writes.** The event log (`events.jsonl`, append-only, by the hook); `seen.json` (only
  from the human's explicit actions; rewritten whole and never replaced when it could not be read, which is shown as an
  error on the page); `answers.jsonl`, append-only, the user's questions with their answers; `names.jsonl`,
  append-only, the names the human gives sessions (Rename on a session's page, and a `/rename` the
  hook records), where the latest line per session decides and a `null` name takes it away;
  `reviews-journal.jsonl`, the approvals and dismissals, append-only;
  `jira-work-items.json`, `jira-comments.json` and `gists.json`, derived caches replaced when they cannot
  be read; `ticket-resolutions.json` and `pull-request-ends.json`, which of the tickets and pull
  requests waits name have ended, rewritten whole; `ledger.jsonl`, append-only, by the sessions' own ledger commands and by the
  human's Done and Snooze on a reminder; `serve.lock`, which
  holds the serving process's id; `serve.sock`, the control socket, while it serves; `saves/`, the saved sets of sessions (the automatic one
  rewritten as sessions start and stop, kept ones only from the human's clicks and on a new
  boot); the snapshot file named by `--out`.
  The state directory is created private. The map's node positions are kept in the browser's
  local storage, and the inbox card last clicked, each page's card order as it stood then,
  reply drafts, the scroll place, which questions on a session's page were opened, whether the keys bar is shown and when the tab last lost focus
  in the tab's session storage, not by the server.
  Transcripts and the registry are Claude Code's and are only read.
- **Processes it runs.**
  - `claude agents --json --all` for the listing, every ten seconds.
  - `systemctl is-system-running`, only while a session that stopped a minute ago waits to
    leave the automatic save.
  - `gh pr view` for pull-request states, two at a time and only those that are due: at most
    128 kept fresh, those that waits name first, then the pending cards', half of what the cache remembers so a wanted
    one is never pushed out to make room; any past that are counted on the health page and
    read only when the human asks (↻).
  - `acli jira workitem search` for the work items, when the list is ten minutes old or the human
    asks; while a page was viewed in the last hour, one at a time and at most every ten minutes
    each, `acli jira workitem search` for the work items with a blocking link,
    `acli jira workitem view` for the links of those and of each map ticket, and
    `acli jira workitem search` for each open epic's children; and, while a page was viewed in
    the last hour, `acli jira workitem search` every two minutes for the listed items that
    changed and `acli jira workitem view` for their comments, at most twenty a minute.
  - For the review queue, every five minutes while a page was viewed in the last hour:
    `claude -p` with the Slack connector's read tool alone, once per channel; `gh api user`,
    `gh pr view` and `gh pr diff` per pull request; `claude -p` on Haiku with no tools, once per
    commit, to classify it.
  - On an approval click: `gh pr review --approve`, then `claude -p` with the connector's
    reaction tool alone; on a Retry click, the reaction run again.
  - `claude -p` on Haiku with no tools: once per card, for its gist, and once per finished turn
    the user typed for, to find their questions.
  - `curl` to Anthropic's OAuth usage endpoint for the plan's rate-limit windows, once a minute
    while a page was viewed in the last hour. A refusal as too frequent (HTTP 429) backs off:
    each one in a row doubles the wait, up to sixteen minutes, and a longer `Retry-After` is
    honoured up to an hour; a successful read restores the minute.
  - `niri msg` to find a window and to focus it, on the human's click or key (`conn next` and its kin), and to list the windows
    when a page asks for the terminal last in (`GET /terminal`), which it does when the browser
    window gets the focus or the tab is shown, never on a timer; `notify-send` with a count
    and no session text, at most one a minute; `xdg-open` with the sign-in URL under `--open`.
- **Network.** None of its own. `gh` talks to GitHub and `acli` to Jira, with the person's
  credentials. `claude -p` reaches the person's claude.ai connectors and the model: a card's
  redacted prompts and text go to the model that writes its gist, what the user typed for a
  finished turn and the reply that ended it, redacted, to the one that finds their questions, and a requested pull request's
  title and diff to the model that classifies it. `curl` sends Claude Code's own OAuth access token, read from its
  `.credentials.json` at each read, to `api.anthropic.com` and nowhere else; the token goes to
  `curl` on stdin, never as an argument, and an expired one is left for Claude Code to renew,
  since refreshing it would spend the single-use refresh token a running session relies on.

**The boundary.** The poller asks GitHub, through `gh` and with the person's credentials, about
every pull-request reference found in the text of the sessions that are not dormant and in the inbox's
cards, and every one a session declared a wait on. Text a transcript carries therefore decides which repositories are queried: a session that
mentions a pull request in a repository the person can read gets that pull request's title,
state, review and checks fetched, whoever wrote the mention. The query is `gh pr view` with the
owner, repository and number parsed into a typed reference, so a reference cannot inject arguments.
The response is shown, and that a pull request was merged or closed ends the waits on it, which
offers the human a prompt to paste; conn does nothing else with it. Likewise anyone who can post in a configured channel
decides which pull requests are read and classified; a request becomes an approval only by the
human's click, of the commit the card showed.

## Invariants

- **Nothing acts on a session, but the guard.** The tool can open a terminal window or print a
  command. The one exception is `conn guard`, which refuses a Jira write to a ticket another
  running session owns, with the owner's name as the reason; it refuses nothing else, and lets
  through whatever it cannot decide.
- **One outward action, and only by a click.** Approving a review request, with its 👍, is the
  only thing the tool does to anything outside this machine, and nothing but the human's click
  starts it.
- **Everything on disk is derived or append-only.** The seen and pinned marks are the human's;
  the event log, the review journal and the ledger are append-only; the work items and the
  gists are caches rebuilt by reading Jira and running the model again.
- **One server per state directory.** `conn serve` takes an exclusive `flock` on `serve.lock`
  before it reads or writes anything, and a second one is refused, naming the first one's process
  id; the kernel drops the lock when the process exits, however it exits. The hook never takes it,
  since many sessions' hooks append to the event log at once.
- **Loopback only, two tokens.** A web page in the person's browser cannot drive the server.
  The control socket is reached only through the private state directory.
- **No company identifiers.** Hosts and project prefixes come from `~/.config/conn/config.toml`;
  nothing identifying is written into the repository, its tests or its fixtures.
