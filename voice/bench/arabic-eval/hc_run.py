import os,sys,json,time,numpy as np,soundfile as sf,onnxruntime as ort
from pathlib import Path
T0=time.time(); which=sys.argv[1]
segs=[f'seg{i}.wav' for i in range(4)]
pick=json.load(open('pick.json'))
if which=='vc2':
    from onnx_stream import OnnxStreamingVC,CHUNK
    sp=ort.InferenceSession('speaker/speaker.int8.onnx',providers=['CPUExecutionProvider'])
    ref,_=sf.read('data/enwav/dev/'+pick['en'],dtype='float32')
    emb=sp.run(None,{sp.get_inputs()[0].name:ref[None,:]})[0]
    vc=OnnxStreamingVC(Path('.'),suffix={'asr':'.int8','dit':'.int8','vocos':'.int8'},threads=2,steps=2); vc.set_target(emb)
    for n in segs:
        if os.path.exists('hc_vc2/'+n): continue
        if time.time()-T0>80: break
        x,_=sf.read('hc/'+n,dtype='float32'); vc.reset(); o=[]
        for i in range(0,len(x)-CHUNK+1,CHUNK): o.append(vc.process(x[i:i+CHUNK]))
        sf.write('hc_vc2/'+n,np.concatenate(o),16000); print(n,flush=True)
else:
    import types,torch
    sys.path.insert(0,'ov')
    _w=types.ModuleType('wavmark');_w.load_model=lambda:types.SimpleNamespace(to=lambda d:None);sys.modules['wavmark']=_w
    _l=torch.load;torch.load=lambda *a,**k:_l(*a,**{**k,'weights_only':True})
    from openvoice.api import ToneColorConverter
    tc=ToneColorConverter('ovck/config.json',device='cpu');tc.load_ckpt('ovck/checkpoint.pth')
    tgt=tc.extract_se('data/enwav/dev/'+pick['en'])
    for n in segs:
        if os.path.exists('hc_ov/'+n): continue
        if time.time()-T0>70: break
        se=tc.extract_se('hc/'+n); a=tc.convert('hc/'+n,se,tgt,output_path=None,message='')
        sf.write('hc_ov/'+n,np.asarray(a),tc.hps.data.sampling_rate); print(n,flush=True)
