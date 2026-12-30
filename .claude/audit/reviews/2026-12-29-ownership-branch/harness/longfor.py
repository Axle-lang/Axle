import subprocess,re
d=subprocess.run(['git','diff','-U0','068a26272b','--','crates/**/*.rs'],capture_output=True,text=True,encoding='utf-8').stdout
f=None;n=0
for l in d.splitlines():
    if l.startswith('+++'): f=l[6:]
    elif l.startswith('@@'): n=int(re.search(r'\+(\d+)',l).group(1))-1
    elif l.startswith('+'):
        n+=1
        if re.match(r'\+\s*(for .+ in|while let|(\} else )?if let|match) ?.*[^{};,]$',l) and '//' not in l: print(f'{f}:{n}: {l[1:].strip()[:100]}')
