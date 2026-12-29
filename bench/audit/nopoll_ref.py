
import sys
import deepagents_ref.__main__ as m
from deepagents_ref.db import Store
_c=Store.source_create
def c(self,name,url,now,**kw):
    kw['enabled']=False
    return _c(self,name,url,now,**kw)
Store.source_create=c
sys.exit(m.main(sys.argv[1:]))
