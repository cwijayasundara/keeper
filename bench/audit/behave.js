
const {req,Srv,stub,sleep,fs,A}=require('./lib.js');(async()=>{const SP=18900;const st=stub(SP);await sleep(400);const out={};
const done=async(s,sid,n,ms=15000)=>{const t=Date.now();while(Date.now()-t<ms){const d=s.db();const c=d.prepare("select count(*) c from runs where session_id=? and status='done'").get(sid).c;d.close();if(c>=n)return true;await sleep(20)}return false};
let port=18910;for(const impl of (process.argv[2]||'rust,asyncio,threads').split(',')){const o=out[impl]={};
 // 1. memory over 8 turns, other sessions active so workers rotate
 let s=await new Srv(impl,port++,{workers:4,model:'stub',stub:SP,clock:'1'}).start();
 await req(SP,'GET','/reset?ttft=30&gap=5');
 const mk=async()=> (await req(s.port,'POST','/api/sessions',{title:'t'})).body.id;const post=(sid,text)=>req(s.port,'POST','/api/sessions/'+sid+'/messages',{text});
 const sid=await mk();const noise=[];for(let i=0;i<6;i++)noise.push(await mk());
 for(let i=1;i<=8;i++){for(const n of noise)post(n,'noise');await post(sid,'fact '+i);await done(s,sid,i)}
 const lg=(await req(SP,'GET','/log')).body.filter(r=>r.users.some(u=>u.startsWith('fact')));
 o.turns=lg.map(r=>r.users.filter(u=>u.startsWith('fact')).length);
 // 2. graceful restart: does turn 9 still see turns 1-8?
 await s.stop();s=await new Srv(impl,s.port,{workers:4,model:'stub',stub:SP,clock:'1',dir:s.dir}).start(true);await req(SP,'GET','/reset');
 await post(sid,'fact 9');await done(s,sid,9);
 o.afterRestart=(await req(SP,'GET','/log')).body.map(r=>r.users.filter(u=>u.startsWith('fact')).length);
 // 3. kill -9 with 20 sessions queued, 4 in flight on a slow model
 await req(SP,'GET','/reset?ttft=1500&gap=5');const ks=[];for(let i=0;i<20;i++)ks.push(await mk());for(const k of ks)await post(k,'crash');await sleep(700);
 let d=s.db();o.inflightAtKill=d.prepare("select count(*) c from runs where status='running'").get().c;d.close();
 await s.stop('SIGKILL');await req(SP,'GET','/reset?ttft=30&gap=5');
 s=await new Srv(impl,s.port,{workers:4,model:'stub',stub:SP,clock:'1',dir:s.dir}).start(true);await sleep(6000);
 d=s.db();const q=ks.map(()=>'?').join(',');o.answered=d.prepare("select count(distinct session_id) c from messages where role='assistant' and session_id in ("+q+")").get(...ks).c;
 o.stuckRunning=d.prepare("select count(*) c from runs where status='running'").get().c;o.runStatus=d.prepare("select status,count(*) c from runs where session_id in ("+q+") group by 1").all(...ks).map(r=>r.status+':'+r.c).join(' ');d.close();
 // 4. can a crashed session still be used?
 for(const k of ks)await post(k,'after crash');await sleep(5000);d=s.db();o.usableAfter=d.prepare("select count(distinct session_id) c from runs where status='done' and session_id in ("+q+")").get(...ks).c;d.close();
 // 5. wakes itself: timer
 const r=await req(s.port,'POST','/api/timers',{kind:'followup',prompt:'wake up',in_minutes:0,fire_at:Date.now()+1500,session_id:sid}).catch(e=>({status:String(e)}));o.timer=[r.status,JSON.stringify(r.body).slice(0,160)];
 await sleep(4000);await s.stop();console.log(impl,JSON.stringify(o))}
st.kill();process.exit(0)})().catch(e=>{console.error(e);process.exit(1)})