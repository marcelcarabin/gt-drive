// Headed fps check for the web build: node tools/fps.mjs [query] [shot.png]  (BASE=http://127.0.0.1:8080/ by default).
// Waits for the game's gti-ready event, then measures 6 s idle and 6 s driving (W held) by rAF count + long tasks.
// fpsr.mjs [query] [shot.png]: load game, wait for gti-ready + 4 s, measure idle 6 s and driving 6 s.
import pw from '/Users/marcel/.nvm/versions/node/v22.23.2/lib/node_modules/playwright/index.js';
const { chromium } = pw;
const browser = await chromium.launch({ headless: false, args: ['--use-gl=angle', '--use-angle=' + (process.env.ANGLE || 'metal'), '--ignore-gpu-blocklist'] });
const page = await browser.newPage({ viewport: { width: 1280, height: 800 } });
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
