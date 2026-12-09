#!/usr/bin/env node
// Headless-browser test suite for the network-status web UI (the Dioxus SPA).
//
// Run via `just network-status-test` (or tests/run.sh), which builds the bundle, starts the
// binary on loopback with `--local`, and drives the page with headless Chromium.
//
// What this suite is for, in one line: the port replaced imperative DOM with a reactive
// render, and the three things the imperative version guaranteed are exactly the three things
// a reactive rewrite loses first — the per-panel error, the canvas redraw, and the tab/URL
// being the same fact. Each check here is one of those, plus the library primitives the page
// now depends on (`common_ui::tabs`, `checkbox`, `toggle_group`, `progress`), plus the lease
// panel's freshness banner — which is not a reactive concern at all and is the check that
// exists because of a real incident (see the lease-channel check) — and, at the end, two
// checks about appearance rather than behaviour: **the stylesheet guard**, which refuses a
// class no rule mentions, and **the painted check**, which refuses a rule that has no effect.
// Both exist because the page ran green for nine days with most of its styling detached from
// its markup; the story is in `docs/component-library.md`.
//
// The numbers in the comments below are structure, not identity: never refer to a check by
// number from another file, for the reason two paragraphs up.
//
// **Tabs are selected by their label, never by position.** This suite was written when the
// page had four tabs and passed; the Uplink tab went in at position 2, and four checks
// silently started driving the wrong panel — `#connections` came back as `#uplink`, the
// canvas check looked at a hidden tab, the checkbox was not on the panel it clicked. Nothing
// about that is a styling question, which is why it is a rule here rather than a note: a
// positional selector is an assertion about the order of an array the page is free to change.
//
// Two choices about what the page is pointed at, because both are assertions:
//
//   * the lease table reads a **fixture file** written by run.sh, not the router's. The real
//     file is group-read for one service account (`machines/gw/lease-reader.nix`), so reading it
//     would make the result depend on the box the suite runs on. The fixture is the same format
//     through the same parser, so the render path is the real one, and one of its rows carries a
//     hostname that is markup — which is only worth checking through a path that parses it.
//   * the connection table stays **on**, because the panel renders its controls only when it
//     has data. On this box `/proc/net/nf_conntrack` is not readable by the test account, so
//     the table comes back empty — which is the honest shape: an empty table with working
//     controls, not a fake one.
//
// Every wait is a poll with a label, because a suite that only says "timed out" cannot say
// which panel was empty.

import { chromium } from 'playwright';
import assert from 'node:assert/strict';
import fs from 'node:fs';

const PORT = Number(process.env.NS_TEST_PORT || 18091);
const BASE = `http://127.0.0.1:${PORT}`;

const run = async (name, fn) => {
  try {
    await fn();
    console.log(`ok   ${name}`);
  } catch (e) {
    console.error(`FAIL ${name}\n     ${e.message}`);
    process.exitCode = 1;
  }
};

/** Poll a condition rather than sleeping: a page that never renders it should fail now, not
 *  after a fixed wait. The label is in the message for the reason above. */
const until = async (label, fn, ms = 8000) => {
  const deadline = Date.now() + ms;
  while (Date.now() < deadline) {
    const v = await fn();
    if (v) return v;
    await new Promise((r) => setTimeout(r, 100));
  }
  throw new Error(`timed out after ${ms} ms waiting for ${label}`);
};

const flat = (s) => s.replace(/\s+/g, ' ');
const panelText = async () => flat(await page.locator('[role=tabpanel]:not([hidden])').innerText());
const headerText = async () => flat(await page.locator('header').innerText());
const tabsByName = async (...labels) => {
  // Resolved by index rather than by a text-matching locator, so the assertion is "this
  // label sits at this position" — a locator that matched two tabs would otherwise quietly
  // pick the first one. The order check is what stops a substring name ("Uplink" vs some
  // future "Uplink history") from returning a tab nobody asked for.
  const want = async () => {
    const tabs = page.locator('[role=tab]');
    const texts = (await tabs.allInnerTexts()).map(flat);
    const idx = labels.map((l) => texts.findIndex((t) => t.includes(l)));
    if (idx.some((i) => i < 0)) return null;
    for (let i = 1; i < idx.length; i++) if (idx[i] <= idx[i - 1]) return null;
    return idx.map((i) => tabs.nth(i));
  };
  return until(`the tab${labels.length > 1 ? 's' : ''} ${labels.join(', ')} in that order`, want);
};
/** A segment of a `common_ui::toggle_group`, by its caption. Anchored, because `hasText`
 *  with a string is a case-insensitive substring match and these captions are short. */
const seg = (caption) =>
  page.locator(`.segs [data-state]`, { hasText: new RegExp(`^\\s*${caption}\\s*$`) });

const browser = await chromium.launch({
  executablePath: process.env.NS_TEST_BROWSER || undefined,
});

