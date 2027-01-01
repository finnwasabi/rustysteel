// Real settings page against synthetic IPC. Run with Node 24 or Node 20 --experimental-websocket and Chrome.
// Optional --shots=<folder> saves representative screenshots; no personal desktop or audio is read.
import { mkdir, writeFile } from 'node:fs/promises';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { start, until } from './small-window-harness.mjs';
const root=dirname(fileURLToPath(import.meta.url));
const web=resolve(process.argv.find(a=>a.startsWith('--web='))?.slice(6)||join(root,'../web'));
const shotPath=process.argv.find(a=>a.startsWith('--shots='))?.slice(8);
const shots=shotPath&&resolve(shotPath);
if(shots) await mkdir(shots,{recursive:true});
let failed=0,passed=0;
const b=await start({web});
try {
  for(const size of [[1360,860],[960,640],[667,427]]) for(const language of ['en','vi']) for(const theme of ['dark','light']) {
    await b.open({page:'settings',clips:[],edits:{},rows:false,language,theme},...size);
    await until(()=>b.evaluate("!!document.querySelector('.settings-nav button:nth-child(2)')"),'settings');
    await b.evaluate("document.querySelector('.settings-nav button:nth-child(2)').click()");
    await until(()=>b.evaluate("document.querySelectorAll('#settings .order li').length===4"),'devices');
    const info=await b.evaluate(`(() => {
      const p=document.querySelector('#settings'); const box=p.querySelector('.group .box');
      p.scrollTop=0;
      const lists=[...box.querySelectorAll('.order')];
      return {
        text:box.innerText,
        ordered: lists.map(list=>[...list.querySelectorAll('li')].map(e=>e.innerText)),
        viewport:[innerWidth,innerHeight],
        over: [box,...lists,...box.querySelectorAll('.order li')].map(el=>({class:el.className,overflow:el.scrollWidth-el.clientWidth})).filter(e=>e.overflow>1),
      };
    })()`);
    if(shots && (size[0]===1360 || size[0]===667&&language==='vi')) {
      const shot=await b.call('Page.captureScreenshot',{format:'png',captureBeyondViewport:false});
      await writeFile(join(shots,`devices-${size[0]}-${language}-${theme}.png`),Buffer.from(shot.data,'base64'));
    }
    const reach=await b.evaluate(`(() => {
      const p=document.querySelector('#settings');const box=p.querySelector('.group .box');
      return [...box.querySelectorAll('button:not([disabled]),input:not([disabled]),select:not([disabled])')].map(el=>{
        el.scrollIntoView({block:'center',inline:'nearest',behavior:'instant'});
        const r=el.getBoundingClientRect(),hit=document.elementFromPoint(r.x+r.width/2,r.y+r.height/2);
        return {name:el.ariaLabel||el.textContent||el.title,reachable: (hit===el||el.contains(hit))&&r.width>0&&r.left>=0&&r.right<=innerWidth+1};
      })
    })()`);
    // A real keyboard operation commits a preference and follows the moved device, even on a narrow page.
    await b.evaluate("document.querySelector('#settings .order li:nth-child(2)').querySelectorAll('button')[1].focus()");
    await b.key(' ','Space',32);
    await until(()=>b.evaluate("document.querySelector('#settings .order').querySelectorAll('li.ranked').length===2"),'ranked backup');
    const backup=await b.evaluate(`(() => {
      const list=document.querySelector('#settings .order'), f=document.activeElement;
      const names=[...list.querySelectorAll('.name')].map(n=>n.textContent);
      const ranks=[...list.querySelectorAll('.rank')].map(n=>n.textContent);
      const active=[...list.querySelectorAll('.now')].map(n=>n.closest('li').querySelector('.name').textContent);
      const focus=f?.closest('.order li')?.querySelector('.name').textContent;
      return {names,ranks,active,focus};
    })()`);
    await b.evaluate("document.querySelector('#settings').scrollTop=0");
    if(shots && (size[0]===1360||size[0]===667&&language==='vi')){
      const cap=await b.call('Page.captureScreenshot',{format:'png',captureBeyondViewport:false});
      await writeFile(join(shots,`devices-ranked-${size[0]}-${language}-${theme}.png`),Buffer.from(cap.data,'base64'));
      if(size[0]===667){
        await b.evaluate("document.querySelector('#settings .order li:nth-child(2)').scrollIntoView({block:'center'})");
        const cap=await b.call('Page.captureScreenshot',{format:'png',captureBeyondViewport:false});
        await writeFile(join(shots,`devices-ranked-scrolled-${size[0]}-${language}-${theme}.png`),Buffer.from(cap.data,'base64'));
      }
    }
    await b.evaluate("document.querySelector('#settings .order li:nth-child(2) button').focus()");
    await b.key(' ','Space',32);
    await until(()=>b.evaluate("document.querySelector('#settings .order li:first-child .name').textContent.includes('Realtek')"),'move to first');
    const moved=await b.evaluate(`(() => {
      const list=document.querySelector('#settings .order'), f=document.activeElement, r=f.getBoundingClientRect();
      f.scrollIntoView({block:'center'});const q=f.getBoundingClientRect(), hit=document.elementFromPoint(q.x+q.width/2,q.y+q.height/2);
      return {names:[...list.querySelectorAll('.name')].map(n=>n.textContent),
        focus:f?.closest('.order li')?.querySelector('.name').textContent,
        ariaDisabled:f.ariaDisabled, reachable:hit===f||f.contains(hit),
        active:[...list.querySelectorAll('.now')].map(n=>n.closest('li').querySelector('.name').textContent)};
    })()`);
    const interacted=backup.ranks.join(',')==='1,2' && backup.focus===backup.names[1] && backup.active[0]===backup.names[0]
      && moved.names[0]===backup.names[1] && moved.focus===moved.names[0] && moved.ariaDisabled==='true' && moved.reachable
      && moved.active[0]===backup.names[0];
    const diagnostics={unmocked:await b.evaluate('window.__unmocked'),errors:b.errors.splice(0)};
    const ok=interacted&&!info.over.length&&reach.length&&reach.every(x=>x.reachable)&&!diagnostics.unmocked.length&&!diagnostics.errors.length;
    if(ok)passed++; else failed++;
    console.log(size.join('x'),language,theme,ok?'PASS':'FAIL',ok?'':JSON.stringify({info,reach,backup,moved,interacted,diagnostics}));
  }
}finally {await b.close();}
console.log('RESULT',passed,failed);
process.exitCode=failed?1:0;
