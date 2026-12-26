from pathlib import Path
import ctypes as C,os,sys,time,subprocess
root=Path(sys.argv[1]);exe=root/sys.argv[2];label=sys.argv[3];fixture=Path(sys.argv[4]);kind=sys.argv[5]; assert os.environ.get('PRIVATE_BRUSH')=='1' and os.environ['DISPLAY'].startswith(':')
X=C.CDLL('libX11.so.6');T=C.CDLL('libXtst.so.6');X.XOpenDisplay.restype=C.c_void_p;X.XOpenDisplay.argtypes=[C.c_char_p];d=X.XOpenDisplay(None);assert d
X.XFlush.argtypes=[C.c_void_p]; T.XTestFakeMotionEvent.argtypes=[C.c_void_p,C.c_int,C.c_int,C.c_int,C.c_ulong];T.XTestFakeButtonEvent.argtypes=[C.c_void_p,C.c_uint,C.c_int,C.c_ulong]
def click(x,y,b=1,delay=.06):
 T.XTestFakeMotionEvent(d,0,x,y,0);T.XTestFakeButtonEvent(d,b,1,0);T.XTestFakeButtonEvent(d,b,0,0);X.XFlush(d);time.sleep(delay)
def shot(name):
 subprocess.run(['ffmpeg','-loglevel','error','-y','-f','x11grab','-video_size','1280x900','-i',os.environ['DISPLAY']+'+0,0','-frames:v','1','-threads','1',str(root/(label+'-'+name+'.png'))],check=True)
with (root/(label+'.log')).open('wb') as log:
 app=subprocess.Popen([str(exe),str(fixture),'--proof'],stdout=log,stderr=subprocess.STDOUT)
 def phase(name):log.write(('PHASE '+name+'\n').encode());log.flush()
 def ready():
  for _ in range(200):
   ls=(root/(label+'.log')).read_text().splitlines();req=[l for l in ls if l.startswith('REQUEST,')];rdy=[l for l in ls if l.startswith('READY,')];
   if req and rdy and req[-1].split(',')[1]==rdy[-1].split(',')[1]:return
   time.sleep(.005)
  raise RuntimeError('worker did not settle '+label)
 try:
  for _ in range(600):
   if b'VIEWER scene ready' in (root/(label+'.log')).read_bytes():break
   if app.poll() is not None:raise RuntimeError('viewer exited '+label)
   time.sleep(.05)
  else:raise RuntimeError('no scene ready '+label)
  time.sleep(.15)
  if kind=='aggregate':
   def cycle():click(500,239);click(500,239,7);click(500,239,6);click(374,142)
   phase('warm')
   for _ in range(6):cycle()
   phase('measure')
   for _ in range(25):cycle()
  else:
   phase('warm')
   for _ in range(4):click(730,200)
   for i in range(12):click(625 if i%2==0 else 730,200)
   phase('selection')
   for i in range(40):click(625 if i%2==0 else 730,200)
   if kind=='head':
    phase('activation')
    for i in range(10):
     previous=[l for l in (root/(label+'.log')).read_text().splitlines() if l.startswith('REQUEST,')]
     click(250,309)
     for _ in range(200):
      req=[l for l in (root/(label+'.log')).read_text().splitlines() if l.startswith('REQUEST,')]
      if len(req)>len(previous):break
      time.sleep(.005)
     assert len(req)>len(previous)
     ready()
     click(442,142,1,.12)
  phase('end')
  shot('final')
 finally:
  app.terminate()
  try:app.wait(timeout=3)
  except subprocess.TimeoutExpired:app.kill();app.wait()
X.XCloseDisplay.argtypes=[C.c_void_p];X.XCloseDisplay(d)
