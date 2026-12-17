const {chromium}=require('playwright'),fs=require('fs'),assert=require('node:assert/strict');
// Run from the repo root with Playwright on NODE_PATH. Optional baseline is a git commit.
const out='design/icons/', base=process.argv[2], stage=base?'before':'after';
fs.mkdirSync(out+'proof',{recursive:true});
(async()=>{
 const b=await chromium.launchPersistentContext('',{viewport:{width:980,height:660},headless:true,channel:'msedge',chromiumSandbox:true,ignoreDefaultArgs:true,args:['--headless','--remote-debugging-pipe','--no-startup-window','--no-first-run']});
 try{
 const p=await b.newPage();
 const errors=[];
 p.on('pageerror',e=>errors.push(e.message));
 await p.route('**/*',r=>{
   const url=new URL(r.request().url());
   if(url.protocol!=='file:') return r.abort();
   const file=url.pathname.split('/').pop();
   if(!base || !['index.html','style.css','app.js'].includes(file)) return r.continue();
   const body=require('node:child_process').execFileSync('git',['show',base+':ui/'+file],{windowsHide:true});
   return r.fulfill({body,contentType:({'app.js':'text/javascript','index.html':'text/html','style.css':'text/css'})[file]+';charset=utf-8'});
 });
 await p.addInitScript(()=>window.__TAURI__={core:{invoke:()=>new Promise(()=>{})}});
 await p.goto(require('url').pathToFileURL(require('path').resolve('ui/index.html')).href);
 await p.evaluate(()=>{
 packages=['Rune Atlas','Guild Ledger','Ember Frames','Vault Tracker','Raid Notes'].map((name,i)=>({name,key:String(i),folders:[name],installed_version:'1.2',remote_version:i===0?'1.3':null,status:['update','ok','ok','no-key','unknown'][i],source:true,source_label:i===3?'Wago':'GitHub',supports_forever:true,pinned:i===2,missing_deps:[]}));
 catalog=packages.map(({name,key},i)=>({name,id:key,github:'example/sample',category:'Interface',desc:'Sample interface tools',installed:i===1,forever:true,downloads:12840-i*1500}));
 renderInstalled();renderBrowseList();
 });
 for(const tab of ['installed','browse','settings','detail']){
 await p.evaluate(t=>{
 if(t==='detail'){
   openDetail('0',packages[0]);
   t='installed';
 }
 document.querySelectorAll('.panel').forEach(x=>x.classList.toggle('active',x.id==='tab-'+t));
 document.querySelectorAll('.tab').forEach(x=>x.classList.toggle('active',x.dataset.tab===t));
 },tab);
 await p.screenshot({path:out+'proof/'+tab+'-'+stage+'.png'});
 }
 if(!base){
   const issues=await p.evaluate(()=>{
     const bad=[];
     if(!document.querySelector('.metric svg') || !document.querySelector('[data-act="update"] svg')) bad.push('Missing counts or update action');
     for(const id of Object.keys(glyphPaths)){
       if(!/^M[0-9]/.test(glyphPaths[id])) bad.push(id);
     }
     for(const status of ['ok','update','error','no-key','unknown','curse-update']){
       const sample=document.createElement('div');
       sample.innerHTML=badge({status});
       if(!sample.textContent.trim() || !sample.querySelector('[title] svg')) bad.push(status);
     }
     for(const svg of document.querySelectorAll('.glyph')){
       const owner=svg.closest('button,summary,.mark-label,.metric,.c-dl');
       if(!owner || !(owner.getAttribute('aria-label') || owner.textContent.trim()) ||
          !svg.querySelector('path[d^="M"]') || svg.getAttribute('aria-hidden')!=='true') bad.push(svg.outerHTML);
       if(owner?.matches('button,summary') && (!owner.textContent.trim() && !owner.title || owner.tabIndex<0)) bad.push(owner.outerHTML);
     }
     return bad;
   });
   assert.deepEqual(issues,[]);
   for(const width of [980,760]){
     await p.setViewportSize({width,height:660});
     for(const panel of ['installed','browse','settings']){
       const bad=await p.evaluate(t=>{
         document.querySelectorAll('.panel').forEach(x=>x.classList.toggle('active',x.id==='tab-'+t));
         return [...document.querySelectorAll('.glyph-button,.more-actions summary')].filter(x=>
           x.offsetWidth && (x.offsetWidth<44 || x.offsetHeight<44 || x.getBoundingClientRect().right>innerWidth)).map(x=>x.outerHTML);
       },panel);
       assert.deepEqual(bad,[]);
     }
   }
   const height=await p.evaluate(()=>{
     const ids=Object.keys(glyphPaths);
     document.body.innerHTML=['#191919','#faf8f2'].map((bg,i)=>
       '<section style="background:'+bg+';color:'+(i?'#745117':'#e8c987')+'">'+ids.map(id=>
       '<div style="display:flex;align-items:center;gap:22px;padding:0 20px;height:34px"><span style="width:144px">'+id+'</span>'+
       [16,20,24].map(n=>glyph(id).replace('<svg','<svg style="width:'+n+'px;height:'+n+'px"')).join('')+'</div>').join('')+'</section>').join('');
     document.body.style.cssText='display:grid;grid-template-columns:1fr 1fr';
     return ids.length*34;
   });
   await p.setViewportSize({width:720,height});
   await p.screenshot({path:out+'contact-sheet.png'});
 }
 assert.deepEqual(errors,[]);
 }finally{await b.close()}
})();
