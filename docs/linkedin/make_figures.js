// Render the LinkedIn figure cards (docs/linkedin/figures-src/*.html) to PNG.
// usage: NODE_PATH=<playwright node_modules> node docs/linkedin/make_figures.js
const { chromium } = require('playwright');
const path = require('path');
const fs = require('fs');
const root = __dirname;
(async () => {
  const browser = await chromium.launch({ executablePath: process.env.CHROME_BIN || undefined, headless: true });
  const page = await browser.newPage({ viewport: { width: 1600, height: 900 }, deviceScaleFactor: 1 });
  for (const name of ['numbers', 'architecture', 'real-model', 'selector']) {
    await page.goto('file://' + path.join(root, 'figures-src', name + '.html') + '?v=' + Date.now());
    await page.waitForTimeout(300);
    const h = await page.evaluate(() => document.body.scrollHeight);
    await page.setViewportSize({ width: 1600, height: h });
    await page.waitForTimeout(150);
    await page.screenshot({ path: path.join(root, 'figures', 'fig-' + name + '.png') });
    console.log('fig-' + name + '.png', 1600 + 'x' + h);
  }
  await browser.close();
})();
