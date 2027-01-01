// Actual UI and queued config IPC, no real devices. Run with Node 24 (or Node 20 --experimental-websocket).
import assert from 'node:assert/strict';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { start, until } from './small-window-harness.mjs';

const web = resolve(process.argv.find(a => a.startsWith('--web='))?.slice(6) || join(dirname(fileURLToPath(import.meta.url)), '../web'));
const b = await start({ web });

async function open(devices, width, height) {
  await b.open({ page: 'settings', clips: [], edits: {}, rows: false, language: 'en', theme: 'dark' }, width, height);
  await b.evaluate(`(async () => {
    const original = window.__TAURI__.core.invoke.bind(window.__TAURI__.core);
    const got = await original('ask', { request: { type: 'get_config' } });
    const { status } = await original('ask', { request: { type: 'status' } });
    const config = got.config;
    config.sound.outputs = ['a']; config.sound.excluded = [];
    config.sound.inputs = ['mic1']; config.sound.excluded_inputs = [];
    status.sound = { output: 'a', outputs: [[1,'a']], mic: { input: null } };
    const t = window.__deviceTest = { config, status, rev: 1, devices: ${JSON.stringify(devices)}, writes: [], responses: [], enumerations: 0 };
    window.__TAURI__.core.invoke = async (cmd,args) => {
      if (cmd !== 'ask') return original(cmd,args);
      const req = args.request;
      switch (req.type) {
        case 'get_config': return { type:'config',config:structuredClone(t.config),revision:t.rev };
        case 'status': return { type:'status',status:structuredClone(t.status) };
        case 'outputs': t.enumerations++; return { type:'outputs',heads:['D1','D2'],outputs:t.devices,hidden:[] };
        case 'set_config': {
          const what = structuredClone(req.config.sound);
          t.writes.push({ outputs:what.outputs, excluded:what.excluded, revision:req.revision });
          await new Promise(r=>setTimeout(r,70));
          const response = t.responses.shift();
          if (response === 'old') {
            // Another config owner adds an offline excluded device during this write.
            t.config.sound.outputs.unshift('offline-external');
            t.config.sound.excluded.push('offline-external');
            t.rev++;
            return { type:'old' };
          }
          if (response === 'error') return { type:'error',message:'synthetic refusal' };
          if (req.revision !== t.rev) return { type:'old' };
          t.config = structuredClone(req.config); t.rev++; return { type:'ok' };
        }
        default: return original(cmd,args);
      }
    };
    await (await import('./ui.js')).refresh();
    document.querySelector('.settings-nav button:nth-child(2)').click();
  })()`);
  await until(() => b.evaluate(`document.querySelector('#settings .order')?.querySelectorAll('li').length === ${devices.length}`),'synthetic devices');
}
const read = () => b.evaluate(`(() => {
  const t = window.__deviceTest;
  return { outputs:t.config.sound.outputs, excluded:t.config.sound.excluded, writes:t.writes, enumerations:t.enumerations,
    active:[...document.querySelectorAll('#settings .order .now')].map(b=>({name:b.closest('li').querySelector('.name').textContent, controls:b.closest('li').querySelectorAll('button,input').length})),
    focused:document.activeElement?.ariaLabel, text:document.querySelector('#settings').innerText,
    unmocked:window.__unmocked };
})()`);
const buttons = labels => b.evaluate(`(() => {
  const controls=[...document.querySelectorAll('#settings .order button')];
  const wanted=${JSON.stringify(labels)}.map(label=>controls.find(c=>c.ariaLabel===label));
  if (wanted.some(v=>!v)) throw Error('missing button: '+JSON.stringify(${JSON.stringify(labels)}));
  wanted.forEach(c=>c.click());
})()`);
const settled = () => b.evaluate("(async()=>await (await import('./ui.js')).settled())()");
const queue = async labels => { await buttons(labels); await settled(); return read(); };

