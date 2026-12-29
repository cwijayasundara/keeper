
// OpenAI-compatible streaming stub: fixed delay, records what each harness sends
const http=require('http');const PORT=+process.argv[2];let ttft=+process.argv[3],gap=+process.argv[4];
let inflight=0,peak=0,total=0,log=[];
http.createServer((q,r)=>{let b='';q.on('data',d=>b+=d);q.on('end',()=>{
 if(q.url==='/stats'){r.end(JSON.stringify({inflight,peak,total}));return}
 if(q.url==='/log'){r.end(JSON.stringify(log));return}
 if(q.url.startsWith('/reset')){const u=new URL(q.url,'http://x');peak=inflight;total=0;log=[];if(u.searchParams.has('ttft'))ttft=+u.searchParams.get('ttft');if(u.searchParams.has('gap'))gap=+u.searchParams.get('gap');r.end('ok');return}
 let j={};try{j=JSON.parse(b)}catch{}
 total++;inflight++;peak=Math.max(peak,inflight);
 const ms=j.messages||[];const T=c=>typeof c==='string'?c:(c||[]).map(p=>p.text||'').join('');
 if(log.length<400)log.push({roles:ms.map(m=>m.role[0]).join(''),users:ms.filter(m=>m.role==='user').map(m=>T(m.content).slice(0,60)),tools:(j.tools||[]).length,stream:!!j.stream,bytes:b.length});
 let done=false;const end=()=>{if(!done){done=true;inflight--}};r.on('close',end);
 const base={id:'c'+total,object:'chat.completion.chunk',created:1,model:j.model||'m'};
 const ev=o=>r.write('data: '+JSON.stringify({...base,...o})+'\n\n');
 if(!j.stream){setTimeout(()=>{r.setHeader('content-type','application/json');r.end(JSON.stringify({...base,object:'chat.completion',choices:[{index:0,message:{role:'assistant',content:'ok'},finish_reason:'stop'}],usage:{prompt_tokens:10,completion_tokens:4,total_tokens:14}}))},ttft+4*gap);return}
 r.writeHead(200,{'content-type':'text/event-stream'});
 const words=['ok ','this ','is ','fine'];
 setTimeout(function f(i=0){if(r.destroyed)return;
  if(i<words.length){ev({choices:[{index:0,delta:i?{content:words[i]}:{role:'assistant',content:words[i]},finish_reason:null}]});setTimeout(f,gap,i+1)}
  else{ev({choices:[{index:0,delta:{},finish_reason:'stop'}]});ev({choices:[],usage:{prompt_tokens:10,completion_tokens:4,total_tokens:14}});r.end('data: [DONE]\n\n')}},ttft,0);
})}).listen(PORT,'127.0.0.1',4096);