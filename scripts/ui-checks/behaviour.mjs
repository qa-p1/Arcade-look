// Behaviour lock for the preview window: the Escape ladder, the help dialog and the error toast, run against the
// built UI with the native IPC fixture (mock.js). A test marked `known` pins an audit finding that is not fixed yet:
// it must fail, and a known test that passes fails the run, so the marker is removed with the fix.
import { fileURLToPath } from 'node:url';
import assert from 'node:assert/strict';
import { createServer } from 'node:http';
import { readFileSync, existsSync, statSync } from 'node:fs';
import { resolve, extname, join } from 'node:path';
import { chromium } from 'playwright';

const root = resolve(fileURLToPath(new URL('../..', import.meta.url)));
const dist = join(root, 'dist');
const types = { '.html': 'text/html', '.js': 'text/javascript', '.css': 'text/css', '.woff2': 'font/woff2', '.svg': 'image/svg+xml', '.png': 'image/png' };
const server = createServer((req, res) => {
  let path = join(dist, new URL(req.url, 'http://localhost').pathname);
  if (!existsSync(path) || statSync(path).isDirectory()) path = join(dist, 'index.html');
  res.writeHead(200, { 'content-type': types[extname(path)] ?? 'application/octet-stream' });
  res.end(readFileSync(path));
});
await new Promise((done) => server.listen(0, '127.0.0.1', done));
const url = `http://127.0.0.1:${server.address().port}`;
const browser = await chromium.launch({ headless: true, executablePath: process.env.PLAYWRIGHT_CHROMIUM || undefined, args: ['--no-sandbox'] });
const mock = readFileSync(join(root, 'scripts/ui-checks/mock.js'), 'utf8');

const offer = { app: 'arcade.box', action: 'pipeline', title: 'Open in Box', reason: null, outbound: false, pdfPage: false };

async function open(page, { actions = [], linkAvailable = true, viewport } = {}) {
  if (viewport) await page.setViewportSize(viewport);
  await page.addInitScript(mock);
  await page.addInitScript(([a, l]) => { window.__mock.actions = a; window.__mock.linkAvailable = l; }, [actions, linkAvailable]);
  await page.goto(url);
  await page.getByRole('heading', { name: 'Getting started', exact: true }).waitFor();
  await page.evaluate(() => document.activeElement?.blur());
}
const hidden = (page) => page.evaluate(() => window.__mock.calls.filter(([name]) => name === 'hide_window').length);
const infoOpen = (page) => page.evaluate(() => document.querySelector('.app, #app, body > div')?.classList.contains('info-open') || document.querySelector('.info-open') !== null);
const menuOpen = (page) => page.locator('.arcade-menu').isVisible();
async function settle(page) { await page.waitForTimeout(150); }

const tests = [];
const test = (name, fn, known = null) => tests.push({ name, fn, known });

test('Escape closes the preview from the plain view', async (page) => {
  await open(page);
  await page.keyboard.press('Escape');
  await page.waitForFunction(() => window.__mock.calls.some(([n]) => n === 'hide_window'));
});

test('Space closes the preview', async (page) => {
  await open(page);
  await page.keyboard.press('Space');
  await page.waitForFunction(() => window.__mock.calls.some(([n]) => n === 'hide_window'));
});

test('Escape closes the help dialog and keeps the preview', async (page) => {
  await open(page);
  await page.keyboard.press('?');
  await page.locator('.dialog.help').waitFor();
  await page.keyboard.press('Escape');
  await settle(page);
  assert.equal(await page.locator('.dialog.help').count(), 0);
  assert.equal(await hidden(page), 0, 'Escape in the help dialog closed the preview');
  await page.keyboard.press('Escape');
  await page.waitForFunction(() => window.__mock.calls.some(([n]) => n === 'hide_window'));
});

test('Escape closes the actions menu and keeps the preview', async (page) => {
  await open(page, { actions: [offer] });
  await page.keyboard.press('a');
  await page.locator('.arcade-menu').waitFor({ state: 'visible' });
  await page.keyboard.press('Escape');
  await settle(page);
  assert.equal(await menuOpen(page), false);
  assert.equal(await hidden(page), 0, 'Escape in the menu closed the preview');
});

