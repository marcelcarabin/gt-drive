// Headed fps check for the web build: node tools/fps.mjs [query] [shot.png]  (BASE=http://127.0.0.1:8080/ by default).
// Waits for the game's gti-ready event, then measures 6 s idle and 6 s driving (W held) by rAF count + long tasks.
import pw from '/Users/marcel/.nvm/versions/node/v22.23.2/lib/node_modules/playwright/index.js';
const { chromium } = pw;
import { mkdirSync, rmdirSync, statSync } from 'fs';
import { launchBg } from '/Users/marcel/code/gti-drive/.pw/bg.mjs';

// One measurement at a time across every checkout: parallel Chrome runs share the GPU and skew fps.
const LOCK = '/tmp/gti-fps.lock';
for (;;) {
  try { mkdirSync(LOCK); break; } catch {
    // A lock older than 5 minutes is left over from a crashed run.
    try { if (Date.now() - statSync(LOCK).mtimeMs > 300000) { rmdirSync(LOCK); continue; } } catch {}
    await new Promise(r => setTimeout(r, 2000));
  }
}
const unlock = () => { try { rmdirSync(LOCK); } catch {} };
process.on('exit', unlock);
process.on('SIGINT', () => process.exit(130));
// HEADLESS=1: full Chromium in new headless mode (real GPU), no window, 2560x1600 at DPR 1. May read HIGHER than
// the headed window (no compositing): fine for A/B, but certify the >= 50 fps target headed. Not chrome-headless-shell,
// which is CPU-capped near 28 fps.
const headless = !!process.env.HEADLESS;
const browser = await launchBg(pw, { headless, channel: headless ? 'chromium' : undefined, args: ['--mute-audio', '--use-gl=angle', '--use-angle=' + (process.env.ANGLE || 'metal'), '--ignore-gpu-blocklist', '--enable-gpu'] });
// The real retina window is 1280x800 at DPR 2 (2560x1600 pixels). Headless at DPR 2 makes Bevy's UI
// scale wrong (HUD ~4x), so headless uses a 2560x1600 viewport at DPR 1: same pixel count to fill.
const page = await browser.newPage(headless ? { viewport: { width: 2560, height: 1600 }, deviceScaleFactor: 1 } : { viewport: { width: 1280, height: 800 } });
page.on('pageerror', e => console.log('[err]', e.message));
await page.addInitScript(() => {
  window.__lt = []; window.__ready = 0;
  window.addEventListener('gti-ready', () => { window.__ready = performance.now(); });
  new PerformanceObserver(l => { for (const e of l.getEntries()) window.__lt.push(e.duration); }).observe({ type: 'longtask', buffered: true });
});
const t0 = Date.now();
await page.goto((process.env.BASE || 'http://127.0.0.1:8080/') + (process.argv[2] || ''), { waitUntil: 'load' });
await page.waitForFunction(() => window.__ready > 0, null, { timeout: 120000, polling: 500 });
console.log('ready after', ((Date.now() - t0) / 1000).toFixed(1), 's');
await page.waitForTimeout(4000);
await page.mouse.click(640, 400);
const measure = async (label) => {
  await page.evaluate(() => { window.__lt = []; window.__f = 0; window.__run = true; const t = () => { window.__f++; if (window.__run) requestAnimationFrame(t); }; requestAnimationFrame(t); window.__t0 = performance.now(); });
  await page.waitForTimeout(6000);
  const r = await page.evaluate(() => { window.__run = false; const dt = (performance.now() - window.__t0) / 1000; const lt = window.__lt; return { fps: +(window.__f / dt).toFixed(1), longtasks: lt.length, ltMax: Math.round(Math.max(0, ...lt)), ltSum: Math.round(lt.reduce((a, b) => a + b, 0)) }; });
  console.log(label, JSON.stringify(r));
};
await measure('idle   ');
await page.keyboard.down('KeyW');
await measure('driving');
if (process.argv[3]) await page.screenshot({ path: process.argv[3] });
await page.keyboard.up('KeyW');
await browser.close();
