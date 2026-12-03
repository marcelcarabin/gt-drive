// Headed fps while really driving: node tools/fps-drive.mjs <place key 1-9> <out dir>
// Jumps to a place, holds W 4 s to get up to speed, then counts rAF frames for 8 s still holding W.
import pw from '/Users/marcel/.nvm/versions/node/v22.23.2/lib/node_modules/playwright/index.js';
import { launchBg } from '/Users/marcel/code/gti-drive/.pw/bg.mjs';
const { chromium } = pw;
const [key = '4', out = '.'] = process.argv.slice(2);
const browser = await launchBg(pw, { headless: false, args: ['--mute-audio', '--use-gl=angle', '--use-angle=metal', '--ignore-gpu-blocklist', '--enable-gpu'] });
const page = await browser.newPage({ viewport: { width: 1280, height: 800 }, deviceScaleFactor: 2 });
page.on('pageerror', e => console.log('[err]', e.message));
// TRAFFIC=0 switches the traffic setting off (stored like the in-game settings panel does).
await page.addInitScript((traffic) => {
  try { localStorage.setItem('gti.traffic', traffic); } catch (e) {}
  window.__lt = []; window.__ready = 0;
  window.addEventListener('gti-ready', () => { window.__ready = 1; });
  new PerformanceObserver(l => { for (const e of l.getEntries()) window.__lt.push(e.duration); }).observe({ type: 'longtask', buffered: true });
}, process.env.TRAFFIC === '0' ? '0' : '1');
await page.goto(process.env.BASE || 'http://127.0.0.1:8080/', { waitUntil: 'load' });
await page.waitForFunction(() => window.__ready > 0, null, { timeout: 120000, polling: 500 });
await page.waitForTimeout(3000);
await page.mouse.click(640, 400);
await page.keyboard.press('Digit' + key);
await page.waitForTimeout(1500);
await page.keyboard.down('KeyW');
await page.waitForTimeout(4000);
await page.screenshot({ path: `${out}/drive-${key}-a.png` });
await page.evaluate(() => { window.__lt = []; window.__f = 0; window.__run = true; const t = () => { window.__f++; if (window.__run) requestAnimationFrame(t); }; requestAnimationFrame(t); window.__t0 = performance.now(); });
await page.waitForTimeout(8000);
const r = await page.evaluate(() => { window.__run = false; const dt = (performance.now() - window.__t0) / 1000; const lt = window.__lt; return { fps: +(window.__f / dt).toFixed(1), longtasks: lt.length, ltMax: Math.round(Math.max(0, ...lt)), ltSum: Math.round(lt.reduce((a, b) => a + b, 0)) }; });
await page.screenshot({ path: `${out}/drive-${key}-b.png` });
await page.keyboard.up('KeyW');
console.log(`place ${key} driving`, JSON.stringify(r));
await browser.close();