test('RD-LOOK-1: Escape after the actions menu closed still steps back', async (page) => {
  await open(page, { actions: [offer] });
  await page.keyboard.press('a');
  await page.locator('.arcade-menu').waitFor({ state: 'visible' });
  await page.keyboard.press('Escape');
  await settle(page);
  await page.keyboard.press('Escape');
  await page.waitForFunction(() => window.__mock.calls.some(([n]) => n === 'hide_window'), null, { timeout: 1500 });
});

test('RD-LOOK-1: fullscreen can be left after the actions menu was used', async (page) => {
  await open(page, { actions: [offer] });
  await page.keyboard.press('a');
  await page.locator('.arcade-menu').waitFor({ state: 'visible' });
  await page.keyboard.press('Escape');
  await page.keyboard.press('f');
  await page.waitForFunction(() => window.__mock.fullscreen === true);
  await page.keyboard.press('Escape');
  await page.waitForFunction(() => window.__mock.fullscreen === false, null, { timeout: 1500 });
  assert.equal(await hidden(page), 0, 'leaving fullscreen closed the preview');
});

test('LK-10: Escape closes the Info panel before the preview', async (page) => {
  await open(page);
  await page.keyboard.press('i');
  await settle(page);
  assert.equal(await infoOpen(page), true, 'I did not open the Info panel');
  await page.keyboard.press('Escape');
  await settle(page);
  assert.equal(await hidden(page), 0, 'Escape with Info open closed the whole preview');
  assert.equal(await infoOpen(page), false, 'Escape left the Info panel open');
  await page.keyboard.press('Escape');
  await page.waitForFunction(() => window.__mock.calls.some(([n]) => n === 'hide_window'));
});

test('Escape ladder: menu, Info, fullscreen, close', async (page) => {
  await open(page, { actions: [offer] });
  await page.keyboard.press('a');
  await page.locator('.arcade-menu').waitFor({ state: 'visible' });
  await page.keyboard.press('i');
  await page.keyboard.press('f');
  await page.waitForFunction(() => window.__mock.fullscreen === true);
  await page.locator('.arcade-menu').waitFor({ state: 'visible' });
  const state = async () => ({ menu: await menuOpen(page), info: await infoOpen(page), fullscreen: await page.evaluate(() => window.__mock.fullscreen), closed: await hidden(page) });
  assert.deepEqual(await state(), { menu: true, info: true, fullscreen: true, closed: 0 });
  const steps = [
    { menu: false, info: true, fullscreen: true, closed: 0 },
    { menu: false, info: false, fullscreen: true, closed: 0 },
    { menu: false, info: false, fullscreen: false, closed: 0 },
    { menu: false, info: false, fullscreen: false, closed: 1 },
  ];
  for (const [index, expected] of steps.entries()) {
    await page.keyboard.press('Escape');
    await page.waitForTimeout(250);
    assert.deepEqual(await state(), expected, `after Escape ${index + 1}`);
  }
});

for (const [width, height] of [[1040, 720], [720, 520]]) {
  test(`LK-2: the shortcuts dialog fits ${width}x${height} and its Close button is reachable`, async (page) => {
    await open(page, { viewport: { width, height } });
    await page.keyboard.press('?');
    await page.locator('.dialog.help').waitFor();
    const fit = await page.evaluate(() => {
      const dialog = document.querySelector('.dialog.help').getBoundingClientRect();
      const close = [...document.querySelectorAll('.dialog.help button')].find((b) => b.textContent.trim() === 'Close').getBoundingClientRect();
      const grid = document.querySelector('.dialog.help .help-grid');
      const scrolls = ['auto', 'scroll'].includes(getComputedStyle(grid).overflowY) || ['auto', 'scroll'].includes(getComputedStyle(document.querySelector('.dialog.help')).overflowY);
      const overflowing = grid.scrollHeight > grid.clientHeight + 1 || document.querySelector('.dialog.help').scrollHeight > document.querySelector('.dialog.help').clientHeight + 1;
      return { top: dialog.top, bottom: dialog.bottom, closeTop: close.top, closeBottom: close.bottom, height: innerHeight, scrolls, overflowing };
    });
    assert.ok(fit.top >= 0 && fit.bottom <= fit.height, `dialog leaves the window: ${JSON.stringify(fit)}`);
    assert.ok(fit.closeTop >= fit.top && fit.closeBottom <= fit.bottom, `Close button is outside the card: ${JSON.stringify(fit)}`);
    if (fit.overflowing) assert.ok(fit.scrolls, `rows overflow and cannot scroll: ${JSON.stringify(fit)}`);
    const rows = await page.locator('.dialog.help .key-row').evaluateAll((els) => els.map((el) => { const r = el.getBoundingClientRect(); const d = document.querySelector('.dialog.help').getBoundingClientRect(); return r.bottom <= d.bottom + 1; }));
    const visible = rows.filter(Boolean).length;
    assert.ok(visible === rows.length || fit.scrolls, 'rows are outside the card with no way to scroll');
  });
}

