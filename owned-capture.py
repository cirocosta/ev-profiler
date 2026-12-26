from pathlib import Path
import subprocess,json,time,re
w=Path(__file__).parent; cli=w/'head-cli'
def query(out,pid):
 q=subprocess.run([str(cli),'top',str(out),'--track','all','--json','--limit','0'],capture_output=True,text=True,check=True)
 (w/(out.name+'-top.json')).write_text(q.stdout)
 j=json.loads(q.stdout)
 tracks=j['recording']['tracks']
 assert tracks and all(t.get('pid')==pid and t.get('process')=='owned-cpu' for t in tracks),tracks
 burn=next(r for r in j['functions']['rows'] if 'owned_cpu_burn' in r['name'])
 return sum(t['samples'] for t in tracks),burn['total']
for arm,template in [('default-a',[]),('explicit-a',['--template','Time Profiler']),('explicit-b',['--template=Time Profiler']),('default-b',[])]:
 child=subprocess.Popen([str(w/'owned-cpu')],stdout=subprocess.PIPE,stderr=subprocess.PIPE,text=True)
 try:
  line=child.stdout.readline().strip();assert line==f'OWNED_PY_CHILD pid={child.pid}' and child.poll() is None
  out=w/('attach-'+arm); start=time.monotonic()
  p=subprocess.run([str(cli),'record',str(out),'--time-limit','1200ms',*template,'--attach',str(child.pid)],capture_output=True,text=True,timeout=40)
  elapsed=time.monotonic()-start;alive=child.poll() is None
  (w/(out.name+'.log')).write_text(f'pid={child.pid} cli_exit={p.returncode} alive_after={alive} elapsed_s={elapsed:.6f}\n{p.stdout}\n{p.stderr}')
  assert p.returncode==0 and alive,(p.returncode,p.stderr)
  samples,total=query(out,child.pid); print(arm,'pid',child.pid,'samples',samples,'burn_ns',total,'record_wall_s',round(elapsed,3),'child_alive',alive,flush=True)
 finally:
  if child.poll() is None:
   child.terminate()
   try:child.wait(timeout=2)
   except subprocess.TimeoutExpired:child.kill();child.wait()
# Explicit custom option + launch, target remains the synthetic child only.
out=w/'launch-explicit';start=time.monotonic()
p=subprocess.run([str(cli),'record',str(out),'--time-limit','1200ms','--template','Time Profiler','--',str(w/'owned-cpu')],capture_output=True,text=True,timeout=40)
elapsed=time.monotonic()-start
(w/(out.name+'.log')).write_text(f'cli_exit={p.returncode} elapsed_s={elapsed:.6f}\n{p.stdout}\n{p.stderr}')
assert p.returncode==0,(p.returncode,p.stderr)
pid=int(re.search(r'OWNED_PY_CHILD pid=(\d+)',p.stdout)[1])
samples,total=query(out,pid);print('launch-explicit pid',pid,'samples',samples,'burn_ns',total,'record_wall_s',round(elapsed,3),flush=True)
