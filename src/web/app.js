// The page's script. It sends the write token with every change, reloads the page when a model
// build changed what it shows and nothing is being read or typed, copies resume commands and
// opens local files in a pop-up. It writes text with `textContent` only; a file's markup comes from
// its server-rendered page, as nodes.
(() => {
  'use strict';

  const writeToken = document.body.dataset.writeToken || '';
  const hold = document.getElementById('hold');
  const flashBox = document.getElementById('flash');
  // The stream reloads a page whose content changed; this reload only moves the ages it prints.
  const AGES_MS = 60000;

  const flash = (text, bad) => {
    if (!flashBox) return;
    flashBox.textContent = text;
    flashBox.className = bad ? 'flash bad' : 'flash';
    flashBox.hidden = false;
  };

  // How many changes are on their way to the server; see the submit handler.
  let sending = 0;

  // A reload throws away what the person is in the middle of: a change being sent, a typed
  // field, a resume command they are about to copy, an open file, a map
  // node being dragged, or a ticked "hold". The answer is why, or null when nothing would be
  // lost.
  const reading = () => {
    if (hold && hold.checked) return 'hold';
    if (sending > 0) return 'a change is being sent';
    const active = document.activeElement;
    const typing =
      active &&
      active !== hold &&
      ['INPUT', 'SELECT', 'TEXTAREA'].includes(active.tagName);
    if (typing) return 'typing';
    // A focused terminal leaves nothing to copy; only a resume command holds the page.
    if (document.querySelector('.focus-result:not([hidden]):not([data-outcome="focused"])')) {
      return 'resume command shown';
    }
    if (document.querySelector('dialog[open]')) return 'file open';
    if (document.querySelector('.replyable.composing')) return 'reply being written';
    if ('dragging' in document.body.dataset) return 'moving a map node';
    return null;
  };

  // The freshness dot, counted on from the model's time: green while the cards are fresh,
  // yellow once they are older than the server's threshold, red while "hold" is ticked. Its
  // title says how old they are and why the page is not reloading, if it is not.
  const dot = document.getElementById('freshness');
  const showAge = () => {
    if (!dot) return;
    const secs = Math.max(0, Math.round((Date.now() - Number(dot.dataset.generatedAt)) / 1000));
    const why = reading();
    const state = why === 'hold' ? 'held' : secs > Number(dot.dataset.freshSecs) ? 'stale' : 'fresh';
    dot.className = 'dot ' + state;
    const text =
      'as of ' +
      (secs < 60 ? secs + ' s' : Math.floor(secs / 60) + ' min') +
      ' ago' +
      (why === null ? '' : '; refresh paused: ' + why);
    dot.title = text;
    dot.setAttribute('aria-label', text);
  };

  // A pending card, as opposed to its session: the session's id and when the card appeared.
  // A session's next card is another card.
  const keyOf = (card) => card.id + '@' + card.dataset.since;

  // Calls `then` each time the human looks away from the page: its window loses the focus or
  // its tab is hidden. A page going away, the reload every few seconds above all, turns hidden
  // as it unloads: that is not the human looking away.
  const onLookAway = (() => {
    let unloading = false;
    window.addEventListener('beforeunload', () => {
      unloading = true;
    });
    window.addEventListener('pagehide', () => {
      unloading = true;
    });
    window.addEventListener('pageshow', () => {
      unloading = false;
    });
    return (then) => {
      window.addEventListener('blur', () => {
        if (!unloading) then();
      });
      document.addEventListener('visibilitychange', () => {
        if (document.visibilityState === 'hidden' && !unloading) then();
      });
    };
  })();

  // --- what changed since the human last looked away ---
  //
  // Each pending card is its `keyOf`. When the window loses focus or is hidden, the cards then
  // on the page are what the human last saw; on every load after that, a card not among them
  // is marked new, and a line says how many came and went and since when. The record moves
  // only when they look away again, so the marks stay while they read. A card they mark done
  // is noted in the record: it does not count as gone where it leaves the page, and where it
  // stays (the Sessions page) it is still the card they saw, not a new one.
  const looked = (() => {
    const KEY = 'conn.looked.' + location.pathname;
    // A card held for the human after it left the inbox is not one of the inbox's own.
    const cards = () =>
      [...document.querySelectorAll('article.card[data-since]')].filter((card) => !card.closest('[data-held]'));
    const read = () => {
      try {
        return JSON.parse(sessionStorage.getItem(KEY) ?? 'null');
      } catch (error) {
        return null;
      }
    };
    const write = (record) => {
      try {
        sessionStorage.setItem(KEY, JSON.stringify(record));
      } catch (error) {
        // No storage: nothing is marked new.
      }
    };
    const away = () => write({ at: Date.now(), keys: cards().map(keyOf) });
    const show = () => {
      const record = read();
      if (!record || !Array.isArray(record.keys)) {
        // The first look, or a record this script did not write: what is here now is what
        // was seen.
        away();
        return;
      }
      const before = new Set(record.keys);
      const handled = new Set(record.done ?? []);
      const now = new Set(cards().map(keyOf));
      let came = 0;
      for (const card of cards()) {
        const key = keyOf(card);
        if (!before.has(key) && !handled.has(key)) {
          card.classList.add('new');
          came += 1;
        }
      }
      const went = record.keys.filter((key) => !now.has(key) && !handled.has(key)).length;
      const line = document.getElementById('since-looked');
      if (line && (came > 0 || went > 0)) {
        const when = new Date(record.at).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' });
        const parts = [];
        if (came > 0) parts.push(came + ' new');
        if (went > 0) parts.push(went + ' gone');
        line.textContent = 'Since you looked away at ' + when + ': ' + parts.join(', ') + '.';
        line.hidden = false;
      }
    };
    const done = (card) => {
      const record = read();
      if (!record || !card || !card.dataset.since) return;
      write({ ...record, done: [...(record.done ?? []), keyOf(card)] });
    };
    onLookAway(away);
    show();
    return { done };
  })();

  // --- the reader's place ---
  //
  // The page reloads itself, and a card that leaves or arrives above what is being read would
  // move it. When the page goes away, the cards at the top of the window are remembered with
  // their offsets; when it comes back from a reload or the history, the window is scrolled so
  // the first of them still on the page sits where it was. Kept per tab and per page. A page
  // left at its top stays at its top, so what arrives above the first card is seen. Restored
  // at the end of this script, after everything that changes the layout above the anchor: the
  // marks of what changed, a restored reply draft, the filter.
  const PLACE_KEY = 'conn.place.' + location.pathname;
  const PLACE_CARDS = 5;
  if ('scrollRestoration' in history) history.scrollRestoration = 'manual';
  window.addEventListener('pagehide', () => {
    const cards = [...document.querySelectorAll('article.card[id]')]
      .filter((card) => card.getBoundingClientRect().bottom > 0)
      .slice(0, PLACE_CARDS)
      .map((card) => ({ id: card.id, top: card.getBoundingClientRect().top }));
    try {
      sessionStorage.setItem(PLACE_KEY, JSON.stringify({ cards, y: window.scrollY }));
    } catch (error) {
      // No storage: a reload starts at the top.
    }
  });
  const returning = performance.getEntriesByType('navigation').some((entry) =>
    ['reload', 'back_forward'].includes(entry.type),
  );
  const restorePlace = () => {
    if (!returning) return;
    try {
      const place = JSON.parse(sessionStorage.getItem(PLACE_KEY) ?? 'null');
      const anchor =
        place && place.y > 0 && place.cards.find(({ id }) => document.getElementById(id)?.getClientRects().length);
      if (anchor) {
        window.scrollBy(0, document.getElementById(anchor.id).getBoundingClientRect().top - anchor.top);
      } else if (place) {
        window.scrollTo(0, place.y);
      }
    } catch (error) {
      // No storage, or a place this script did not write: the page starts at the top.
    }
  };

  // A file's own page is read at length and does not reload. Any other page follows the model's
  // builds: after each it asks what it would now look like, as a fingerprint of its time-free
  // rendering, and when it was built, which moves the freshness dot. A different fingerprint
  // reloads the page as soon as nothing would be lost.
  //
  // One tab of the browser holds the site's build stream and tells the others: a browser keeps
  // at most six connections open to one host, and a stream per tab would leave none for the
  // tabs' own requests. The tab holding the `conn.events` lock is that one; when it closes or
  // reloads, the lock passes to a waiting tab, which opens the stream again. A restarted conn
  // has new tokens: the stream is refused until the browser is signed in to the new launch
  // (see `listen`).
  if ('reload' in document.body.dataset) {
    const address = () => location.pathname + location.search;
    // The latest build's fingerprint of this page, and the address it was asked for: the
    // filter changes the address, and what is shown with it, without a reload.
    let latest = null;
    const reloadIfChanged = () => {
      const shown = document.body.dataset.fingerprint;
      const changed = latest && shown && latest.asked === address() && latest.fingerprint !== shown;
      if (changed && reading() === null) location.reload();
    };
    // 'idle', 'asking', or 'queued': a build announced while the page is still asking about the
    // last one is asked about once the answer is in.
    let ask = 'idle';
    const check = async () => {
      if (ask !== 'idle') {
        ask = 'queued';
        return;
      }
      ask = 'asking';
      const asked = address();
      try {
        const reply = await fetch('/fingerprint?page=' + encodeURIComponent(asked));
        if (!reply.ok) return;
        const model = await reply.json();
        if (dot && typeof model.built === 'number') dot.dataset.generatedAt = String(model.built);
        if (typeof model.fingerprint === 'string') latest = { asked, fingerprint: model.fingerprint };
        showAge();
        reloadIfChanged();
      } catch (error) {
        // The server is away; the next build, or the ages reload, asks again.
      } finally {
        const queued = ask === 'queued';
        ask = 'idle';
        if (queued) check();
      }
    };
    const builds = 'BroadcastChannel' in window ? new BroadcastChannel('conn.builds') : null;
    if (builds) builds.onmessage = check;
    // Settles when the stream closes for good: EventSource retries a dropped connection by
    // itself, but not a refused one, as after conn restarts with new tokens and this tab's
    // cookie is the old launch's.
    const listen = () =>
      new Promise((closed) => {
        const events = new EventSource('/events');
        events.addEventListener('build', () => {
          builds?.postMessage('build');
          check();
        });
        events.addEventListener('error', () => {
          if (events.readyState === EventSource.CLOSED) closed();
        });
      });
    // A tab whose stream was refused lets the lock go and asks for it again after a while, at
    // the back of the queue: the tabs take turns trying, and the first try after the browser
    // is signed in to the new launch (the cookie is the browser's, not the tab's) holds.
    const RELISTEN_MS = 10000;
    const lead = () =>
      navigator.locks
        .request('conn.events', listen)
        .then(() => setTimeout(lead, RELISTEN_MS));
    if (builds && navigator.locks) {
      lead();
    } else {
      // No other tab to tell: this one listens for itself, and a refused stream stays closed
      // until the page reloads.
      listen();
    }
    // A build between this page's rendering and its first announcement is not missed.
    check();
    setInterval(() => {
      if (reading() === null) location.reload();
    }, AGES_MS);
    setInterval(() => {
      showAge();
      reloadIfChanged();
    }, 1000);
    // A hidden tab's timers are slowed to about once a minute; coming back reloads at once.
    document.addEventListener('visibilitychange', () => {
      if (document.visibilityState === 'visible' && reading() === null) location.reload();
    });
  }

  // A local file opens in a pop-up holding its page's article; a click with a modifier, or a
  // middle click, opens the page itself as any link does.
  const dialog = document.getElementById('file-dialog');
  const openFile = async (link) => {
    const name = dialog.querySelector('.file-dialog-name');
    const body = dialog.querySelector('.file-dialog-body');
    name.textContent = link.title;
    dialog.querySelector('.file-dialog-open').href = link.href;
    body.replaceChildren();
    body.textContent = 'Loading…';
    if (!dialog.open) dialog.showModal();
    try {
      const response = await fetch(link.href, { credentials: 'same-origin' });
      const text = await response.text();
      if (!response.ok) {
        body.textContent = text;
        return;
      }
      const page = new DOMParser().parseFromString(text, 'text/html');
      const article = page.querySelector('article.file-view');
      if (!article) {
        body.textContent = 'The file page had no article to show.';
        return;
      }
      body.replaceChildren(document.importNode(article, true));
      body.scrollTop = 0;
    } catch (error) {
      body.textContent = 'The request failed: ' + error;
    }
  };

  if (dialog) {
    dialog.querySelector('.file-dialog-close').addEventListener('click', () => dialog.close());
    // A click on the backdrop lands on the dialog itself.
    dialog.addEventListener('click', (event) => {
      if (event.target === dialog) dialog.close();
    });
    document.addEventListener('click', (event) => {
      const link = event.target instanceof Element ? event.target.closest('a.file-link') : null;
      const plain =
        event.button === 0 && !event.ctrlKey && !event.metaKey && !event.shiftKey && !event.altKey;
      if (!link || !plain) return;
      event.preventDefault();
      openFile(link);
    });
  }

  const showFocus = (form, result) => {
    const card = form.closest('.card, .row');
    const box = card && card.querySelector('.focus-result');
    if (!box) {
      flash(result.detail, result.outcome !== 'focused');
      return;
    }
    box.hidden = false;
    box.dataset.outcome = result.outcome;
    box.querySelector('.msg').textContent = result.detail;
    // Only a session with no live terminal is resumed; every other outcome is a running
    // session, which a resume would run a second time.
    box.querySelector('.resume').hidden = result.outcome !== 'no_terminal';
  };

  // A change on its way to the server: its button is greyed out (saying what is happening
  // where it carries a `data-busy` text) and the page does not reload under it, so a click
  // shows at once and is never cut off. A refusal gives the button back.
  document.addEventListener('submit', async (event) => {
    const form = event.target;
    if (!(form instanceof HTMLFormElement) || !form.classList.contains('act')) return;
    event.preventDefault();
    // Read before the button is disabled: a disabled control is left out of the form's data.
    const body = new URLSearchParams(new FormData(form));
    const button = event.submitter instanceof HTMLButtonElement ? event.submitter : null;
    const label = button ? button.textContent : '';
    const release = () => {
      sending -= 1;
      if (!button) return;
      button.disabled = false;
      button.textContent = label;
    };
    sending += 1;
    if (button) {
      button.disabled = true;
      if (button.dataset.busy) button.textContent = button.dataset.busy;
    }
    try {
      const response = await fetch(form.action, {
        method: 'POST',
        credentials: 'same-origin',
        headers: {
          'X-Conn-Token': writeToken,
          'Content-Type': 'application/x-www-form-urlencoded',
        },
        body,
      });
      const text = await response.text();
      if (!response.ok) {
        release();
        flash(text, true);
        return;
      }
      if (form.dataset.kind === 'focus') {
        release();
        showFocus(form, JSON.parse(text));
      } else {
        // The button stays greyed out until the reload draws the change.
        if (form.dataset.kind === 'done') looked.done(form.closest('article.card'));
        location.reload();
      }
    } catch (error) {
      release();
      flash('The request failed: ' + error, true);
    }
  });

  document.addEventListener('click', async (event) => {
    const button = event.target instanceof Element ? event.target.closest('button.copy') : null;
    if (!button) return;
    const command = button.parentElement.querySelector('pre');
    try {
      await navigator.clipboard.writeText(command.textContent);
      button.textContent = 'Copied';
    } catch (error) {
      button.textContent = 'Copy failed';
    }
    setTimeout(() => {
      button.textContent = 'Copy';
    }, 1500);
  });

  // Which foldable parts with an id (a question on a session's page, a card's merged pull
  // requests) the person opened or closed, kept per tab: the page reloads on every change it
  // shows, and draws them all closed.
  const TOGGLED_KEY = 'conn.toggled';
  const toggled = () => {
    try {
      return JSON.parse(sessionStorage.getItem(TOGGLED_KEY) ?? '{}');
    } catch (error) {
      return {};
    }
  };
  for (const [id, open] of Object.entries(toggled())) {
    const part = document.getElementById(id);
    if (part instanceof HTMLDetailsElement) part.open = open;
  }
  document.addEventListener('click', (event) => {
    const summary = event.target instanceof Element ? event.target.closest('details[id] > summary') : null;
    if (!summary) return;
    const part = summary.parentElement;
    try {
      // The click has not changed it yet.
      sessionStorage.setItem(TOGGLED_KEY, JSON.stringify({ ...toggled(), [part.id]: !part.open }));
    } catch (error) {
      // No storage: it holds until the next reload.
    }
  });

  // A local HTML file: a page cannot link to file://, so its path is a button that asks the
  // server to have the desktop open it in the browser.
  document.addEventListener('click', async (event) => {
    const button = event.target instanceof Element ? event.target.closest('button.file-open') : null;
    if (!button) return;
    const path = button.dataset.path;
    try {
      const response = await fetch('/open-file', {
        method: 'POST',
        credentials: 'same-origin',
        headers: {
          'X-Conn-Token': writeToken,
          'Content-Type': 'application/x-www-form-urlencoded',
        },
        body: new URLSearchParams({ path }),
      });
      if (response.ok) flash('Opening ' + path + ' in the browser.', false);
      else flash(await response.text(), true);
    } catch (error) {
      flash('The request failed: ' + error, true);
    }
  });

  // A button that carries its own text to copy (a PAM grant's Slack ask), and the line said
  // once it is copied.
  document.addEventListener('click', async (event) => {
    const button = event.target instanceof Element ? event.target.closest('button.copy-text') : null;
    if (!button) return;
    try {
      await navigator.clipboard.writeText(button.dataset.copy);
      flash(button.dataset.copied, false);
    } catch (error) {
      flash('Could not copy: ' + error, true);
    }
  });

  // A follow-up's prompt for a session in a terminal: copied, and the terminal raised through
  // the row's own "Open terminal" form, for the person to paste into.
  document.addEventListener('click', async (event) => {
    const button = event.target instanceof Element ? event.target.closest('button.copy-open') : null;
    if (!button) return;
    const row = button.closest('.followup');
    const prompt = button.parentElement.querySelector('pre');
    try {
      await navigator.clipboard.writeText(prompt.textContent);
    } catch (error) {
      flash('Could not copy: ' + error, true);
      return;
    }
    const focus = row && row.querySelector('form[data-kind="focus"]');
    if (focus) focus.requestSubmit();
    flash('Prompt copied: paste it in the terminal (Ctrl+Shift+V) and press Enter.', false);
  });

  // The card of the session whose terminal the human was last in is marked, so coming back to
  // the browser shows where they were. Asked when the browser window gets the focus, when the
  // tab is shown, and on load while shown: the terminal focused last before that moment is the
  // one they just left. When the compositor cannot be asked, nothing is marked.
  const markTerminal = (session) => {
    for (const card of document.querySelectorAll('article.card.terminal')) {
      card.classList.remove('terminal');
    }
    if (session) document.getElementById(session)?.classList.add('terminal');
  };
  const askTerminal = async () => {
    if (document.visibilityState !== 'visible') return;
    try {
      const reply = await fetch('/terminal');
      markTerminal(reply.ok ? (await reply.json()).session : null);
    } catch (error) {
      markTerminal(null);
    }
  };
  askTerminal();
  window.addEventListener('focus', askTerminal);
  document.addEventListener('visibilitychange', askTerminal);

  // The card last clicked is outlined, so coming back from its terminal finds it again, and
  // shows its long body whole while every other card's is cut (the stylesheet's `.clip`). It
  // is kept per tab across the page's reloads; storage that is blocked only loses the outline
  // and the unfolding. It follows the session, not the card (unlike the held card below): the
  // human is working with that session, and its next turn is what they come back to read.
  const ACTIVE_KEY = 'conn.inbox.active';
  const markActive = (id) => {
    for (const card of document.querySelectorAll('article.card.active')) {
      card.classList.remove('active');
    }
    const card = id ? document.getElementById(id) : null;
    if (card && card.matches('article.card')) card.classList.add('active');
  };
  try {
    markActive(sessionStorage.getItem(ACTIVE_KEY));
  } catch (error) {
    // No storage: nothing is outlined.
  }
  // The inbox card the human is on, the one they clicked last there, stays in the inbox where
  // it was after it no longer needs them: the server draws such a card hidden in its place, and
  // only this one is shown. A card clicked on another page was never in the inbox to keep. It is
  // the card, not its session: the session's next card is one the human has not seen, and is
  // not kept. It is kept while they stay on the inbox looking at it: looking away, opening
  // another page, or pressing its Done lets it go.
  const HELD_KEY = 'conn.inbox.held';
  const letGo = () => {
    try {
      sessionStorage.removeItem(HELD_KEY);
    } catch (error) {
      // No storage: nothing was kept.
    }
  };
  onLookAway(letGo);
  if (location.pathname !== '/') letGo();
  try {
    const kept = sessionStorage.getItem(HELD_KEY);
    const held = [...document.querySelectorAll('[data-held] article.card[data-since]')]
      .find((card) => keyOf(card) === kept)
      ?.closest('[data-held]');
    if (held) held.hidden = false;
  } catch (error) {
    // No storage: a card that leaves the inbox leaves it.
  }
  for (const button of document.querySelectorAll('[data-held] button.let-go')) {
    button.addEventListener('click', (event) => {
      // Not a click choosing the card, which would keep it again.
      event.stopPropagation();
      letGo();
      button.closest('[data-held]').hidden = true;
    });
  }
  // The card chosen on this page and the page's cards, in order, as they stood then: once the
  // chosen card is gone (marked done, its session ended), j and k go on from where it was.
  // Kept per page, so a choice on a session's own page leaves the inbox's alone.
  const ORDER_KEY = 'conn.cards.order.' + location.pathname;
  // The card the human is on, chosen with a click or with j and k (see the keys below).
  const select = (card) => {
    markActive(card.id);
    try {
      sessionStorage.setItem(ACTIVE_KEY, card.id);
      const ids = [...document.querySelectorAll('article.card[id]')].map((each) => each.id);
      sessionStorage.setItem(ORDER_KEY, JSON.stringify({ chosen: card.id, ids }));
      // A card with no time (a review request) is never held, and choosing it moves the human
      // off the one that was.
      if (location.pathname === '/') {
        if ('since' in card.dataset) sessionStorage.setItem(HELD_KEY, keyOf(card));
        else sessionStorage.removeItem(HELD_KEY);
      }
    } catch (error) {
      // No storage: the outline lasts until the next reload.
    }
  };
  document.addEventListener('click', (event) => {
    const card = event.target instanceof Element ? event.target.closest('article.card') : null;
    if (card && card.id) select(card);
  });

  // --- the reply composer ---
  //
  // A turn's text is answered in a mode the person switches its card into with Reply: only
  // then does each block of the text get a ↩, and a click on the text itself never starts
  // anything. A ↩ opens a reply under its block. The message quotes each answered block, in
  // the text's order, with its reply under it, then the general text. Sending copies the
  // message and, for a session running in a terminal, raises that terminal through the card's
  // own "Open terminal" form; the person pastes it there and presses Enter.
  //
  // The draft is kept per tab under the session and the instant its turn ended (the
  // `data-reply-key`), so a reload brings it back and the next turn starts clean.
  const QUOTE_CHARS = 160;
  const DRAFT_PREFIX = 'conn.reply.';

  // The blocks a reply can answer: a paragraph not inside a list item (the item answers for
  // it), a list item, a heading, a code block and a table body row.
  const blocksOf = (region) =>
    [...region.querySelectorAll('p, li, h3, h4, pre, tr')].filter(
      (block) =>
        !block.closest('.composer, .reply-slot') &&
        !(block.tagName === 'P' && block.parentElement.closest('li')) &&
        !(block.tagName === 'TR' && block.closest('thead')),
    );

  // The text a reply quotes: the block's own words on one line, an ordered item led by its
  // number, a table row's cells joined, cut at a word.
  // The number of a structured question's option, or null for any other block.
  const optionNumber = (block) => {
    const list = block.parentElement;
    if (block.tagName !== 'LI' || list.tagName !== 'OL' || !block.closest('.question')) return null;
    const items = [...list.children].filter((child) => child.tagName === 'LI');
    return Number(list.getAttribute('start') || 1) + items.indexOf(block);
  };

  const quoteOf = (block) => {
    // A question's option is quoted by its label: the description is the agent's own gloss.
    const option = optionNumber(block);
    const label = block.querySelector(':scope > strong');
    if (option !== null && label) return option + '. ' + label.textContent.trim();
    const copy = block.cloneNode(true);
    for (const inner of copy.querySelectorAll('ul, ol, .reply-mark, .reply-slot')) inner.remove();
    let text =
      block.tagName === 'TR'
        ? [...copy.children].map((cell) => cell.textContent.trim()).join(' | ')
        : copy.textContent;
    text = text.replace(/\s+/g, ' ').trim();
    const list = block.parentElement;
    if (block.tagName === 'LI' && list.tagName === 'OL') {
      const items = [...list.children].filter((child) => child.tagName === 'LI');
      text = Number(list.getAttribute('start') || 1) + items.indexOf(block) + '. ' + text;
    }
    if (text.length <= QUOTE_CHARS) return text;
    const cut = text.slice(0, QUOTE_CHARS);
    const space = cut.lastIndexOf(' ');
    return (space > QUOTE_CHARS / 2 ? cut.slice(0, space) : cut) + '…';
  };

  // A reply's slot goes under its block: inside a list item, after a table, after anything
  // else.
  const slotPlace = (block) => {
    if (block.tagName === 'LI') return { parent: block, before: null };
    const anchor = block.tagName === 'TR' ? block.closest('table') : block;
    return { parent: anchor.parentElement, before: anchor.nextSibling };
  };

  const composer = {
    key: (region) => DRAFT_PREFIX + region.dataset.replyKey,

    save(region) {
      const draft = {
        slots: [...region.querySelectorAll('.reply-slot')].map((slot) => ({
          block: Number(slot.dataset.block),
          text: slot.querySelector('textarea').value,
        })),
        general: region.querySelector('.reply-general').value,
      };
      try {
        sessionStorage.setItem(composer.key(region), JSON.stringify(draft));
      } catch (error) {
        // No storage: the draft lasts as long as the page, which does not reload meanwhile.
      }
    },

    forget(region) {
      try {
        sessionStorage.removeItem(composer.key(region));
      } catch (error) {
        // No storage: nothing was kept.
      }
    },

    enter(region) {
      region.classList.add('composing');
      region.querySelector('.composer-body').hidden = false;
      region.querySelector('.reply-open').hidden = true;
      blocksOf(region).forEach((block, index) => {
        const mark = document.createElement('button');
        mark.type = 'button';
        mark.className = 'reply-mark';
        mark.dataset.block = String(index);
        mark.title = 'Reply to this';
        mark.setAttribute('aria-label', 'Reply to this');
        mark.textContent = '↩';
        // A list item's ↩ ends its own words, before any list nested in it; a table row's sits
        // in its last cell.
        if (block.tagName === 'TR') {
          if (block.lastElementChild) block.lastElementChild.append(mark);
        } else {
          const nested = [...block.children].find((child) => ['UL', 'OL'].includes(child.tagName));
          block.insertBefore(mark, nested || null);
        }
      });
    },

    leave(region) {
      region.classList.remove('composing');
      for (const node of region.querySelectorAll('.reply-mark, .reply-slot')) node.remove();
      region.querySelector('.reply-general').value = '';
      region.querySelector('.composer-body').hidden = true;
      region.querySelector('.reply-open').hidden = false;
    },

    // The slot answering block `index`, opened if it is not; focused either way.
    open(region, index, text) {
      const existing = region.querySelector(`.reply-slot[data-block="${index}"]`);
      if (existing) {
        existing.querySelector('textarea').focus();
        return;
      }
      const block = blocksOf(region)[index];
      if (!block) return;
      const slot = document.createElement('div');
      slot.className = 'reply-slot';
      slot.dataset.block = String(index);
      const quote = document.createElement('blockquote');
      quote.textContent = quoteOf(block);
      const area = document.createElement('textarea');
      area.rows = 2;
      area.placeholder = 'Your reply; left empty, it picks this one';
      area.value = text || '';
      const remove = document.createElement('button');
      remove.type = 'button';
      remove.className = 'reply-remove';
      remove.title = 'Remove this reply';
      remove.textContent = '×';
      slot.append(quote, area, remove);
      const place = slotPlace(block);
      place.parent.insertBefore(slot, place.before);
      area.focus();
    },

    // The options of a question picked with nothing written anywhere: those are answered by
    // their keys in the terminal's dialog, since a paste there becomes a free-text answer.
    // Null when anything was written, or a block that is not an option was answered.
    picksOnly(region) {
      if (region.dataset.answers !== 'question') return null;
      if (region.querySelector('.reply-general').value.trim() !== '') return null;
      const blocks = blocksOf(region);
      const picks = [];
      for (const slot of region.querySelectorAll('.reply-slot')) {
        const option = optionNumber(blocks[Number(slot.dataset.block)]);
        if (option === null || slot.querySelector('textarea').value.trim() !== '') return null;
        picks.push(option);
      }
      return picks.length > 0 ? picks.sort((a, b) => a - b) : null;
    },

    // The message: each answered block quoted, in the text's order, its reply under it; then
    // the general text. Empty when nothing was written or picked.
    message(region) {
      const blocks = blocksOf(region);
      const parts = [...region.querySelectorAll('.reply-slot')]
        .map((slot) => ({ index: Number(slot.dataset.block), slot }))
        .sort((a, b) => a.index - b.index)
        .map(({ index, slot }) => {
          const reply = slot.querySelector('textarea').value.trim();
          return '> ' + quoteOf(blocks[index]) + '\n' + (reply === '' ? 'This one.' : reply);
        });
      const general = region.querySelector('.reply-general').value.trim();
      if (general !== '') parts.push(general);
      return parts.join('\n\n');
    },

    restore(region) {
      let draft = null;
      try {
        draft = JSON.parse(sessionStorage.getItem(composer.key(region)) || 'null');
      } catch (error) {
        return;
      }
      if (!draft) return;
      composer.enter(region);
      for (const slot of draft.slots || []) composer.open(region, slot.block, slot.text);
      region.querySelector('.reply-general').value = draft.general || '';
      if (document.activeElement instanceof HTMLElement) document.activeElement.blur();
    },
  };

  for (const region of document.querySelectorAll('.replyable')) composer.restore(region);

  document.addEventListener('click', async (event) => {
    const target = event.target instanceof Element ? event.target : null;
    const region = target && target.closest('.replyable');
    if (!region) return;
    if (target.closest('.reply-open')) {
      composer.enter(region);
      composer.save(region);
      region.querySelector('.reply-general').focus();
    } else if (target.closest('.reply-mark')) {
      composer.open(region, Number(target.closest('.reply-mark').dataset.block), '');
      composer.save(region);
    } else if (target.closest('.reply-remove')) {
      target.closest('.reply-slot').remove();
      composer.save(region);
    } else if (target.closest('.reply-discard')) {
      composer.leave(region);
      composer.forget(region);
    } else if (target.closest('.reply-send')) {
      const note = region.querySelector('.reply-note');
      const terminal = target.closest('.reply-send').dataset.delivery === 'terminal';
      const raise = () => {
        const scope = region.closest('article.card') || document;
        const focus = scope.querySelector('form[data-kind="focus"]');
        if (focus) focus.requestSubmit();
      };
      // A bare pick of a question's options is the dialog's own choice, not text to paste.
      const picks = terminal ? composer.picksOnly(region) : null;
      if (picks !== null) {
        composer.leave(region);
        composer.forget(region);
        raise();
        flash('Nothing copied: in the terminal\'s question, choose ' + picks.join(' and ') + '.', false);
        return;
      }
      const message = composer.message(region);
      if (message === '') {
        note.textContent = 'Nothing to send: write a reply or pick a line.';
        return;
      }
      try {
        await navigator.clipboard.writeText(message);
      } catch (error) {
        note.textContent = 'Could not copy: ' + error;
        return;
      }
      composer.leave(region);
      composer.forget(region);
      if (terminal) {
        raise();
        flash(
          region.dataset.answers === 'question'
            ? 'Reply copied: paste it in the terminal (Ctrl+Shift+V), where it becomes the question\'s typed answer, and press Enter.'
            : 'Reply copied: paste it in the terminal (Ctrl+Shift+V) and press Enter.',
          false,
        );
      } else {
        flash('Reply copied: resume the session and paste it.', false);
      }
    }
  });

  document.addEventListener('input', (event) => {
    const region =
      event.target instanceof Element ? event.target.closest('.replyable.composing') : null;
    if (region) composer.save(region);
  });

  // --- the keys ---
  //
  // Modal, as in vim, but only where nothing is typed: a key typed into a text box is text,
  // always, and Escape is the way out of the box back to the keys wherever leaving it loses
  // nothing (see below). Keys with Ctrl, Alt or Meta are the browser's, but Ctrl+Enter, which
  // sends a reply.
  //
  // Two levels. On the cards: j and k choose the next and the previous card (the outlined one,
  // as a click chooses it), o raises its terminal, r opens its reply, ? shows the keys. In a
  // reply, once Escape has left its text box: j and k move between the lines of the turn (the
  // ↩ marks), r or Enter writes a reply under the line, Escape goes back to the cards. The
  // reply stays open, kept as a draft, until it is sent or discarded with the mouse.
  (() => {
    const visible = (element) => element.getClientRects().length > 0;
    const cards = () => [...document.querySelectorAll('article.card[id]')].filter(visible);
    // The chosen card; on a page of one card (a session's), that one.
    const current = () => {
      const card = document.querySelector('article.card.active');
      if (card && visible(card)) return card;
      const all = cards();
      return all.length === 1 ? all[0] : null;
    };
    const regionOf = (card) => card && card.querySelector('.replyable');
    // A box keys type into; a checkbox or a button is not one.
    const typing = (element) =>
      element instanceof HTMLElement &&
      (element.isContentEditable ||
        element.tagName === 'TEXTAREA' ||
        element.tagName === 'SELECT' ||
        (element.tagName === 'INPUT' &&
          !['checkbox', 'radio', 'button', 'submit', 'reset'].includes(element.type)));

    // The line the bar shows: the keys of the level the human is at.
    const bar = document.createElement('div');
    bar.className = 'keys-bar';
    bar.hidden = true;
    document.body.append(bar);
    const CARD_KEYS = 'Cards: j/k move · o terminal · r reply · ? hide';
    const LINE_KEYS = 'Reply lines: j/k move · r or Enter reply here · Ctrl+Enter send · Esc cards';
    // Whether ? asked for the bar, kept per tab: the page reloads on every change it shows.
    const SHOWN_KEY = 'conn.keys.shown';
    let shown = false;
    try {
      shown = sessionStorage.getItem(SHOWN_KEY) === 'yes';
    } catch (error) {
      // No storage: the bar lasts until the next reload.
    }
    const toggle = () => {
      shown = !shown;
      try {
        if (shown) sessionStorage.setItem(SHOWN_KEY, 'yes');
        else sessionStorage.removeItem(SHOWN_KEY);
      } catch (error) {
        // As above.
      }
    };
    const show = () => {
      const lines = document.activeElement?.closest?.('.replyable.composing .reply-mark');
      bar.textContent = lines ? LINE_KEYS : CARD_KEYS;
      bar.hidden = !shown && !lines;
      // What a key scrolls to stops above the bar (the stylesheet's scroll padding).
      document.documentElement.classList.toggle('keys-shown', !bar.hidden);
    };

    // Where the chosen card was, once it is gone from the page: j takes the first card that
    // followed it, k the last that came before; null when the page never showed it.
    const besideGone = (all, step) => {
      let stored = null;
      try {
        stored = JSON.parse(sessionStorage.getItem(ORDER_KEY) || 'null');
      } catch (error) {
        return null;
      }
      if (!stored || !Array.isArray(stored.ids)) return null;
      const at = stored.ids.indexOf(stored.chosen);
      if (at < 0) return null;
      const side = step > 0 ? stored.ids.slice(at + 1) : stored.ids.slice(0, at).reverse();
      for (const id of side) {
        const card = all.find((each) => each.id === id);
        if (card) return card;
      }
      return null;
    };

    const choose = (step) => {
      const all = cards();
      if (all.length === 0) return;
      const at = all.indexOf(current());
      const card =
        at >= 0
          ? all[Math.min(all.length - 1, Math.max(0, at + step))]
          : besideGone(all, step) ?? all[step > 0 ? 0 : all.length - 1];
      select(card);
      card.scrollIntoView({ block: 'nearest' });
    };

    // The line marks of a reply being written, in the page's order, and the one keys are on:
    // the focused one. A list item's mark ends its own words, after a block nested in it, so
    // a mark's place in this order is not its block's number.
    const marks = (region) => [...region.querySelectorAll('.reply-mark')];
    const onMark = (mark) => {
      if (!mark) return;
      mark.focus({ preventScroll: true });
      mark.scrollIntoView({ block: 'nearest' });
      show();
    };
    const onLine = (region, index) => {
      const all = marks(region);
      onMark(all[Math.min(all.length - 1, Math.max(0, index))]);
    };
    const lineOf = (region) => marks(region).indexOf(document.activeElement);

    const raise = (card) => {
      const focus = card && card.querySelector('form[data-kind="focus"]');
      if (focus) focus.requestSubmit();
      else flash('This card has no terminal to open.', true);
    };

    const reply = (card) => {
      const region = regionOf(card);
      if (!region) {
        flash('This card has nothing to reply to.', true);
        return;
      }
      if (!region.classList.contains('composing')) {
        composer.enter(region);
        composer.save(region);
      }
      region.querySelector('.reply-general').focus();
    };

    const send = (region) => region.querySelector('.reply-send')?.click();

    document.addEventListener('keydown', (event) => {
      if (event.defaultPrevented || event.isComposing) return;
      const target = event.target instanceof Element ? event.target : null;
      const region = target && target.closest('.replyable.composing');
      if (region && event.key === 'Enter' && event.ctrlKey && !event.altKey && !event.metaKey) {
        event.preventDefault();
        // A held key sends once.
        if (!event.repeat) send(region);
        return;
      }
      if (event.ctrlKey || event.metaKey || event.altKey) return;
      if (typing(target)) {
        if (event.key !== 'Escape') return;
        // Escape leaves a box only where that loses nothing: a reply's boxes, whose text is
        // kept as a draft, and a box whose text is as the page drew it. A box typed in keeps
        // the focus, which keeps the page from reloading over it, and Escape stays the
        // browser's there (a search box's clears it, after which a second Escape leaves it).
        if (!region && target.value !== target.defaultValue) return;
        // Out of the box, back to the keys: in a reply, onto the line the box answers.
        event.preventDefault();
        if (region) {
          const slot = target.closest('.reply-slot');
          const mark = slot && region.querySelector(`.reply-mark[data-block="${slot.dataset.block}"]`);
          if (mark) onMark(mark);
          else onLine(region, 0);
        } else {
          target.blur();
        }
        return;
      }
      if (document.querySelector('dialog[open]')) return;
      const card = current();
      const line = region && target.closest('.reply-mark') ? region : null;
      if (line) {
        if (event.key === 'j' || event.key === 'k') {
          event.preventDefault();
          onLine(line, lineOf(line) + (event.key === 'j' ? 1 : -1));
        } else if (event.key === 'r') {
          event.preventDefault();
          target.closest('.reply-mark').click();
        } else if (event.key === 'Escape') {
          event.preventDefault();
          target.blur();
          show();
        }
        // Enter on a ↩ is the button's own click.
        return;
      }
      switch (event.key) {
        case 'j':
        case 'k':
          event.preventDefault();
          choose(event.key === 'j' ? 1 : -1);
          break;
        case 'o':
          if (!card) return;
          event.preventDefault();
          // A held key raises once.
          if (!event.repeat) raise(card);
          break;
        case 'r':
          if (!card) return;
          event.preventDefault();
          reply(card);
          break;
        case '?':
          event.preventDefault();
          toggle();
          show();
          break;
        case 'Escape':
          if (!shown) return;
          toggle();
          show();
          break;
        default:
          return;
      }
    });
    document.addEventListener('focusin', show);
    document.addEventListener('focusout', () => setTimeout(show, 0));
    show();
  })();

  // The filter hides the rows whose text lacks what is typed, and each `data-filter-scope`
  // (a table, a section) none of whose rows is left. It is kept in the URL's `filter`
  // parameter, so the page's own reloads keep it, and is applied again on load.
  //
  // A page that draws only a part of its list marks that part `#filtered`: the server filters
  // the whole list, so the page is asked for with the new filter and its part taken from the
  // answer, once the typing pauses.
  const filter = document.getElementById('filter');
  const FILTER_PAUSE_MS = 150;
  if (filter) {
    let pause;
    let failed = false;
    // Everything around the list that a build can change comes with it, since the fingerprint
    // taken covers the whole page: the header and the tab's icon. The dot and "hold" stay the
    // page's own elements, which the script holds and the person may have ticked.
    const takeFrame = (drawn) => {
      const bar = drawn.querySelector('.bar');
      dot.dataset.generatedAt = bar.querySelector('#freshness').dataset.generatedAt;
      bar.querySelector('#freshness').replaceWith(dot);
      bar.querySelector('#hold').replaceWith(hold);
      document.querySelector('.bar').replaceWith(bar);
      document.querySelector('link[rel="icon"]').href = drawn.querySelector('link[rel="icon"]').href;
    };
    const askServer = async () => {
      const asked = location.href;
      try {
        const reply = await fetch(asked);
        const drawn = new DOMParser().parseFromString(await reply.text(), 'text/html');
        const found = drawn.getElementById('filtered');
        // Typed on meanwhile: the next answer is the one to show.
        if (asked !== location.href) return;
        if (!reply.ok || !found) throw new Error(reply.status + ' ' + reply.statusText);
        document.getElementById('filtered').replaceWith(found);
        takeFrame(drawn);
        document.body.dataset.fingerprint = drawn.body.dataset.fingerprint;
        if (failed) flashBox.hidden = true;
        failed = false;
      } catch (error) {
        failed = true;
        flash('Only the rows on this page are filtered; asking for the rest failed: ' + error.message, true);
      }
    };
    const apply = () => {
      const needle = filter.value.trim().toLowerCase();
      for (const row of document.querySelectorAll('[data-filter]')) {
        row.hidden = needle !== '' && !row.dataset.filter.includes(needle);
      }
      for (const scope of document.querySelectorAll('[data-filter-scope]')) {
        scope.hidden = !scope.querySelector('[data-filter]:not([hidden])');
      }
    };
    filter.value = new URL(location.href).searchParams.get('filter') ?? '';
    apply();
    filter.addEventListener('input', () => {
      apply();
      const url = new URL(location.href);
      if (filter.value.trim() === '') url.searchParams.delete('filter');
      else url.searchParams.set('filter', filter.value);
      history.replaceState(null, '', url);
      if (document.getElementById('filtered')) {
        clearTimeout(pause);
        pause = setTimeout(askServer, FILTER_PAUSE_MS);
      }
    });
  }

  restorePlace();
})();
