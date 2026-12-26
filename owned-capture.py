from pathlib import Path
import subprocess,time,json
w=Path(__file__).parent; cli=w/'head-cli'
child=subprocess.Popen([str(w/'owned-cpu')],stdout=subprocess.PIPE,stderr=subprocess.PIPE,text=True)
try:
 line=child.stdout.readline().strip(); assert line==f'OWNED_PY_CHILD pid={child.pid}' and child.poll() is None
 out=w/'final-blank-time'
 argv=[str(cli),'record',str(out),'--template','Blank','--instrument=Time Profiler','--time-limit','1200ms','--attach',str(child.pid)]
 start=time.monotonic(); p=subprocess.run(argv,capture_output=True,text=True,timeout=40)
 elapsed=time.monotonic()-start;alive=child.poll() is None
 (w/'final-blank-time.log').write_text(f'argv={argv!r}\npid={child.pid} exit={p.returncode} elapsed_s={elapsed:.6f} child_alive={alive}\n{p.stdout}\n{p.stderr}')
 print((w/'final-blank-time.log').read_text())
 assert p.returncode==0 and alive and (out/'recording.trace').is_dir() and (out/'samples.xml').is_file()
 q=subprocess.run([str(cli),'top',str(out),'--track','all','--json','--limit','0'],capture_output=True,text=True,check=True)
 (w/'final-blank-top.json').write_text(q.stdout)
 j=json.loads(q.stdout);tracks=j['recording']['tracks']
 assert tracks and all(t.get('pid')==child.pid and t.get('process')=='owned-cpu' and t.get('kind')=='points' and t.get('unit')=='time' for t in tracks),tracks
 print('tracks',[(t['pid'],t['samples']) for t in tracks])
 print('burn',next(r for r in j['functions']['rows'] if 'owned_cpu_burn' in r['name']))
finally:
 if child.poll() is None:
  child.terminate()
  try:child.wait(timeout=2)
  except subprocess.TimeoutExpired:child.kill();child.wait()
 print('cleaned owned child',child.returncode)
