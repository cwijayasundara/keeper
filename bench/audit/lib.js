
const {spawn,execFileSync}=require('child_process');const fs=require('fs'),http=require('http'),os=require('os');const {DatabaseSync}=require('node:sqlite');
const REPO=require('path').resolve(__dirname,'../..'),A=__dirname;const sleep=ms=>new Promise(r=>setTimeout(r,ms));
const agent=new http.Agent({keepAlive:true,maxSockets:256});
function req(port,method,path,body,timeout=120000){return new Promise((ok,no)=>{const d=body?JSON.stringify(body):null;const q=http.request({host:'127.0.0.1',port,method,path,agent,timeout,headers:d?{'content-type':'application/json','content-length':Buffer.byteLength(d)}:{}},r=>{let b='';r.on('data',x=>b+=x);r.on('end',()=>{let j=b;try{j=JSON.parse(b)}catch{}ok({status:r.statusCode,body:j})})});q.on('timeout',()=>q.destroy(new Error('timeout')));q.on('error',no);if(d)q.write(d);q.end()})}
const ps=(pid,f)=>{try{return execFileSync('ps',['-o',f+'=','-p',String(pid)]).toString().trim()}catch{return ''}};
const cpu=pid=>{const t=ps(pid,'time');if(!t)return 0;const p=t.split(/[-:]/).map(Number);let s=0;for(const x of p)s=s*60+x;return s};
class Srv{constructor(impl,port,{workers=4,model='mock',stub=0,dir,clock='0',real=false}={}){Object.assign(this,{impl,port,workers,model,stub,clock,real});this.dir=dir||REPO+'/data/audit-'+impl+'-'+port}
 async start(keep=false){if(!keep)fs.rmSync(this.dir,{recursive:true,force:true});fs.mkdirSync(this.dir,{recursive:true});
  fs.writeFileSync(this.dir+'/policy.toml','[tools]\nask = ["send_reminder"]\ndeny = ["web_search", "web_fetch", "fetch_url"]\n\n[budgets]\nmax_model_calls_per_hour = 10000000\nmax_steps_per_run = 12\n\n[egress]\nallow_hosts = []\n');
  const env={...process.env,RUST_LOG:'warn'};const prov=this.model==='mock'?'mock':'fireworks';
  if(this.model==='stub'){env.FIREWORKS_API_KEY='local-stub';env.KEEPER_BASE_URL='http://127.0.0.1:'+this.stub+'/v1'}
  if(this.model==='real'){env.FIREWORKS_API_KEY=fs.readFileSync(REPO+'/.env','utf8').match(/^FIREWORKS_API_KEY=["']?([^"'\n]+)/m)[1]}
  let cmd,args,cwd=REPO+'/bench/deepagents_ref';
  if(this.impl==='rust'){cwd=REPO;cmd=REPO+'/target/release/keeper';args=['serve','--data-dir',this.dir,'--addr','127.0.0.1:'+this.port,'--provider',prov,'--clock-scale',this.clock,'--seed','false','--news-seed-default-sources','false','--news-allow-private-hosts','true','--run-workers',''+this.workers]}
  else{const ft=this.impl.startsWith('threads');cmd=cwd+(ft?'/.venv-ft':'/.venv')+'/bin/python';args=[...(this.impl.endsWith('-durable')?[A+'/durable_ref.py']:this.impl.endsWith('-lean')?[A+'/lean_ref.py']:this.impl.endsWith('-fixed')?[A+'/nopoll_ref.py']:['-m','deepagents_ref']),'serve','--port',''+this.port,'--data-dir',this.dir,'--provider',prov,'--workers',''+this.workers,'--executor',ft?'threads':'asyncio'];if(ft){env.PYTHON_GIL='0';env.PYTHONPATH=cwd+'/shims'}env.PYTHONPATH=cwd+(env.PYTHONPATH?':'+env.PYTHONPATH:'')}
  const log=fs.openSync(this.dir+'/server.log','a');const t0=Date.now();this.p=spawn(cmd,args,{cwd,env,stdio:['ignore',log,log]});this.exited=false;this.p.on('exit',()=>this.exited=true);
  for(;;){if(this.exited)throw Error(this.impl+' exited: '+fs.readFileSync(this.dir+'/server.log','utf8').slice(-1500));try{if((await req(this.port,'GET','/healthz',null,1000)).status===200)break}catch{}if(Date.now()-t0>180000)throw Error('no health');await sleep(10)}
  this.cold=Date.now()-t0;await sleep(800);this.idle=+ps(this.p.pid,'rss')/1024;this.cpu0=cpu(this.p.pid);this.peak=this.idle;this.tm=setInterval(()=>{this.peak=Math.max(this.peak,+ps(this.p.pid,'rss')/1024||0)},250);return this}
 cpu(){return cpu(this.p.pid)-this.cpu0}
 db(){return new DatabaseSync(this.dir+'/keeper.db',{readOnly:true})}
 async stop(sig='SIGINT'){clearInterval(this.tm);if(this.exited)return;this.p.kill(sig);for(let i=0;i<60&&!this.exited;i++)await sleep(100);if(!this.exited){this.p.kill('SIGKILL');await sleep(200)}}}
function stub(port,ttft=400,gap=50){const p=spawn(process.execPath,[A+'/stub.js',''+port,''+ttft,''+gap],{stdio:'inherit'});return p}
module.exports={req,Srv,stub,sleep,os,fs,A,REPO,cpu};