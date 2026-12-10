import os, sys, json, time, numpy as np, soundfile as sf, torch
sys.path.insert(0,'ov')
import types
_w=types.ModuleType('wavmark');_w.load_model=lambda:types.SimpleNamespace(to=lambda d:None)  # watermark disabled for the test (empty message adds none)
sys.modules['wavmark']=_w
_load=torch.load
torch.load=lambda *a,**k:_load(*a,**{**k,'weights_only':True})
from openvoice.api import ToneColorConverter
T0=time.time()
pick=json.load(open('pick.json'))
tc=ToneColorConverter('ovck/config.json',device='cpu')
tc.load_ckpt('ovck/checkpoint.pth')
tgt=tc.extract_se('data/enwav/dev/'+pick['en'])
import os; os.makedirs('out_ov',exist_ok=True)
res=[]
for name,txt,g in pick['ar']:
    src='data/arwav/dev/'+name
    if os.path.exists('out_ov/'+name): continue
    if time.time()-T0>90: break
    se=tc.extract_se(src)
    x,r=sf.read(src); t=time.perf_counter()
    audio=tc.convert(src,se,tgt,output_path=None,message='')
    dt=time.perf_counter()-t
    sf.write('out_ov/'+name,np.asarray(audio),tc.hps.data.sampling_rate)
    res.append({'file':name,'in_s':len(x)/r,'rtf_offline':dt/(len(x)/r)}); print(res[-1],flush=True); open('speed_ov.jsonl','a').write(json.dumps(res[-1])+'\n')

