import sys, json, re, time, soundfile as sf
OUT=sys.argv[1] if len(sys.argv)>1 else 'out'
CACHE=OUT+'_cache.json'
T0=time.time()
from faster_whisper import WhisperModel
pick=json.load(open('pick.json'))
m=WhisperModel('small',device='cpu',compute_type='int8',cpu_threads=2)
def norm(s):
    s=re.sub(r'[\u064b-\u0652\u0640]','',s)           # diacritics, tatweel
    s=re.sub(r'[إأآا]','ا',s); s=s.replace('ى','ي').replace('ة','ه')
    s=re.sub(r'[^\w\s]',' ',s); return ' '.join(s.split())
def ed(a,b):
    d=list(range(len(b)+1))
    for i in range(1,len(a)+1):
        p=d[:]; d[0]=i
        for j in range(1,len(b)+1):
            d[j]=min(p[j]+1,d[j-1]+1,p[j-1]+(a[i-1]!=b[j-1]))
    return d[-1]
import os
cache=json.load(open(CACHE)) if os.path.exists(CACHE) else {}
def tr(path):
    if path in cache: return cache[path]
    r=_tr(path); cache[path]=r; json.dump(cache,open(CACHE,'w'),ensure_ascii=False); return r
def _tr(path):
    seg,_=m.transcribe(path,language='ar',beam_size=1,vad_filter=False)
    return norm(' '.join(s.text for s in seg))
rows=[]; tot={'src':[0,0,0,0],'cv':[0,0,0,0]}
for name,txt,g in pick['ar']:
    ref=norm(txt)
    # reference for 10 s truncation: compare only against words heard in clips <=10s; use full ref for clips under 10 s
    x,_=sf.read('data/arwav/dev/'+name); dur=len(x)/16000
    if dur>10: continue
    if time.time()-T0>95: continue
    for k,p in (('src','data/arwav/dev/'+name),('cv',OUT+'/'+name)):
        h=tr(p); w=ed(ref.split(),h.split()); c=ed(list(ref),list(h))
        tot[k][0]+=w; tot[k][1]+=len(ref.split()); tot[k][2]+=c; tot[k][3]+=len(ref)
        rows.append((name,k,w,len(ref.split())))
    print(name,dur,flush=True)
for k,v in tot.items(): print(k,'WER %.3f CER %.3f'%(v[0]/v[1],v[2]/v[3]),'words',v[1])
json.dump(tot,open('asr_'+OUT+'.json','w'))
