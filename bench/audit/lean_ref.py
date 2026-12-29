
import sys
import deepagents_ref.agent as ag, deepagents_ref.__main__ as m
from langchain.agents import create_agent
from langgraph.checkpoint.memory import InMemorySaver
def h(self,model):
    self.model=model
    self.agent=create_agent(model=model,tools=[],system_prompt=ag.SYSTEM_PROMPT,checkpointer=InMemorySaver())
ag.DeepAgentHarness.__init__=h
sys.exit(m.main(sys.argv[1:]))
