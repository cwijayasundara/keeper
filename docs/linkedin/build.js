// Builds the LinkedIn edition from docs/whitepaper/index.html: article.html, figures/*.png and cover.png.
// LinkedIn articles have no tables or SVG, so those become images.
// Run: NODE_PATH=<folder containing playwright> node docs/linkedin/build.js
const { chromium } = require('playwright');
const fs = require('fs'), path = require('path');
const out = __dirname, figs = path.join(out, 'figures'), paper = path.join(out, '../whitepaper/index.html');
(async () => {
  const browser = await chromium.launch({ channel: 'chrome' }).catch(() => chromium.launch());
  fs.rmSync(figs, { recursive: true, force: true }); fs.mkdirSync(figs);
  const page = await browser.newPage({ viewport: { width: 1280, height: 900 }, deviceScaleFactor: 2 });
  await page.goto('file://' + paper);
  await page.evaluate(() => document.fonts.ready);
  await page.addStyleTag({ content: 'body>*:not(.shot){opacity:0}.shot{position:fixed!important;left:0;top:0;z-index:99999;background:#fff;box-sizing:border-box}.shot svg{display:block;width:880px!important;height:auto;max-width:none!important}.shot .k2{margin:6px 14px 8px}.shot table{width:760px!important;font-size:17px!important;line-height:1.4}.shot td,.shot th{font-size:17px!important;white-space:normal!important;padding:11px 14px!important}' });
  const n = await page.evaluate(() => {
    window.items = [...document.querySelectorAll('figure,main .t')].filter(e => !e.closest('details'));
    return items.length;
  });
  const names = [];
  for (let i = 0; i < n; i++) {
    const name = await page.evaluate(i => {
      const e = items[i], b = document.createElement('div'); b.className = 'shot'; b.id = 'shot';
      if (e.matches('figure')) { b.style.cssText = 'width:896px;padding:8px;background:#edf0ef'; b.append(e.querySelector('svg').cloneNode(true)); const k = e.querySelector('.k2'); if (k) b.append(k.cloneNode(true)); }
      else { b.style.cssText = 'width:776px;padding:8px'; b.append(e.querySelector('table').cloneNode(true)); }
      document.body.append(b); return (e.matches('figure') ? 'figure' : 'table');
    }, i);
    const file = String(i + 1).padStart(2, '0') + '-' + name + '.png';
    await page.locator('#shot').screenshot({ path: path.join(figs, file) });
    await page.evaluate(() => document.getElementById('shot').remove());
    names.push(file);
  }
  const body = await page.evaluate(names => {
    const esc = s => s.replace(/&/g, '&amp;').replace(/"/g, '&quot;').replace(/</g, '&lt;');
    const clean = n => [...n.childNodes].map(k => k.nodeType === 3 ? esc(k.textContent) : ({ B: 'strong', STRONG: 'strong', EM: 'em', CODE: 'code' })[k.tagName] ? '<' + ({ B: 'strong', STRONG: 'strong', EM: 'em', CODE: 'code' })[k.tagName] + '>' + clean(k) + '</' + ({ B: 'strong', STRONG: 'strong', EM: 'em', CODE: 'code' })[k.tagName] + '>' : k.tagName === 'A' ? '<a href="' + k.href + '">' + clean(k) + '</a>' : clean(k)).join('');
    const img = e => { const i = items.indexOf(e); return '<figure><img src="figures/' + names[i] + '" alt="' + esc(e.matches('figure') ? e.querySelector('svg').getAttribute('aria-label') : e.dataset.cap) + '"><figcaption>' + (e.matches('figure') ? esc(e.querySelector('figcaption').textContent) : esc(e.dataset.cap)) + '</figcaption></figure>'; };
    const list = (e, t) => '<' + t + '>' + [...e.children].map(l => '<li>' + (e.matches('.pipe') ? '<strong>' + esc(l.querySelector('b').textContent.replace(/^\d+\. /, '')) + '.</strong> ' + esc(l.lastChild.textContent) : clean(l)) + '</li>').join('') + '</' + t + '>';
    const walk = e => {
      if (e.matches('.num,.hint')) return '';
      if (e.matches('figure,.t')) return img(e);
      if (e.matches('h2,h3')) return '<' + e.localName + '>' + clean(e) + '</' + e.localName + '>';
      if (e.matches('h4')) return '<p><strong>' + clean(e) + '</strong></p>';
      if (e.matches('p')) return '<p>' + clean(e) + '</p>';
      if (e.matches('ul')) return list(e, 'ul');
      if (e.matches('ol')) return list(e, 'ol');
      if (e.matches('blockquote')) return '<blockquote>' + clean(e) + '</blockquote>';
      if (e.matches('details')) return e.querySelector('table') ? '' : '<h3>' + esc(e.querySelector('summary span').textContent) + '</h3>' + [...e.querySelector('.in').children].map(walk).join('');
      return [...e.children].map(walk).join('');
    };
    return '<p>' + clean(document.querySelector('.stand')) + '</p>' + img(document.querySelector('.herofig')) + [...document.querySelectorAll('main > section')].slice(1).map(walk).join('\n');
  }, names);
  const title = await page.title();
  fs.writeFileSync(path.join(out, 'article.html'), '<!doctype html><html lang="en"><meta charset="utf-8"><meta name="viewport" content="width=device-width"><title>' + title + '</title><style>body{max-width:744px;margin:40px auto;padding:0 16px;font:18px/1.6 system-ui,sans-serif;color:#222}img{width:100%}figure{margin:28px 0}figcaption{font-size:14px;color:#666}h1,h2,h3{line-height:1.25}h2{margin-top:48px}blockquote{border-left:3px solid #2f4fc4;margin:28px 0;padding-left:20px;font-size:21px}</style><img src="cover.png" alt=""><h1>' + title + '</h1>\n' + body + '\n</html>');
  const fonts = fs.readFileSync(paper, 'utf8').match(/@font-face\{[^}]+\}/g).join('');
  const cover = await browser.newPage({ viewport: { width: 1280, height: 720 }, deviceScaleFactor: 1.5 });
  const bars = [[330, 'Schedule'], [500, 'Webhook'], [670, 'Heartbeat'], [840, 'You reply'], [1010, 'Follow-up']];
  await cover.setContent('<style>' + fonts + 'body{margin:0;width:1280px;height:720px;background:#2f4fc4;color:#fff;position:relative;overflow:hidden}h1{font:500 82px/1.06 "House Serif",Georgia,serif;letter-spacing:-.02em;margin:0;position:absolute;left:72px;top:64px;width:1000px}p{font:400 27px "House Sans",sans-serif;position:absolute;left:72px;top:352px;margin:0;color:#dfe5fb}svg{position:absolute;left:0;top:430px}text{font:600 22px "House Sans",sans-serif;fill:#fff}</style><h1>' + title + '</h1><p>Persistent, proactive, always-on: one design, built in Rust and on Deep Agents</p><svg width="1280" height="260"><path d="M72 110H1208" stroke="#fff" stroke-opacity=".45" stroke-width="3"/><text x="72" y="160" style="font-weight:400;fill:#dfe5fb">asleep</text>' + bars.map(([x, t]) => '<rect x="' + (x - 13) + '" y="66" width="26" height="88" rx="6" fill="#fff"/><text x="' + x + '" y="196" text-anchor="middle">' + t + '</text>').join('') + '</svg>');
  await cover.evaluate(() => document.fonts.ready);
  await cover.screenshot({ path: path.join(out, 'cover.png') });
  await browser.close();
  console.log(names.length + ' images');
})().catch(e => { console.error(e); process.exit(1); });
