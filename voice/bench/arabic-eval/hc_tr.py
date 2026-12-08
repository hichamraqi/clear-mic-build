import json,re,os,time
from faster_whisper import WhisperModel
m=WhisperModel('small',device='cpu',compute_type='int8',cpu_threads=2)
exec(open('hc_eval.py').read().split("m=WhisperModel")[0].split("def rs")[0].split("import re\ndef norm")[1].join(["import re\ndef norm",""])) if False else None
def norm(s):
    s=re.sub(r'[\u064b-\u0652\u0640]','',s);s=re.sub(r'[إأآا]','ا',s);s=s.replace('ى','ي').replace('ة','ه');s=re.sub(r'[^\w\s]',' ',s);return ' '.join(s.split())
cf='hc_cache.json';cache=json.load(open(cf))
T0=time.time()
for i in range(4):
  for d in ('hc/','hc_vc2/','hc_ov/'):
    p=d+f'seg{i}.wav'
    if p in cache: continue
    if time.time()-T0>60: raise SystemExit
    seg,_=m.transcribe(p,language='ar',beam_size=1,condition_on_previous_text=False,max_new_tokens=150)
    cache[p]=norm(' '.join(s.text for s in seg));json.dump(cache,open(cf,'w'),ensure_ascii=False);print(p,flush=True)
