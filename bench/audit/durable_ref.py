
import sys
import deepagents_ref.agent as ag, deepagents_ref.__main__ as m, deepagents_ref.worker as w, deepagents_ref.worker_mt as wm
from deepagents_ref.db import Store
STORE={}
_oi=Store.__init__
def _init(self,p): _oi(self,p); STORE['s']=self
Store.__init__=_init
def _h(self,model):
    self.model=model
    self.agent=ag.create_deep_agent(model=model,tools=[],system_prompt=ag.SYSTEM_PROMPT)
ag.DeepAgentHarness.__init__=_h
_run=ag.DeepAgentHarness.run
class _A:
    def __init__(s,a): s.a=a
    async def ainvoke(s,inp,config=None):
        sid=config['configurable']['thread_id']
        msgs=[{'role':r['role'],'content':r['content']} for r in STORE['s'].all_messages(sid)][-40:]
        return await s.a.ainvoke({'messages':msgs or inp['messages']},config=config)
def _h2(self,model): _h(self,model); self.agent=_A(self.agent)
ag.DeepAgentHarness.__init__=_h2
sys.exit(m.main(sys.argv[1:]))
