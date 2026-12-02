import pw from '/Users/marcel/.nvm/versions/node/v22.23.2/lib/node_modules/playwright/index.js';
const { chromium } = pw;

const url = 'http://localhost:8080/';
const out = process.argv[2] || '/tmp/gti.png';

const browser = await chromium.launch({ headless: false, args: ['--use-gl=angle', '--use-angle=metal', '--ignore-gpu-blocklist'] });
const page = await browser.newPage({ viewport: { width: 1280, height: 800 } });
page.on('console', m => console.log('[page]', m.text()));
page.on('pageerror', e => console.log('[err]', e.message));

await page.goto(url, { waitUntil: 'load' });
console.log('loaded, waiting for wasm...');
await page.waitForTimeout(9000);
await page.mouse.click(640, 400);
await page.keyboard.press('Enter'); // engine off at start -> Enter to start
console.log('pressed Enter, driving...');
await page.keyboard.down('ArrowUp');
await page.waitForTimeout(4000);
await page.keyboard.up('ArrowUp');
await page.waitForTimeout(1000);
await page.screenshot({ path: out });
console.log('shot ->', out);
await page.waitForTimeout(3000);
await browser.close();
