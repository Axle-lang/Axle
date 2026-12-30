import json,os,re,shutil,zipfile,subprocess
R='./'; W=R+'target/work/'
A=R+'.claude/audit/reviews/2026-12-29-ownership-branch/'
r=json.load(open(W+'lot7/measure.json'))
rows=[];bad=[]
os.makedirs(A+'leaks',exist_ok=True); os.makedirs(A+'harness',exist_ok=True)
for p,v in sorted(r.items()):
    e=[x[4] for x in v.values()]
    if 'internal' in e: bad.append(p); continue
    if any(x[0] is None or x[1]<0 for x in v.values()): continue
    if all(x[1]==x[2] for x in v.values()): continue
    n=re.sub(r'^lot7/','',p).replace('/','__'); shutil.copyfile(W+p,A+'leaks/'+n)
    rows.append((n,v['0'],v['2']))
with open(A+'leaks.md','w',encoding='utf-8',newline='\n') as f:
    f.write('# Programs that still leak\n\nMeasured on 2026-12-29 on `fix/perf-and-leaks`, #723 and #724 applied. A cell is blocks\nallocated / blocks freed. None of them frees twice. The source is in `leaks/`.\nA program made for #723 may leak on purpose: the safe direction.\n\n| Program | `-O 0` | `-O 2` |\n|---|---|---|\n')
    for n,a,b in rows: f.write(f'| `{n}` | {a[1]}/{a[2]} | {b[1]}/{b[2]} |\n')
for s in ['lexnew/measure.py','lexnew/leaklist.py','lexnew/archive.py','lexnew/longfor.py','lexnew/ed.py','lexnew/pick.py','lexnew/leakfn.py','lexnew/prod_diff.py','perf/same3.py','lot7/armb/go.sh','lot7/str/peak.py','ir/count.py','lot7/acc/gen.py','lot7/acc/gen2.py','lot7/pop/gen.py']:
    if os.path.exists(W+s): shutil.copyfile(W+s,A+'harness/'+s.split('/',1)[1].replace('/','_'))
    else: print('missing',s)
Z='~/.claude/projects/C--Users-users-RustroverProjects-axle/archive/'; os.makedirs(Z,exist_ok=True); n=0
with zipfile.ZipFile(Z+'axle-probes-2026-12-29.zip','w',zipfile.ZIP_DEFLATED) as z:
    for d,ds,fs in os.walk(W):
        ds[:]=[x for x in ds if x not in('floors','floors-target','measure') and not x.startswith('round')]
        for f in fs:
            q=os.path.join(d,f)
            if f.endswith(('.axle','.py','.sh','.md','.txt','.json')) and os.path.getsize(q)<300000: z.write(q,os.path.relpath(q,W)); n+=1
print(len(rows),'leaks',n,'zipped',os.path.getsize(Z+'axle-probes-2026-12-29.zip')//1024,'KB')
for p in bad:
    t=subprocess.run([W+'perf/lot7_bv.exe','build',W+p,'-o',W+'x_a.exe'],capture_output=True); t=re.sub(r'\x1b\[[0-9;]*m','',(t.stdout+t.stderr).decode('utf-8','replace'))
    if 'PARSE' in t: continue
    print(p,[l for l in t.splitlines() if 'rror' in l][:1])
