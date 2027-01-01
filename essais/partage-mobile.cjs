// node essais/partage-mobile.cjs CHEMIN_DU_BINAIRE_DE_TEST IMAGE
// Nécessite playwright, ses moteurs webkit et chromium et une vraie image PNG.
const { chromium, webkit, devices } = require('playwright');
const { spawn } = require('node:child_process');
const { once } = require('node:events');
const { createHash } = require('node:crypto');
const fs = require('node:fs/promises');
const os = require('node:os');
const path = require('node:path');
const assert = require('node:assert/strict');

async function transfer(browser, profile, binary, file) {
  const fixture = spawn(binary, ['--ignored', 'mobile_browser_fixture', '--nocapture'], {
    env: { ...process.env, ZONSHOT_TEST_SHARE_FILE: file }, windowsHide: true
  });
  const result = once(fixture,'exit');
  const context = await browser.newContext({ ...profile, acceptDownloads: true });
  try {
    const url = await new Promise((resolve,reject) => {
      let output = '';
      fixture.stdout.on('data',chunk=>{
        output+=chunk;
        const match=output.match(/SHARE (http:\/\/[^\s]+\/)\s/);
        if(match) resolve(match);
      });
      fixture.once('exit',()=>reject(Error(output)));
      fixture.once('error',reject);
    });
    const page = await context.newPage();
    await page.goto(url[1]);
    if (file.endsWith('.mp4')) {
      assert.equal(await page.locator('video[playsinline]').count(),1);
      const media=await context.request.get(new URL('./preview',url[1]).href,{headers:{Range:'bytes=0-31'}});
      assert.equal(media.headers()['content-type'],'video/mp4');
      assert.equal((await media.body()).length,32);
    } else {
    const preview = page.locator('figure img');
    await preview.evaluate(img => img.decode());
    assert.ok(await preview.evaluate(img => img.naturalWidth > 0));
    }
    const button = page.locator('a[download]');
    const link = await button.getAttribute('href');
    assert.equal(decodeURIComponent(link.split('/').pop()), path.basename(file));
    const range = await context.request.get(new URL(link,url[1]).href,{headers:{Range:'bytes=0-1'}});
    assert.equal(range.status(),206);
    assert.equal((await range.body()).length,2);
    const [download] = await Promise.all([page.waitForEvent('download'), button.click()]);
    assert.equal(download.suggestedFilename(),path.basename(file));
    assert.equal(await download.failure(),null);
    const hash = data => createHash('sha256').update(data).digest('hex');
    assert.equal(hash(await fs.readFile(await download.path())),hash(await fs.readFile(file)));
    console.log(browser.browserType().name(), download.suggestedFilename(), 'OK');
    assert.equal((await result)[0],0);
  } finally { await context.close(); if (fixture.exitCode===null) fixture.kill(); }
}

(async () => {
  const binary=path.resolve(process.argv[2]), png=path.resolve(process.argv[3]);
  const dir=await fs.mkdtemp(path.join(os.tmpdir(),'zonshot-mobile-'));
  try {
    for(const [engine,profile] of [[webkit,devices['iPhone 13']],[chromium,devices['Galaxy S9+']]]) {
      const browser=await engine.launch();
      try {
        for(const name of ['image.png','été & vacances.png','2026-12-31 capture (1).png',...(process.argv[4]?['vidéo test.mp4']:[])]) {
          const file=path.join(dir,name);
          await fs.copyFile(name.endsWith('.mp4')?process.argv[4]:png,file);
          await transfer(browser,profile,binary,file);
        }
      } finally { await browser.close(); }
    }
  } finally { await fs.rm(dir,{recursive:true,force:true}); }
})().catch(err=>{console.error(err);process.exitCode=1;});