const page = await browser.newPage();

// 1 — the tabs are the library's tabs: roles, aria-selected, and the state the CSS keys on.
//     The panel a tab shows is the one its `aria-controls` *names* — the primitive's own
//     contract — not the one at the same index, which is a fact about `PANELS` nobody should
//     have to remember when they add one.
await run('tabs render as a tablist, with the state attributes the library puts on them', async () => {
  await page.goto(BASE);
  await until('a tablist', () => page.locator('[role=tablist]').count());
  const tabs = page.locator('[role=tab]');
  const labels = (await tabs.allInnerTexts()).map(flat);
  assert.deepEqual(
    labels,
    ['Overview', 'Uplink', 'Connections', 'DHCP leases', 'Servers', 'Interfaces & issues'],
    'one tab per question, in the order app.rs draws them',
  );
  const first = tabs.nth(0);
  assert.equal(await first.getAttribute('aria-selected'), 'true', 'overview is selected');
  assert.equal(await first.getAttribute('data-state'), 'active', 'the vendored primitive announces state');

  const controls = await first.getAttribute('aria-controls');
  assert.ok(controls, 'the selected tab names the panel it controls');
  assert.equal(
    await page.locator(`#${controls}`).getAttribute('hidden'),
    null,
    'and that panel is the visible one',
  );
  assert.equal(
    await page.locator('[role=tabpanel]:not([hidden])').count(),
    1,
    'exactly one panel is shown: TabContent renders only the selected one',
  );
});

// 2 — what the primitive guarantees and what the app adds are two different things, and the
// suite should not flatter either. The library's arrow keys move the *roving focus*; they do
// not activate (upstream's `focus_next` changes focus only). Activation is the click, and
// `choose` in app.rs is what writes the fragment, so the tab survives a reload.
await run('the arrow keys move the roving focus without changing the selection', async () => {
  const [overview, uplink] = await tabsByName('Overview', 'Uplink');
  await overview.focus();
  await page.keyboard.press('ArrowRight');
  await until('roving focus on the second tab', async () => (await uplink.getAttribute('tabindex')) === '0');
  assert.equal(await overview.getAttribute('tabindex'), '-1', 'the first tab released focus');
  assert.equal(await uplink.getAttribute('aria-selected'), 'false', 'focus is not selection');
});

