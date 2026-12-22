// Collapsing the main pane: window shrinks to the project navigation and comes
// back, state persists, and running terminals are never resized by it.
//
//   node .claude/skills/run-claudex/main-pane-toggle-test.mjs
//
// Uses a throwaway --user-data-dir, so it never touches the real database.
import { _electron as electron } from 'playwright-core';
import * as path from 'node:path';
import * as fs from 'node:fs';
import * as os from 'node:os';

const APP_DIR = path.resolve(import.meta.dirname, '../../..');
const BIN = path.join(APP_DIR, 'node_modules/electron/dist/Electron.app/Contents/MacOS/Electron');
const SHOTS = process.env.SCREENSHOT_DIR || '/tmp/claudex-shots';
const DATA = fs.mkdtempSync(path.join(os.tmpdir(), 'claudex-pane-'));
fs.mkdirSync(SHOTS, { recursive: true });

const sleep = ms => new Promise(r => setTimeout(r, ms));
let failed = 0;
let running = null;
const check = (name, ok, detail = '') => {
  if (!ok) failed++;
  console.log(`${ok ? 'PASS' : 'FAIL'}  ${name}  ${detail}`);
};

const launch = async () => {
  const app = await electron.launch({ executablePath: BIN, args: [APP_DIR, `--user-data-dir=${DATA}`], cwd: APP_DIR });
  running = app;
  const page = await app.firstWindow();
  page.setDefaultTimeout(5000);
  page.on('pageerror', e => check('no page error', false, e.message));
  await page.waitForSelector('.btn-toggle-main-pane');
  await sleep(1500);
  const bounds = () => app.evaluate(({ BrowserWindow }) => BrowserWindow.getAllWindows()[0].getBounds());
  const userData = await app.evaluate(({ app }) => app.getPath('userData'));
  if (fs.realpathSync(userData) !== fs.realpathSync(DATA)) { await app.close(); throw new Error('not isolated: ' + userData); }
  return { app, page, bounds };
};
const eq = (a, b) => JSON.stringify(a) === JSON.stringify(b);
const toggle = async (page) => { await page.click('.btn-toggle-main-pane'); await sleep(700); };

try {
  let { app, page, bounds } = await launch();
  const full = await bounds();
  await page.screenshot({ path: `${SHOTS}/pane-expanded.png` });

  await toggle(page);
  const small = await bounds();
  check('window shrinks to the navigation', small.width === 240 && small.height === full.height, JSON.stringify(small));
  check('main pane hidden', !(await page.isVisible('#main-content')));
  check('navigation visible', await page.isVisible('.sidebar-search'));
  await page.screenshot({ path: `${SHOTS}/pane-collapsed.png` });
  await toggle(page);
  check('window restored', eq(await bounds(), full), JSON.stringify(await bounds()));
  check('main pane visible again', await page.isVisible('#main-content'));

  await toggle(page);
  await page.click('[data-view="kanban"]');
  await sleep(700);
  check('navigating expands', eq(await bounds(), full));

  // Terminals: record every size the bottom terminal's container takes
  await page.click('.btn-toggle-bottom-panel');
  await sleep(500);
  await page.click('.bottom-terminal-panel .btn-new-terminal');
  await page.waitForSelector('.bottom-terminal-panel .xterm-rows');
  await page.click('.sidebar-nav-item[data-view="terminal"]');
  await sleep(1500);
  await page.evaluate(() => {
    window.__sizes = [];
    for (const sel of ['.bottom-terminal-panel .terminal-container', '.multi-terminal-grid']) {
      const el = document.querySelector(sel);
      if (!el) { window.__sizes.push(`missing ${sel}`); continue; }
      new ResizeObserver(([e]) => window.__sizes.push(`${sel} ${e.contentRect.width}x${e.contentRect.height}`)).observe(el);
    }
  });
  await sleep(200);
  await page.click('.bottom-terminal-panel .xterm-screen');
  await page.keyboard.press('Meta+b');
  await sleep(700);
  check('Cmd+B collapses from a focused terminal', (await bounds()).width === 240);
  check('open bottom terminal is hidden too', !(await page.isVisible('.bottom-terminal-panel .xterm-screen')));
  check('hidden terminal lost keyboard focus', !(await page.evaluate(() => !!document.activeElement?.closest('.main-pane'))));
  await page.keyboard.press('Meta+b');
  await sleep(700);
  check('Cmd+B expands', eq(await bounds(), full));
  const sizes = await page.evaluate(() => window.__sizes);
  check('terminals never resized', sizes.length === 2 && !sizes.some(s => s.startsWith('missing')), JSON.stringify(sizes));
  await page.screenshot({ path: `${SHOTS}/pane-terminal.png` });

  await toggle(page);
  await page.click('.btn-terminal-settings');
  await sleep(700);
  check('opening Settings expands', eq(await bounds(), full));
  await page.keyboard.press('Escape');
  await sleep(400);
  if (await page.$('.modal-overlay')) await page.click('.modal-close-btn, .modal-cancel-btn');
  await sleep(400);

  const onTop = () => app.evaluate(({ BrowserWindow }) => BrowserWindow.getAllWindows()[0].isAlwaysOnTop());
  const pin = async () => { await page.click('.btn-always-on-top'); await sleep(300); };
  check('not on top by default', !(await onTop()));
  await pin();
  check('pin turns always-on-top on', await onTop());
  await pin();
  check('pin turns always-on-top off', !(await onTop()));
  await pin();
  await toggle(page);
  check('stays on top when collapsed', await onTop());
  await page.screenshot({ path: `${SHOTS}/pane-pinned.png` });
  await app.close();
  ({ app, page, bounds } = await launch());
  check('collapsed state survives restart', (await bounds()).width === 240, JSON.stringify(await bounds()));
  check('always-on-top survives restart', await onTop());
  await toggle(page);
  check('full size survives restart', eq(await bounds(), full), JSON.stringify(await bounds()));
  await app.close();
} catch (e) {
  check('test ran to the end', false, e.message.split('\n')[0]);
} finally {
  await running?.close().catch(() => {});
  fs.rmSync(DATA, { recursive: true, force: true });
}
process.exit(failed ? 1 : 0);
