import sys,re,subprocess
src=open(sys.argv[1],encoding='utf-8').read(); exe=sys.argv[2]; out=sys.argv[3]
head,main=src.split('fn main() : i32 {')
for i,line in enumerate(l for l in main.splitlines() if '${' in l):
    f=f'{out}/leak{i}.axle'; open(f,'w',encoding='utf-8').write(head+'fn main() : i32 {\n'+line+'\n return 0;\n}\n')
    subprocess.run([exe,'build',f,'-O','0','--alloc-stats','-o',f'{out}/leak{i}.exe'],capture_output=True)
    r=subprocess.run([f'{out}/leak{i}.exe'],capture_output=True,text=True,encoding='utf-8')
    m=re.search(r'allocs=(\d+).*?frees=(\d+)',r.stdout+r.stderr); print(line.strip(),m and m.groups())