// 3 — activating is the other half: the click is what selects, and `choose` writing the
// fragment is what makes the selection survive a reload.
await run('activating a tab selects it and writes the fragment', async () => {
  const [connections] = await tabsByName('Connections');
  await connections.click();
  await until('the fragment written by the click', () => page.evaluate(() => location.hash));
  assert.match(await page.evaluate(() => location.hash), /#connections/);
  assert.match(await page.locator('[role=tab][aria-selected=true]').innerText(), /Connections/);
});

// 4 — the fragment seeds the tab on load, so a bookmark of #leases opens on leases.
await run('a pasted fragment opens the panel it names', async () => {
  await page.goto(`${BASE}/#leases`);
  await until('the leases tab to be selected', async () => /DHCP leases/.test(await page.locator('[role=tab][aria-selected=true]').innerText()));
  assert.match(await panelText(), /lease/, 'the leases panel is the one shown');
});

// 5 — a failed fetch keeps the last data *and* says so. The order here is the point: the panel
// is loaded with the fixture's real answer first, and only then does the endpoint start
// refusing. If the panel showed its reason only when it had nothing to show, the table that
// stayed on screen would read as current — which is the failure mode the rule exists to
// prevent, and the one the SolidJS page had (it rendered the error only in the `!data` branch).
// Which sentence the backend prints for which reason is the backend's own test
// (`the_lease_endpoint_follows_the_switch_and_says_which_reason`); the real lease file is
// group-read for one service account on the router (`machines/gw/lease-reader.nix`) and cannot
// be read from a test box, so the refusal is answered here.
await run('a panel that keeps stale data names it as stale', async () => {
  await page.goto(`${BASE}/#leases`);
  const row = await until('a lease row read from the fixture file', async () => {
    const t = await panelText();
    return /10\.3\.2\.99/.test(t) ? t : null;
  });
  assert.match(row, /lease/, 'the panel had data before the endpoint started failing');

  await page.route('**/api/leases*', async (route) => {
    await route.fulfill({
      status: 503,
      contentType: 'application/json',
      body: JSON.stringify({ error: 'the lease file is not readable by this service' }),
    });
  });

  const stale = await until('the panel to name its data as last-attempt-failed', async () => {
    const t = await panelText();
    return t.includes('last attempt failed') ? t : null;
  });
  assert.match(stale, /not readable/, 'the reason is shown, not just the fact of failure');
  assert.match(stale, /10\.3\.2\.99/, 'and the data it kept is still there');

  // The other panel is unaffected by this panel's failure, and the header — outside the
  // tablist, reading the probe — is still answering.
  const [connections] = await tabsByName('Connections');
  await connections.click();
  const conns = await until('the connections panel’s table head', async () => {
    const t = await panelText();
    return /device/i.test(t) ? t : null;
  });
  assert.ok(/age/i.test(conns), 'the other panel is unaffected by this panel’s failure');
  assert.match(await headerText(), /router up \d/);
  await page.unroute('**/api/leases*');
});

// 6 — the canvas redraws. This is the rule the port had to keep: a draw waits for the mount,
// then re-runs on every data change, and reads the tab so a chart in a hidden panel is not
// left at the size it had when it was hidden.
//
// The canvas is on the "Interfaces & issues" tab, and that is why this check selects that tab
// rather than reading whatever happens to be on screen: `TabContent` renders its children only
// when its tab is the selected one, so a chart in a hidden tab has no node to draw on at all —
// which is exactly the thing the draw effect reads `store.tab` for.
await run('the bandwidth canvas has drawn something after a poll', async () => {
  const [network] = await tabsByName('Interfaces & issues');
  await network.click();
  const drawn = await until('a drawn pixel on the bandwidth canvas', async () =>
    page.evaluate(() => {
      const c = document.getElementById('chart-bw');
      if (!c) return false;
      const ctx = c.getContext('2d');
      const d = ctx.getImageData(0, 0, c.width, c.height).data;
      // The background fill is #161d26; any other pixel is a gridline or a series.
      for (let i = 0; i < d.length; i += 4) {
        if (d[i] !== 22 || d[i + 1] !== 29 || d[i + 2] !== 38) return true;
      }
      return false;
    }),
  );
  assert.ok(drawn, 'the chart drew a line or a gridline');
});

// 7 — the checkbox is the library's, so the control is the element carrying the role, and
// toggling it changes what is *asked for*, not what is filtered afterwards: `min_bps` is the
// backend's filter and is applied before the row limit.
await run('the "moving now" control is the library checkbox and sends its filter to the backend', async () => {
  const seen = [];
  const note = (r) => {
    if (r.url().includes('/api/connections')) seen.push(r.url());
  };
  page.on('request', note);

  const [connections] = await tabsByName('Connections');
  await connections.click();
  const box = await until('the library checkbox on the connections panel', () => page.locator('[role=checkbox]').count());
  assert.equal(box, 1, 'one checkbox on the connections panel');
  assert.equal(await page.locator('[role=checkbox]').getAttribute('aria-checked'), 'false');

  await page.locator('[role=checkbox]').click();
  await until('the checkbox to become checked', async () => (await page.locator('[role=checkbox]').getAttribute('aria-checked')) === 'true');
  await until('a request carrying min_bps=1', () => seen.some((u) => u.includes('min_bps=1')));
  page.off('request', note);
});

// 8 — the direction filter is the library's toggle group: one segment per choice, all of them
// visible, and a click is one interaction rather than two. Two halves are asserted separately,
// exactly as for the tabs, because the group is built on the same roving-focus collection:
// arrows move focus, a click (or Enter/Space on the focused segment) selects.
//
// The store is the source of truth here too — `DirectionFilter` maps the backend's `kind`
// string to a pressed index in a memo — so `aria-pressed` on the segment is what says the
// mapping went round, and the request is what says it reached the filter that does the work.
await run('the direction filter is a segmented control that sends kind= to the backend', async () => {
  const seen = [];
  const note = (r) => {
    if (r.url().includes('/api/connections')) seen.push(r.url());
  };
  page.on('request', note);

  const segs = page.locator('.segs [data-state]');
  await until('the direction segments', async () => (await segs.count()) >= 5);
  assert.equal(await segs.count(), 5, 'every direction, one segment each');

  const pressed = () => page.locator('.segs [aria-pressed="true"]');
  assert.equal(await pressed().count(), 1, 'single-select: exactly one segment is pressed');
  assert.match(await pressed().innerText(), /all/, 'and it is the unfiltered one on a fresh page');
  assert.equal(
    await page.locator('.segs').getAttribute('data-orientation'),
    'horizontal',
    'the group announces its orientation, which is what the separators key on',
  );

  const out = seg('out');
  await out.click();
  await until('the segment to follow the store back', async () => (await out.getAttribute('aria-pressed')) === 'true');
  assert.equal(await pressed().count(), 1, 'selecting a segment deselects the one it replaced');
  await until('a request carrying kind=out', () => seen.some((u) => u.includes('kind=out')));

  // Roving focus, not activation: the same contract the tabs have, asserted here because a
  // change upstream would otherwise show as a keyboard user silently selecting on arrows.
  await page.locator('.segs [aria-pressed="true"]').focus();
  await page.keyboard.press('ArrowRight');
  const moved = await page.evaluate(() => document.activeElement?.getAttribute('aria-pressed'));
  assert.equal(moved, 'false', 'an arrow moved focus onto an unpressed segment');
  assert.equal(await pressed().innerText(), 'out', 'and nothing was selected');

  // "all" is the empty string on the wire, so this is asserted on the *requests after the
  // click*: the first poll of the page also had no filter, and a check that accepted any
  // such request would pass without the click having done anything.
  const since = seen.length;
  await seg('all').click();
  await until('a request after the click with no kind filter', () =>
    seen.slice(since).some((u) => !u.includes('kind=')),
  );
  page.off('request', note);
});

// 9 — a lease's countdown is a real progressbar. The cell used to be a `span` with an inline
// `width`, and a `width` on an inline box is ignored: the bar had been invisible, to a browser
// as well as to a screen reader. So both halves are asserted — that the value is announced,
// and that the indicator is drawn wide enough to see. `--progress-value` is the primitive's
// own variable, and the indicator's width is the only thing that reads it.
//
// `run.sh`'s fixture has one lease inside a declared block and one outside every block, which
// is the only way this can assert the pair: a lease whose length is not known here must be
// announced as indeterminate rather than given an invented percentage.
await run('a lease’s time left is announced and drawn as the library progressbar', async () => {
  await page.goto(`${BASE}/#leases`);
  await until('both lease bars', async () => ((await page.locator('table.leases [role=progressbar]').count()) === 2 ? true : null));

  const known = page.locator('table.leases [role=progressbar][aria-valuenow]');
  assert.equal(await known.count(), 1, 'exactly the in-block lease has a value');
  const now = Number(await known.getAttribute('aria-valuenow'));
  assert.ok(now >= 0 && now <= 100, `aria-valuenow is a percentage, got ${now}`);
  assert.equal(await known.getAttribute('data-state'), 'loading', 'a known value is not indeterminate');
  assert.match(await known.getAttribute('aria-label'), /lease still to run/, 'and it says what is being counted');

  const painted = await until('the indicator to be actually painted', async () =>
    known.locator('.fill').evaluate((el) => {
      const r = el.getBoundingClientRect();
      return r.width > 2 && r.height > 0 ? r.width : null;
    }),
  );
  const track = await known.evaluate((el) => el.getBoundingClientRect().width);
  assert.ok(painted > track * 0.9, `the bar is ${painted}px of a ${track}px track — the width is not reaching the indicator`);

  const unknown = page.locator('table.leases [role=progressbar][data-state="indeterminate"]');
  assert.equal(await unknown.count(), 1, 'the out-of-block lease is indeterminate');
  assert.equal(await unknown.getAttribute('aria-valuenow'), null, 'and is not given a number the router never knew');
  assert.match(await panelText(), /no block the router was told about/, 'the note says why, in the same words');
});

// 10 — device-supplied strings cannot become markup. The old files needed an esc() because they
// built HTML; the vnode layer escapes text nodes, so a hostile name is a name. This reads the
// real path: the fixture lease file `run.sh` writes carries the hostile hostname, so it is
// parsed by `crates/network-status/src/leases.rs` and rendered by `leases.rs` here, not put on
// the page by the test. The name is one token because dnsmasq's file is whitespace-separated: a
// name with a space in it is two fields to the parser, which is not the thing being checked.
await run('a hostname that is markup renders as text, not as an element', async () => {
  await page.goto(`${BASE}/#leases`);
  const cell = await until('the fixture lease row with the hostile name', async () => {
    const t = await page.locator('table.leases tbody tr td').first().innerText();
    return t.includes('img/onerror') ? t : null;
  });
  assert.equal(await page.locator('img').count(), 0, 'no element was created from the name');
  assert.match(cell, /img\/onerror/, 'the name is shown as the string it is');
  assert.equal(await page.title(), 'network-status', 'nothing in the name was executed');
});

// 11 — the banner: the data still on screen has to be named as last-known, which is the whole
// point of keeping it when a fetch fails.
await run('an unreachable router shows the banner and keeps the data it already had', async () => {
  await page.goto(BASE);
  await until('a header reading the probe', async () => /router up \d/.test(await headerText()));
  const before = await panelText();

  await page.route('**/api/snapshot*', async (route) => route.abort());
  await until('the banner', async () => {
    const t = await page.locator('.banner').innerText();
    return t.includes('Cannot reach the router') ? t : null;
  });
  const banner = await page.locator('.banner').innerText();
  assert.match(banner, /Showing last known data/, 'the banner says what is being shown');
  assert.match(banner, /will retry/, 'and that it is not giving up');
  assert.match(await panelText(), /conntrack entries/, 'and the panel still shows the last good sample');

  await page.unroute('**/api/snapshot*');
  // The next poll succeeds, so the banner is not a latch: it goes away with the error.
  await until('the banner to clear on the next poll', async () => ((await page.locator('.banner').count()) === 0 ? true : null));
  assert.ok(before.length > 0, 'the data was never lost while the router was unreachable');
});

// 12 — the channel, not the table. This check exists because of a real incident: a device was
// live and the page showed a table of lapsed leases for two and a half days, because `install`
// had replaced `/var/lib/dnsmasq/dnsmasq.leases` and dnsmasq went on writing the orphan inode it
// opened at startup. The verdict is the backend's (`stale` in crates/network-status/src/leases.rs);
// what is checked here is that the page shows it — and that a healthy file is shown as freshness
// rather than as silence, because "is this live?" is the first question a lease table answers.
//
// Only the mtime changes. The rows are the same rows, so the panel's numbers cannot be what
// this check is measuring: it is measuring whether the page can tell a quiet network from a
// dead writer, which is the whole reason the backend reports the pair.
await run('a lease file that stopped being written banners as a snapshot, not as a quiet network', async () => {
  const leasesPath = process.env.NS_TEST_LEASES;
  if (!leasesPath) throw new Error('run.sh must export NS_TEST_LEASES for this check');
  await page.goto(`${BASE}/#leases`);

  const healthy = await until('the summary naming how fresh the fixture file is', async () => {
    const t = await panelText();
    return /written \d+m \d+s ago/.test(t) ? t : null;
  });
  assert.equal(await page.locator('.panel-error').count(), 0, 'a file being written is not bannered');
  assert.match(healthy, /10\.3\.2\.99/, 'and the healthy case still shows the lease');

  // Past two lease lengths (the backend's `unwritten` threshold), on a file that has one live row.
  const old = Math.floor(Date.now() / 1000) - 3 * 86400;
  fs.utimesSync(leasesPath, new Date(old * 1000), new Date(old * 1000));

  const bannered = await until('the panel to banner the backend’s verdict', async () => {
    const t = await panelText();
    return t.includes('not live') ? t : null;
  }, 15000);
  assert.match(bannered, /has not been written for longer than two of these leases last/, 'the page translates the reason the backend chose, it does not invent one');
  assert.match(bannered, /not evidence that a device is absent/, 'and says what this table does not prove');
  assert.match(bannered, /written 3d 0h 0m ago/, 'with the age of the last write');
  assert.match(bannered, /lease-reader\.nix/, 'and points at the module that owns the file');
  assert.match(bannered, /10\.3\.2\.99/, 'the rows are still there — the table is not empty, it is old');

  // Put the file back, so a failing check does not leave the fixture stamped as stale for the
  // next run, and so the healthy path is what the suite ends on.
  fs.utimesSync(leasesPath, new Date(), new Date());
});

// 13 — the sheet covers the DOM. Every rule for the interface cards, the table controls, the
// status pill and the issue list was silently doing nothing for nine days after the port,
// because the sheet had been rewritten from scratch and keyed on class names the Rust does not
// emit — `.pill.ok` where the component says `pill good`, `.issues li` where it says
// `.issue.bad`, and no rule at all for `iface`, `ctl`, `legend` or `sw`. Nothing was wrong
// enough to break a check: an unstyled page still renders, so the suite passed on a page with
// no interface cards, no chart legend and a permanently grey "problem detected" pill.
//
// So this check is not about whether it looks good — it is the drift detector for the one way
// this page goes bad quietly: a component emits a class no rule has ever mentioned. It walks
// every tab, and every class token on every element that is currently in the document, and
// refuses any token the stylesheet never names.
await run('every class the components emit has a rule in the sheet', async () => {
  await page.goto(BASE);
  const offenders = {};
  for (const label of ['Overview', 'Uplink', 'Connections', 'DHCP leases', 'Servers', 'Interfaces & issues']) {
    const [t] = await tabsByName(label);
    await t.click();
    await until(`${label} to render`, async () => (await page.locator('[role=tabpanel]:not([hidden]) [class]').count()) > 0);
    const bad = await page.evaluate(() => {
      // Descend, because the sheet grew an `@media` block (the Servers tab's
      // mobile stacking) and a grouping rule carries no `selectorText` of its
      // own: read only the top level and every class used *only* inside the
      // media block would be flagged as styled by nothing while it is styled.
      const collect = (rules) =>
        [...rules].flatMap((r) => (r.selectorText ? [r.selectorText] : []).concat(r.cssRules ? collect(r.cssRules) : []));
      const selectors = [...document.styleSheets].flatMap((s) => {
        try {
          return collect(s.cssRules);
        } catch {
          return [];
        }
      }).join(' , ');
      const missing = new Set();
      for (const el of document.querySelectorAll('[class]')) {
        for (const token of el.classList) {
          if (!selectors.includes('.' + token)) missing.add(token);
        }
      }
      return [...missing];
    });
    if (bad.length) offenders[label] = bad;
  }
  assert.deepEqual(offenders, {}, 'these classes are emitted by a component and styled by nothing');
});

// 13b — the Servers tab.  Its own check because the SPA selects panels by label, not
// position: a tab added to PANELS is one nobody would notice rendering the wrong panel.
//
// The run.sh fixture starts the binary with `--servers testbox=127.0.0.1`, so the endpoint
// answers rather than 404ing, and the row's evidence is the honest shape to drive: the lease
// file holds no `127.0.0.1`, loopback is not conntracked, so what the panel can show is the
// dial it tried and the absence of everything else.
//
// Which *verdict* that turns out to be is deliberately not asserted.  `--status-port 8088`
// dials loopback, and the boxes this suite runs on are the boxes that serve a status
// dashboard on :8088 — so whether the dial answers is a fact about the test box, not about
// the page, exactly the dependence the fixture is built to avoid.  What is checked is that
// the verdict comes from the backend's own set, that the row names the URL it dialled, and
// that the tab's only control is the one `docs/ups-and-fleet-shutdown.md` §8 allows on
// 2026-12-08: a `Wake` button.  A *power*, *restart* or *fleet* control is still forbidden
// and still counted — `load`/`poweroff` are NUT's VITAL commands and the UPS carries this
// box's own load, so the one box a power button here could reach is the box serving the
// page — so the assertion counts buttons that are not `.wake-btn` rather than buttons at
// all, which is what a page that grew a power control would trip.
//
// The button is never pressed.  What the suite drives instead is the refusal: the request
// goes straight to the binary, not through the front door, so no `X-Status-Token` arrives
// and the endpoint must answer 403.  That is the property the whole verb hangs on — a page
// that reaches the binary directly cannot change a box's state — and it costs no packet.
// Same reason the UPS block is only checked for being present and legible: a test box has
// no NUT, and `ups_block` reports that as a named channel rather than as a zero, which is
// the behaviour worth pinning.
await run('the servers tab shows the evidence, its one wake button, and no power control', async () => {
  const [servers] = await tabsByName('Servers');
  await servers.click();
  const row = await until('a server row', async () => {
    const t = await panelText();
    return /testbox/.test(t) ? t : null;
  });
  assert.match(row, /127\.0\.0\.1/, 'the row shows the address the router was told');
  assert.match(
    row,
    /http:\/\/127\.0\.0\.1:8088\/api\/status/,
    'the row names the URL it dialled: a verdict with no address behind it is a guess',
  );
  assert.match(
    row,
    /\b(answered|seen|unreachable|dark|quiet|unknown)\b/i,
    'the verdict is one of the six the backend renders, not a word the panel invented',
  );
  assert.match(row, /no lease/i, 'a box with no lease says so, rather than being silent');
  // The contact column answers either way, but *which* answer is a fact about the box the
  // suite runs on: `/proc/net/nf_conntrack` is world-readable, so on a box that is tracking
  // loopback the SPA's own polls are traffic.  Both answers are correct; a blank is not.
  assert.match(row, /never|\bago\b/i, 'and the contact column answers, present or not')
  // The health column.  Which tone the cell shows is a fact about the test
  // box — node_exporter may or may not be listening on loopback :9100 — so
  // the suite accepts the cell answering *either* way and pins only the
  // contract: the table grew the column, the cell answers with one of the
  // closed tone list, and the two sparklines are drawn.  `unreadable` is as
  // honest an answer as `ok`; a blank cell is the only wrong one.
  assert.match(row, /health/i, 'the table grew a Health column');
  assert.match(
    row,
    /\b(ok|warn|unreadable|no-route|pending|off)\b/i,
    'the health cell answers with one of the tones the backend renders',
  );
  const panel0 = page.locator('[role=tabpanel]:not([hidden])');
  assert.equal(
    await panel0.locator('table.conn thead th').count(),
    9,
    'Server, Address, Verdict, Health, Dial, Lease left, Handout, Contact, Wake — one column added, none lost',
  );
  await until('the two health sparklines on the row', async () =>
    (await panel0.locator('canvas.health-spark').count()) === 2 ? true : null,
  );

  // `h2` is upper-cased by the sheet and innerText returns the rendered text, so these are
  // matched case-insensitively rather than exactly as typed in the Rust.
  assert.match(row, /not any server/i, 'the UPS is its own block, not a per-server verdict');
  assert.match(row, /killpower/i, "and the block carries NUT's decision — the only intervention window there is");

  // The affordance itself: one button on the row whose `--wake` pair the fixture gave,
  // printing the MAC the packet will carry — the same string the journal will name.
  const panel = page.locator('[role=tabpanel]:not([hidden])');
  const wakeButtons = panel.locator('.wake-btn');
  assert.equal(await wakeButtons.count(), 1, 'exactly one wake button, on the row with a --wake row');
  assert.match(row, /aa:bb:cc:dd:ee:ff/, 'the row prints the MAC from --wake, so the press is not opaque');

  // And the gate: the suite talks to the binary directly, so no `X-Status-Token` reaches
  // it, and the write verb must refuse rather than send.  A 200 here would mean any page
  // on the LAN that can reach the port can wake a server.
  const gate = await page.evaluate(async () => {
    const r = await fetch('/api/wake/testbox', { method: 'POST' });
    return { status: r.status, body: await r.text() };
  });
  assert.equal(gate.status, 403, `POST /api/wake without the door's header must 403, got ${gate.status}: ${gate.body}`);
  assert.match(gate.body, /X-Status-Token/, `and say which credential is missing: ${gate.body}`);

  // The verb is not reachable by a GET, either — no link, `<img src>` or prefetch
  // can press it.  What a GET answers is the SPA shell (the table's rule for every
  // unmatched GET, which is how `#leases` survives a reload), so what is pinned is
  // that the answer is HTML rather than the endpoint's JSON — the handler was not
  // reached, and no packet was considered.
  const get = await page.evaluate(async () => {
    const r = await fetch('/api/wake/testbox');
    return { status: r.status, type: r.headers.get('content-type') || '', body: await r.text() };
  });
  assert.match(get.type, /text\/html/, `GET /api/wake must not reach the wake handler: ${get.type} ${get.body}`);
  assert.ok(!get.body.includes('"ok"'), `GET /api/wake returned the endpoint's body: ${get.body}`);

  // The rule §8 still holds: no power, restart or fleet control.  Buttons that are not
  // the wake one are what would trip this.
  const controls = await page.evaluate(() =>
    [...document.querySelectorAll('[role=tabpanel]:not([hidden]) button, [role=tabpanel]:not([hidden]) input[type=button], [role=tabpanel]:not([hidden]) form')]
      .filter((e) => !e.classList.contains('wake-btn')).length,
  );
  assert.equal(controls, 0, 'the Servers tab offers no power, restart or fleet control (§8)');
});

// 13c — every table screen at phone width.  A table that scrolls sideways through
// nine columns is not a format, it is a maze, so the sheet's `@media` block
// restacks each row of a `table.conn.stack` into a labelled card, and every table
// screen carries the class (connections, leases, servers, and the uplink's three).
// What is pinned is the restack's facts, per tab: the column header is gone, every
// data cell has come back with its column's name from `data-col` (a `::before`
// carrying it), the empty state spans the card, and the page does not scroll
// sideways — a phone that has to pan across nine columns has not been given a
// format.  One labelled cell must exist *across* the four screens, because a
// table with no rows proves nothing: the connection table is honestly empty on a
// box that will not let the test account read `/proc/net/nf_conntrack`, while the
// lease, server and wan fixtures guarantee rows on the other three.  The viewport
// is reset afterwards, because the painted check below asserts page width against
// the viewport it runs in.
await run('every table restacks into labelled cards at phone width', async () => {
  await page.setViewportSize({ width: 390, height: 844 });
  let labelledTotal = 0;
  for (const label of ['Uplink', 'Connections', 'DHCP leases', 'Servers']) {
    const [tab] = await tabsByName(label);
    await tab.click();
    const shape = await until(`${label} at 390px`, async () =>
      page.evaluate(() => {
        const panel = document.querySelector('[role=tabpanel]:not([hidden])');
        const tables = [...panel.querySelectorAll('table.conn.stack')];
        if (!tables.length) return null;
        const problems = [];
        let labelled = 0;
        for (const t of tables) {
          if (getComputedStyle(t.querySelector('thead')).display !== 'none') {
            problems.push('a table kept its column header — the card must name its own fields');
          }
          for (const td of t.querySelectorAll('tbody td')) {
            if (td.hasAttribute('colspan')) {
              // The empty state spans the card and has no column name to return.
              if (getComputedStyle(td).display !== 'block') problems.push('the empty state does not span the card');
              continue;
            }
            const col = td.dataset.col;
            if (!col) {
              problems.push('a cell has no data-col');
              continue;
            }
            const content = getComputedStyle(td, '::before').content;
            if (!content || !content.includes(col)) {
              problems.push(`the "${col}" cell is not labelled from its data-col`);
            } else {
              labelled += 1;
            }
          }
        }
        return { problems, labelled, scroll: document.documentElement.scrollWidth, view: window.innerWidth };
      }));
    assert.deepEqual(shape.problems, [], `${label}: the restack is wrong`);
    labelledTotal += shape.labelled;
    assert.ok(shape.scroll <= shape.view + 2, `${label}: the page is ${shape.scroll}px wide in a ${shape.view}px viewport — the stacked rows must fit the phone`);
  }
  assert.ok(labelledTotal > 0, 'no table restacked into a labelled card — the fixture rows proved nothing');
  await page.setViewportSize({ width: 1280, height: 720 });
});

// 14 — the rules *apply*. The guard above proves a selector exists; it cannot prove the declaration
// it carries has any effect, and three of the nine-day faults were exactly that: a `width` on
// an inline element (ignored), a zero-sized `span` used as a status dot (invisible), and a
// legend swatch with a colour and no box. So this check reads computed styles rather than the
// DOM: the card is not the page background, the dot has an area, the swatch has a width, the
// pill is coloured and tinted, the pressed segment differs from its neighbours, and a `select`
// is light-on-dark because `appearance: none` did its job. Each assertion is a *relation*
// (differs from / lighter than), not a hex, so the palette may be re-tuned without touching
// the suite. Note which tab each part runs on: the interface cards are on the overview, the
// legend swatch is in the bandwidth card on "Interfaces & issues".
await run('the page is painted: cards, dots, swatches, pill, segments and selects have their styles', async () => {
  await page.goto(BASE);
  const [overview] = await tabsByName('Overview');
  await overview.click();
  await until('an interface card with a status dot', async () =>
    ((await page.locator('.iface').count()) > 0 && (await page.locator('.iface .dot').count()) > 0 ? true : null));

  const cards = await page.evaluate(() => {
    const cs = (el) => getComputedStyle(el);
    const card = document.querySelector('.iface');
    const dot = document.querySelector('.iface .dot');
    const pill = document.querySelector('header .pill');
    const dr = dot.getBoundingClientRect();
    return {
      body: cs(document.body).backgroundColor,
      card: cs(card).backgroundColor,
      border: `${cs(card).borderTopWidth} ${cs(card).borderTopStyle}`,
      dot: { w: dr.width, h: dr.height, bg: cs(dot).backgroundColor },
      pill: { color: cs(pill).color, bg: cs(pill).backgroundColor, text: pill.innerText },
    };
  });
  assert.notEqual(cards.card, cards.body, 'an interface card is a card, not text on the page background');
  assert.match(cards.border, /1px solid/, 'with a border');
  assert.ok(cards.dot.w >= 6 && cards.dot.h >= 6, `the status dot is ${cards.dot.w}×${cards.dot.h}px — this page's dots were invisible`);
  assert.notEqual(cards.dot.bg, 'rgba(0, 0, 0, 0)', 'and it has a colour');
  assert.notEqual(cards.pill.color, 'rgb(139, 152, 165)', `the status pill (“${cards.pill.text}”) is still the muted colour, so a problem and all good look the same`);
  assert.notEqual(cards.pill.bg, 'rgba(0, 0, 0, 0)', 'and it is tinted, not just coloured');

  // The bandwidth card is on "Interfaces & issues", not the overview: the swatch that used to
  // render as a zero-width inline span is in that one's legend.
  const [network] = await tabsByName('Interfaces & issues');
  await network.click();
  await until('the bandwidth legend', async () => ((await page.locator('.legend .sw').count()) > 0 ? true : null));
  const sw = await page.locator('.legend .sw').first().evaluate((el) => {
    const r = el.getBoundingClientRect();
    return { w: r.width, h: r.height };
  });
  assert.ok(sw.w >= 8 && sw.h >= 8, `the legend swatch is ${sw.w}×${sw.h}px — an invisible swatch made the legend unreadable`);

  const [connections] = await tabsByName('Connections');
  await connections.click();
  await until('the connections controls', async () => ((await page.locator('.segs [data-state]').count()) >= 5 ? true : null));
  const controls = await page.evaluate(() => {
    const on = document.querySelector('.segs [aria-pressed="true"]');
    const off = [...document.querySelectorAll('.segs [data-state]')].find((e) => e.getAttribute('aria-pressed') === 'false');
    const sel = document.querySelector('select');
    const cs = (el) => getComputedStyle(el);
    return {
      on: cs(on).backgroundColor,
      off: cs(off).backgroundColor,
      selColor: cs(sel).color,
      selBg: cs(sel).backgroundColor,
      scroll: document.documentElement.scrollWidth,
      view: window.innerWidth,
    };
  });
  assert.notEqual(controls.on, controls.off, 'the pressed segment is distinguishable from its neighbours');
  // A native select that escaped `appearance: none` comes back as the OS's white box with
  // black text, which was the loudest thing on the old page; light-on-dark is the property,
  // not any particular colour, so the palette can move.
  const l = (c) => {
    const m = c.match(/\d+(?:\.\d+)?/g) || [];
    return (0.2126 * +m[0] + 0.7152 * +m[1] + 0.0722 * +m[2]) / 255;
  };
  assert.ok(l(controls.selColor) > l(controls.selBg), `the select is ${controls.selColor} on ${controls.selBg} — it should be light on dark`);
  assert.ok(controls.scroll <= controls.view + 2, `the page is ${controls.scroll}px wide in a ${controls.view}px viewport — a wide table must scroll in its own container`);
});

await browser.close();

if (process.exitCode) {
  console.error('\nsuite failed');
} else {
  console.log('\nall checks passed');
}
