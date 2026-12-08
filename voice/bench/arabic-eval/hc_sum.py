import json,numpy as np,soundfile as sf,onnxruntime as ort,scipy.signal as ss
c=json.load(open('hc_cache.json'))
def ed(a,b):
    d=list(range(len(b)+1))
    for i in range(1,len(a)+1):
        p=d[:];d[0]=i
        for j in range(1,len(b)+1): d[j]=min(p[j]+1,d[j-1]+1,p[j-1]+(a[i-1]!=b[j-1]))
    return d[-1]
def rs(p):
    x,r=sf.read(p,dtype='float32')
    return x if r==16000 else ss.resample_poly(x,16000,r).astype('float32')
sp=ort.InferenceSession('speaker/speaker.int8.onnx',providers=['CPUExecutionProvider'])
def emb(x): e=sp.run(None,{sp.get_inputs()[0].name:x[None,:]})[0][0];return e/np.linalg.norm(e)
pick=json.load(open('pick.json'));tgt=emb(rs('data/enwav/dev/'+pick['en']))
tot={}
for i in range(4):
    n=f'seg{i}.wav';ref=c['hc/'+n];se=emb(rs('hc/'+n))
    for k,d in (('MeanVC2 int8','hc_vc2/'),('OpenVoice V2','hc_ov/')):
        h=c[d+n];cer=ed(list(ref),list(h))/max(1,len(ref));wer=ed(ref.split(),h.split())/max(1,len(ref.split()));y=emb(rs(d+n))
        tot.setdefault(k,[]).append((cer,wer,float(y@tgt),float(y@se)))
for k,t in tot.items():print(k,'CER %.3f WER %.3f sim_target %.2f sim_source %.2f'%tuple(np.mean(t,axis=0)),[round(x[0],2) for x in t])
print('hicham ref words',sum(len(c[f'hc/seg{i}.wav'].split()) for i in range(4)))
