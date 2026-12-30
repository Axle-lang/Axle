"""pick.py <path>              list the hunks between the index and the working file
pick.py <path> 1,3,5         stage those hunks alone (or `all`)
The staged blob is rebuilt line by line from the index version."""
import sys,re,subprocess
def git(*a,inp=None):
    r=subprocess.run(['git',*a],input=inp,capture_output=True); assert r.returncode==0,(a,r.stderr.decode()); return r.stdout
path=sys.argv[1]
hunks=[]
for l in git('diff','-U0','--no-color','--',path).decode('utf8').split('\n'):
    m=re.match(r'^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@',l)
    if m: hunks.append(dict(o=int(m[1]),n=int(m[2] or 1),add=[],rem=[]))
    elif hunks and l[:1]=='+': hunks[-1]['add'].append(l[1:])
    elif hunks and l[:1]=='-': hunks[-1]['rem'].append(l[1:])
if len(sys.argv)<3:
    for i,h in enumerate(hunks,1): print(f"#{i} @{h['o']} -{len(h['rem'])} +{len(h['add'])}: "+(h['add'] or h['rem'])[0].strip()[:110])
    sys.exit()
want=range(1,len(hunks)+1) if sys.argv[2]=='all' else [int(x) for x in sys.argv[2].split(',')]
old=git('show',':'+path).decode('utf8').split('\n'); strip=lambda s:s.rstrip('\r'); out=[]; pos=0
for i,h in enumerate(hunks,1):
    start=h['o']-1 if h['n'] else h['o']
    out+=old[pos:start]; block=old[start:start+h['n']]
    assert [strip(x) for x in block]==[strip(x) for x in h['rem']],(path,i)
    out+=[strip(x) for x in h['add']] if i in want else block
    pos=start+h['n']
mode=git('ls-files','-s','--',path).split()[0].decode()
sha=git('hash-object','-w','--stdin',inp='\n'.join(out+old[pos:]).encode('utf8')).decode().strip()
git('update-index','--cacheinfo',f'{mode},{sha},{path}')