test('the shortcuts dialog is modal: focus starts in it, Tab stays in it and returns when it closes', async (page) => {
  await open(page);
  const before = await page.evaluate(() => document.activeElement?.outerHTML.slice(0, 80) ?? null);
  await page.keyboard.press('?');
  await page.locator('.dialog.help').waitFor();
  assert.equal(await page.locator('.dialog.help').getAttribute('aria-modal'), 'true');
  const inside = () => page.evaluate(() => !!document.activeElement?.closest('.dialog.help'));
  assert.ok(await inside(), 'focus did not move into the dialog');
  for (const key of ['Tab', 'Tab', 'Tab', 'Shift+Tab', 'Shift+Tab', 'Shift+Tab']) {
    await page.keyboard.press(key);
    assert.ok(await inside(), `${key} left the dialog`);
  }
  await page.keyboard.press('Escape');
  await page.locator('.dialog.help').waitFor({ state: 'detached' });
  assert.equal(await page.evaluate(() => document.activeElement?.outerHTML.slice(0, 80) ?? null), before, 'focus did not return');
});

test('LK-2: the shortcut list names each key once and covers M, comma, period and the 3D group', async (page) => {
  await open(page);
  await page.keyboard.press('?');
  await page.locator('.dialog.help').waitFor();
  const rows = await page.locator('.dialog.help .key-row').evaluateAll((els) => els.map((el) => [el.querySelector('kbd').textContent.trim(), el.querySelector('span').textContent.trim()]));
  const keys = rows.map(([key]) => key);
  assert.ok(keys.includes('M'), 'M (mute) is not listed');
  assert.ok(keys.some((k) => k.includes(',')), 'the speed keys are not listed');
  const headings = await page.locator('.dialog.help h3').allTextContents();
  assert.ok(headings.includes('3D models'));
  const plainA = rows.filter(([key]) => /^A$|^A \//.test(key));
  assert.equal(plainA.length, 1, `A is listed ${plainA.length} times: ${JSON.stringify(plainA)}`);
});

test('LK-1: an error toast goes away on its own', async (page) => {
  await page.clock.install();
  await open(page);
  await page.evaluate(() => window.__mock.fail.push('open_default'));
  await page.keyboard.press('Enter');
  await page.locator('.toast, #toast, [class*=toast]').first().waitFor({ state: 'visible' });
  const toast = page.getByText("Couldn't finish the action", { exact: false });
  await toast.waitFor({ state: 'visible' });
  await page.clock.fastForward(20000);
  assert.equal(await toast.isVisible(), false, 'the error toast is still shown after 20 s');
});

test('LK-1: an error toast does not carry over to the next file', async (page) => {
  await open(page);
  await page.evaluate(() => window.__mock.fail.push('open_default'));
  await page.keyboard.press('Enter');
  const toast = page.getByText("Couldn't finish the action", { exact: false });
  await toast.waitFor({ state: 'visible' });
  await page.evaluate(() => window.__mock.send('open', '/fixtures/other.md'));
  await settle(page);
  assert.equal(await toast.isVisible(), false, 'the old error is shown on the new file');
});

test('Actions (A) with no peers says so', async (page) => {
  await open(page, { linkAvailable: false });
  await page.keyboard.press('a');
  await page.getByText('No connected apps can take this file').waitFor({ state: 'visible', timeout: 1500 });
});

async function preview(page, patch) {
  await page.evaluate((p) => { window.__mock.inspectPatch = p; window.__mock.send('open', '/fixtures/' + p.name); }, patch);
}

test('LK-3: an unreadable file says why, with no hex dump', async (page) => {
  await open(page);
  await preview(page, { name: 'noperm.txt', ext: 'txt', kind: 'text', format: 'text', size: 7, problem: 'Permission denied.' });
  await page.locator('.info-error', { hasText: 'Permission denied.' }).waitFor({ state: 'visible' });
  assert.equal(await page.locator('.hex-scroll').count(), 0, 'a hex dump is shown');
  assert.equal(await page.getByText("Couldn't render a rich preview", { exact: false }).count(), 0);
});

test('LK-3: a broken link names its target', async (page) => {
  await open(page);
  await preview(page, { name: 'broken.lnk', ext: 'lnk', kind: 'text', format: 'text', size: 8, symlink: 'nonexist', problem: 'Broken link to nonexist.' });
  await page.locator('.info-error', { hasText: 'Broken link to nonexist.' }).waitFor({ state: 'visible' });
  assert.equal(await page.locator('.hex-scroll').count(), 0, 'a hex dump is shown');
});

test('LK-11: an image with no decoder here says so, with no hex dump', async (page) => {
  await open(page);
  await preview(page, { name: 'photo.heic', ext: 'heic', kind: 'image', format: 'heic', size: 4000, mime: 'image/heic' });
  await page.locator('.info-error', { hasText: "This HEIC image can't be decoded on this system." }).waitFor({ state: 'visible' });
  assert.equal(await page.locator('.hex-scroll').count(), 0, 'a hex dump is shown');
  const logged = await page.evaluate(() => window.__mock.calls.filter(([n, a]) => n === 'log' && a.level === 'warn').map(([, a]) => a.message));
  assert.ok(logged.some((m) => m.includes('heic') && !m.includes('/fixtures/')), `no path-free warning was logged: ${JSON.stringify(logged)}`);
});

test('LK-9: Settings shows labelled sections and leaves updates to Tools', async (page) => {
  await page.setViewportSize({ width: 800, height: 520 });
  await page.addInitScript(mock);
  await page.goto(url + '/?settings');
  await page.getByRole('tab', { name: 'About', exact: true }).waitFor();
  const labels = await page.locator('.tab-button .label').evaluateAll((els) => els.map((el) => el.getClientRects().length > 0));
  assert.ok(labels.length > 0 && labels.every(Boolean), 'the sidebar shows icons without labels');
  assert.equal(await page.locator('.tab-button[title]').count(), 0, 'tabs still carry native tooltips');
  await page.getByRole('tab', { name: 'About', exact: true }).click();
  await page.getByText('Updates are managed by Arcade Tools').waitFor();
  assert.equal(await page.getByText('Check for updates').count(), 0);
});

test('File manager: a Files that predates the setup gets a Restart Files button', async (page) => {
  await page.addInitScript(mock);
  await page.goto(url + '/?settings');
  await page.getByRole('tab', { name: 'File manager', exact: true }).click();
  await page.getByText('GNOME Files was already open', { exact: false }).waitFor();
  await page.getByRole('button', { name: 'Restart Files', exact: true }).click();
  await page.waitForFunction(() => window.__mock.calls.some(([n]) => n === 'restart_files'));
  await page.getByText('GNOME Files was already open', { exact: false }).waitFor({ state: 'detached' });
  await page.getByRole('button', { name: 'Set up file manager integration' }).waitFor();
});

test('LK-4: counts are singular for one and an empty file says so', async (page) => {
  await open(page);
  await preview(page, { name: 'one.bin', ext: 'bin', kind: 'binary', format: 'binary', size: 10, mime: 'application/octet-stream' });
  await page.getByText('1 row of 16 bytes', { exact: false }).first().waitFor({ state: 'visible' });
  await preview(page, { name: 'empty.txt', ext: 'txt', kind: 'text', format: 'text', size: 0, mime: 'text/plain' });
  await page.getByText('Empty file', { exact: false }).first().waitFor({ state: 'visible' });
  assert.equal(await page.getByText('1 line', { exact: false }).count(), 0, 'an empty file claims a line');
});

// Quick Look feel: arrows move through the folder in the same window, Space hides before anything is torn down,
// the window enters with the shared motion (160 ms, scale 0.97) once per showing, and reduced motion turns it off.
const navigations = (page) => page.evaluate(() => window.__mock.calls.filter(([n]) => n === 'navigate_external').map(([, a]) => a.delta));
const image = { name: 'photo.png', ext: 'png', kind: 'image', format: 'png', size: 4000, mime: 'image/png' };

test('Up and Down step through images like Left and Right', async (page) => {
  await open(page);
  await preview(page, image);
  await settle(page);
  for (const key of ['ArrowDown', 'ArrowUp', 'ArrowRight', 'ArrowLeft']) await page.keyboard.press(key);
  await settle(page);
  assert.deepEqual(await navigations(page), [1, -1, 1, -1]);
});

test('Up and Down keep scrolling a document; Left and Right still change file', async (page) => {
  await open(page);
  await page.keyboard.press('ArrowDown');
  await page.keyboard.press('ArrowUp');
  await settle(page);
  assert.deepEqual(await navigations(page), [], 'Up/Down left a scrolling document');
  await page.keyboard.press('ArrowRight');
  await settle(page);
  assert.deepEqual(await navigations(page), [1]);
});

test('Arrowing to the next file reuses the window: no second entrance, no hide', async (page) => {
  await page.addInitScript(() => {
    window.__entrances = [];
    const animate = Element.prototype.animate;
    Element.prototype.animate = function (frames, options) {
      if (this.id === 'app') window.__entrances.push(options);
      return animate.call(this, frames, options);
    };
  });
  await open(page);
  await page.evaluate(() => {
    window.__mock.neighbor = ({ delta }) => (delta === 1 ? '/fixtures/next.md' : null);
    window.__mock.inspectPatch = { name: 'next.md' };
  });
  await settle(page);
  const entrances = await page.evaluate(() => window.__entrances.length);
  await page.keyboard.press('ArrowRight');
  await page.waitForFunction(() => document.title.startsWith('next.md'));
  assert.equal(await page.evaluate(() => window.__entrances.length), entrances, 'switching files animated the window again');
  assert.equal(await hidden(page), 0, 'switching files hid the window');
});

test('The preview enters with the shared motion once per showing', async (page) => {
  await page.addInitScript(() => {
    window.__entrances = [];
    const animate = Element.prototype.animate;
    Element.prototype.animate = function (frames, options) {
      if (this.id === 'app') window.__entrances.push({ frames, options });
      return animate.call(this, frames, options);
    };
  });
  await open(page);
  const entrances = await page.evaluate(() => window.__entrances);
  assert.equal(entrances.length, 1, `expected one entrance, got ${JSON.stringify(entrances)}`);
  const [{ frames, options }] = entrances;
  assert.equal(options.duration, 160);
  assert.equal(options.easing, 'cubic-bezier(0.23, 1, 0.32, 1)');
  assert.equal(frames[0].opacity, 0);
  assert.equal(frames[0].transform, 'scale(0.97)');
  await page.keyboard.press('Space');
  await page.waitForFunction(() => window.__mock.calls.some(([n]) => n === 'hide_window'));
  await page.evaluate(() => window.__mock.send('hidden', null));
  await page.evaluate(() => window.__mock.send('open', '/fixtures/again.md'));
  await page.waitForFunction(() => window.__entrances.length === 2);
});

test('Reduced motion: the preview appears with no entrance animation', async (page) => {
  await page.emulateMedia({ reducedMotion: 'reduce' });
  await page.addInitScript(() => {
    window.__entrances = 0;
    const animate = Element.prototype.animate;
    Element.prototype.animate = function (...args) {
      if (this.id === 'app') window.__entrances++;
      return animate.apply(this, args);
    };
  });
  await open(page);
  assert.equal(await page.evaluate(() => window.__entrances), 0);
});

test('Space hides the window before the preview is torn down', async (page) => {
  await open(page);
  await page.evaluate(() => {
    const invoke = window.__TAURI_INTERNALS__.invoke;
    window.__TAURI_INTERNALS__.invoke = function (command, args) {
      if (command === 'hide_window') window.__stageAtHide = document.querySelector('.stage').childElementCount;
      return invoke.call(this, command, args);
    };
  });
  await page.keyboard.press('Space');
  await page.waitForFunction(() => window.__stageAtHide !== undefined);
  assert.ok(await page.evaluate(() => window.__stageAtHide) > 0, 'the preview was cleared while the window was still on screen');
  await page.waitForFunction(() => document.querySelector('.stage').childElementCount === 0);
});

// Action bar: Send to Box and Add to Shelf come from Link's offers (the owner apps' own verbs) and show only when
// those apps are installed and take this file; the menu stays Link's capped list.
const boxOpen = { app: 'arcade.box', action: 'box.open', title: 'More in Arcade Box…', reason: null, outbound: false, pdfPage: false, menu: false };
const shelfAdd = { app: 'arcade.shelf', action: 'shelf.add', title: 'Add to Shelf', reason: null, outbound: false, pdfPage: false, menu: true };

test('Action bar: Send to Box and Add to Shelf hand the file to their apps', async (page) => {
  await open(page, { actions: [offer, shelfAdd, boxOpen] });
  const send = page.getByRole('button', { name: 'Send to Box', exact: true });
  const add = page.getByRole('button', { name: 'Add to Shelf', exact: true });
  await send.waitFor({ state: 'visible' });
  await add.waitFor({ state: 'visible' });
  await page.evaluate(() => { window.__mock.invokeResult = { outputs: [], message: 'Added to Shelf' }; });
  await add.click();
  await page.waitForFunction(() => window.__mock.calls.some(([n]) => n === 'link_invoke'));
  const call = await page.evaluate(() => window.__mock.calls.find(([n]) => n === 'link_invoke')[1]);
  assert.equal(call.appId, 'arcade.shelf');
  assert.equal(call.actionId, 'shelf.add');
  await page.locator('.toast').getByText('Added to Shelf').waitFor({ state: 'visible' });
  await send.click();
  await page.waitForFunction(() => window.__mock.calls.filter(([n]) => n === 'link_invoke').length === 2);
  const second = await page.evaluate(() => window.__mock.calls.filter(([n]) => n === 'link_invoke')[1][1]);
  assert.deepEqual([second.appId, second.actionId], ['arcade.box', 'box.open']);
  // The menu keeps Link's list: an offer kept only for the bar is not added to it.
  await page.keyboard.press('a');
  await page.locator('.arcade-menu').waitFor({ state: 'visible' });
  const titles = await page.locator('.arcade-menu .arcade-offer-title').allTextContents();
  assert.deepEqual(titles, ['Open in Box', 'Add to Shelf']);
});

test('Action bar: no Box or Shelf buttons when they are not installed or cannot take the file', async (page) => {
  await open(page, { actions: [offer, { ...shelfAdd, reason: 'Too large for Arcade Shelf' }] });
  await page.locator('.arcade-actions').waitFor({ state: 'attached' });
  await settle(page);
  assert.equal(await page.getByRole('button', { name: 'Send to Box', exact: true }).count(), 0);
  assert.equal(await page.getByRole('button', { name: 'Add to Shelf', exact: true }).count(), 0);
});

const sounds = (page) => page.evaluate(() => window.__mock.calls.filter(([name]) => name === 'sound_moment').map(([, a]) => a.moment));

test('Sounds: stepping to the next file reports one step', async (page) => {
  await open(page);
  await page.evaluate(() => {
    window.__mock.neighbor = ({ delta }) => (delta === 1 ? '/fixtures/next.md' : null);
    window.__mock.inspectPatch = { name: 'next.md' };
  });
  await settle(page);
  const before = (await sounds(page)).length;
  await page.keyboard.press('ArrowRight');
  await page.waitForFunction(() => document.title.startsWith('next.md'));
  await settle(page);
  assert.deepEqual((await sounds(page)).slice(before), ['next']);
});

test('Sounds: a file only the info card can show reports a failure, not a step', async (page) => {
  await open(page);
  await preview(page, { name: 'noperm.txt', ext: 'txt', kind: 'text', format: 'text', size: 7, problem: 'Permission denied.' });
  await page.locator('.info-error', { hasText: 'Permission denied.' }).waitFor({ state: 'visible' });
  await settle(page);
  assert.deepEqual(await sounds(page), ['fail']);
});

let failures = 0;
for (const { name, fn, known } of tests) {
  const page = await browser.newPage({ viewport: { width: 1040, height: 720 } });
  let error = null;
  try { await fn(page); } catch (e) { error = e; }
  await page.close();
  if (known && !error) { failures++; console.error(`FAIL ${name}: marked known (${known}) but it passes; remove the marker`); }
  else if (known) console.log(`known ${known}: ${name}\n    fails with: ${String(error.message).split("\n")[0].slice(0, 220)}`);
  else if (error) { failures++; console.error(`FAIL ${name}: ${error.message}`); }
  else console.log(`pass ${name}`);
}
await browser.close();
server.close();
if (failures) process.exit(1);
console.log('behaviour checks done');
