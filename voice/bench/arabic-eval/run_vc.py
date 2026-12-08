import os, sys, json, time, numpy as np, soundfile as sf, onnxruntime as ort
from pathlib import Path
from onnx_stream import OnnxStreamingVC, CHUNK
VAR=sys.argv[1] if len(sys.argv)>1 else 'int8'
OUTD='out' if VAR=='int8' else 'out_'+VAR
import time as _t
T0=_t.time()
pick=json.load(open('pick.json'))
sp=ort.InferenceSession('speaker/speaker.int8.onnx',providers=['CPUExecutionProvider'])
print([ (i.name,i.shape) for i in sp.get_inputs()])
ref,r=sf.read('data/enwav/dev/'+pick['en'],dtype='float32'); assert r==16000
emb=sp.run(None,{sp.get_inputs()[0].name:ref[None,:]})[0]
print('emb',emb.shape)
vc=OnnxStreamingVC(Path('.'),suffix=(''if VAR=='fp32' else {'asr':'.int8','dit':'.int8','vocos':'.int8'}),threads=2,steps=2)
vc.set_target(emb)
Path(OUTD).mkdir(exist_ok=True)
res=[]
for name,txt,g in pick['ar']:
    if os.path.exists(OUTD+'/'+name): continue
    if _t.time()-T0>90: break
    x,r=sf.read('data/arwav/dev/'+name,dtype='float32'); assert r==16000
    x=x[:16000*10]
    vc.reset(); outs=[]; times=[]
    for i in range(0,len(x)-CHUNK+1,CHUNK):
        t=time.perf_counter(); o=vc.process(x[i:i+CHUNK]); times.append(time.perf_counter()-t); outs.append(o)
    y=np.concatenate(outs); sf.write(OUTD+'/'+name,y,16000)
    res.append({'file':name,'in_s':len(x)/16000,'out_s':len(y)/16000,'chunk_ms_med':float(np.median(times)*1000),'chunk_ms_max':float(max(times)*1000),'rtf':sum(times)/(len(times)*0.16)})
    print(res[-1],flush=True); open('speed_'+VAR+'.jsonl','a').write(json.dumps(res[-1])+'\n')