try {
  await open([['a','A'],['b','B'],['c','C'],['d','D'],['e','E']], 1360,860);
  let r = await queue(['Add as backup B','Add as backup C']);
  assert.deepEqual(r.outputs,['a','b','c']);
  assert.deepEqual(r.writes.map(w=>w.outputs),[['a','b'],['a','b','c']], 'queued backups append in click order');
  console.log('PASS overlapping Add backup');

  // Queued intent + rejected CAS: both operations must be derived from fresh config, not the DOM from before first save.
  await b.evaluate("window.__deviceTest.responses=['old']");
  r = await queue(['Set as preferred D','Move up B']);
  assert.deepEqual(r.outputs,['d','offline-external','b','a','c']);
  assert.deepEqual(r.excluded,['offline-external']);
  assert.deepEqual(r.writes.slice(-2).map(w=>w.outputs),[
    ['d','offline-external','a','b','c'],['d','offline-external','b','a','c']
  ]);
  console.log('PASS CAS retry + overlapping prefer/reorder');

  await b.evaluate("window.__deviceTest.responses=['error']");
  r = await queue(['Set as preferred E','Move up C']);
  assert.deepEqual(r.outputs,['d','offline-external','b','c','a']);
  assert.deepEqual(r.excluded,['offline-external']);
  assert.ok(!r.outputs.includes('e'), 'refused preference did not contaminate following reorder');
  console.log('PASS failed preference + following reorder');

  // Earlier exclusion wins against an old rank button. Read controls before doing either.
  await b.evaluate(`(() => {
    const all=[...document.querySelectorAll('#settings .order button,input')];
    const toggle=all.find(x=>x.ariaLabel==='Use C'), up=all.find(x=>x.ariaLabel==='Move up C');
    toggle.click(); up.click();
  })()`);
  await settled(); r = await read();
  assert.deepEqual(r.outputs,['d','offline-external','b','c','a']);
  assert.deepEqual(r.excluded,['offline-external','c']);
  console.log('PASS exclusion with stale reorder');

  const calls=r.enumerations;
  await b.evaluate(`(async()=> {
    window.__deviceTest.status.sound = { output:'unknown-live-out',outputs:[[1,'unknown-live-out']],mic:{input:'unknown-live-in'} };
    await (await import('./ui.js')).refresh();
  })()`);
  r=await read();
  assert.deepEqual(r.active,[{name:'Device not in list yet',controls:0},{name:'Device not in list yet',controls:0}]);
  assert.equal(r.enumerations,calls);
  assert.ok(!r.text.includes('unknown-live-'));
  assert.deepEqual(r.unmocked,[]);
  assert.deepEqual(b.errors.splice(0),[]);
  console.log('PASS live unlisted routes without refetch');

  await open([['a','A'], ...Array.from({length:12},(_,i)=>['b'+i,'Device '+i])], 667,427);
  await b.evaluate(`(() => {
    const use=[...document.querySelectorAll('#settings .order input')].find(e=>e.ariaLabel==='Use A');
    use.scrollIntoView({block:'center'});use.focus();
  })()`);
  await b.key(' ','Space',32);
  await settled();
  const focus=await b.evaluate(`(() => {
    const f=document.activeElement,r=f.getBoundingClientRect(),h=document.elementFromPoint(r.x+r.width/2,r.y+r.height/2);
    return {name:f.ariaLabel,top:r.top,bottom:r.bottom,height:innerHeight,hit:h===f||f.contains(h),scroll:document.querySelector('#settings').scrollTop,
      last:f.closest('li')===document.querySelector('#settings .order li:last-child')};
  })()`);
  assert.equal(focus.name,'Use A');
  assert.ok(focus.last&&focus.hit&&focus.top>=0&&focus.bottom<=focus.height, JSON.stringify(focus));
  assert.deepEqual(b.errors.splice(0),[]);
  console.log('PASS keyboard exclusion restores visible focus',JSON.stringify(focus));
}finally{await b.close();}
