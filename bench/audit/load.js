
const {req,Srv,stub,sleep,fs,A,os}=require('./lib.js');const SP=18901;
const pct=(a,p)=>a.length?a[Math.min(a.length-1,Math.round((a.length-1)*p))]:null;
let port=19000;
async function cell(c){ // c:{arm,workers,model,n,rate,secs,obs,delay}
 const [impl,x]=c.arm.split('*');const k=+(x||1);const srv=[];
 for(let i=0;i<k;i++)srv.push(new Srv(impl,port++,{workers:Math.max(1,Math.round(c.workers/k)),model:c.model,stub:SP,dir:require('./lib.js').REPO+'/data/audit-load-'+i}));
 try{await Promise.all(srv.map(s=>s.start()));
 if(c.model==='stub')await req(SP,'GET','/reset?ttft=400&gap=50');
 const N=c.rate?c.rate*c.secs:c.n;const ids=[];
 await Promise.all(Array.from({length:32},async(_,w)=>{for(let i=w;i<N;i+=32)ids[i]=(await req(srv[i%k].port,'POST','/api/sessions',{title:'l'+i})).body.id}));
 srv.forEach(s=>s.cpu0+=s.cpu());const load0=os.loadavg()[0];
 const sent=new Map(),fin=new Map();let errors=0;const dbs=srv.map(s=>s.db());const qs=dbs.map(d=>d.prepare("select session_id s,status t from runs where status<>'running'"));const bad={};
 let posting=true,apiPolls=0;const t0=performance.now();
 const send=async i=>{sent.set(ids[i],performance.now());try{const r=await req(srv[i%k].port,'POST','/api/sessions/'+ids[i]+'/messages',{text:c.model==='real'?'Load test ping '+i+'. Reply with exactly: ok '+i+'. Do not call any tools.':'load message '+i});if(r.status!==200)errors++}catch{errors++}};
 const poster=(async()=>{if(c.rate){const ps=[];for(let i=0;i<N;i++){const due=t0+i*1000/c.rate;const w=due-performance.now();if(w>1)await sleep(w);ps.push(send(i))}await Promise.all(ps)}else await Promise.all(ids.map((_,i)=>send(i)));posting=false})();
 let api=c.obs==='api',stop=false;const ap=api?(async()=>{while(!stop){await req(srv[0].port,'GET','/api/runs?limit='+(N+16)).catch(()=>{});apiPolls++;await sleep(25)}})():null;
 const limit=(c.rate?c.secs+45:c.limit||150)*1000;
 while(fin.size<N&&performance.now()-t0<limit){const now=performance.now();for(const q of qs)for(const r of q.all())if(sent.has(r.s)&&!fin.has(r.s)){fin.set(r.s,now);bad[r.t]=(bad[r.t]||0)+1}await sleep(20)}
 stop=true;await ap;const wall=(performance.now()-t0)/1000;const lat=[...fin].map(([s,t])=>t-sent.get(s)).sort((a,b)=>a-b);
 let tok=null;if(c.model==='real'){const r=dbs.map(d=>d.prepare("select sum(input_tokens) i,sum(output_tokens) o from runs").get());tok=r}
 const st=c.model==='stub'?(await req(SP,'GET','/stats')).body:{};
 const rec={...c,done:fin.size,ok:bad.done||0,status:bad,errors,wall:+wall.toFixed(2),rps:+(fin.size/wall).toFixed(1),p50:Math.round(pct(lat,.5)),p95:Math.round(pct(lat,.95)),p99:Math.round(pct(lat,.99)),cpu:+srv.reduce((a,s)=>a+s.cpu(),0).toFixed(2),rss:Math.round(srv.reduce((a,s)=>a+s.peak,0)),idle:Math.round(srv.reduce((a,s)=>a+s.idle,0)),cold:Math.max(...srv.map(s=>s.cold)),inflight:st.peak,calls:st.total,apiPolls,load:+load0.toFixed(1),tok};
 dbs.forEach(d=>d.close());return rec}finally{await Promise.all(srv.map(s=>s.stop()))}}
module.exports={cell};
if(require.main===module)(async()=>{const [,,plan,out]=process.argv;const cells=JSON.parse(fs.readFileSync(plan));const st=stub(SP);await sleep(500);
 for(const c of cells){let r;try{r=await cell(c)}catch(e){r={...c,error:String(e).slice(0,600)}}fs.appendFileSync(out,JSON.stringify(r)+'\n');await sleep(600)}st.kill();process.exit(0)})();