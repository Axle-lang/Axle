"""The production half of the diff: what is under `#[cfg(test)]` and in test files left out, and the plain retypes."""
import re,subprocess,sys
T='FieldIndex|VariantIndex|TraitMethodIndex|TypeParamIndex'
for f in subprocess.run(['git','diff','--name-only','--',*sys.argv[1:]],capture_output=True,text=True).stdout.split():
    if not f.endswith('.rs') or re.search(r'tests?(/|\.rs)|testkit',f): continue
    src=open(f,encoding='utf8').read(); m=re.search(r'#\[cfg\(test\)\]\r?\n(pub\S* )?mod ',src); lim=src[:m.start()].count('\n')+1 if m else 10**9
    d=subprocess.run(['git','diff','-U0','--',f],capture_output=True,text=True,encoding='utf8').stdout.split('\n'); keep=[]
    for h in re.split(r'(?m)^(?=@@ )','\n'.join(d))[1:]:
        at=int(re.match(r'@@ -\S+ \+(\d+)',h).group(1))
        if at>=lim: continue
        L=[l for l in h.split('\n')[1:] if l]
        old=''.join(l[1:].strip() for l in L if l[0]=='-'); new=''.join(l[1:].strip() for l in L if l[0]=='+')
        n=re.sub(r'\b('+T+r')\b','u32',new); n=re.sub(r'(\w+)\.index\(\)',r'\1 as usize',n); norm=lambda x:re.sub(r'[\s,*]','',x)
        if norm(n)==norm(old) or re.fullmatch(r'(use axle_hir_core::positions::[^;]*;)*',new) and not old: continue
        keep.append((at,L))
    if keep:
        print('##',f.replace('crates/','')); 
        for at,L in keep: print(at); print('\n'.join(l[:150] for l in L))
