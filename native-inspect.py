from pathlib import Path
import ctypes as C,os,sys,time,subprocess
root=Path(sys.argv[1]);assert os.environ.get('PRIVATE_BRUSH')=='1'
X=C.CDLL('libX11.so.6');T=C.CDLL('libXtst.so.6');X.XOpenDisplay.restype=C.c_void_p;X.XOpenDisplay.argtypes=[C.c_char_p];d=X.XOpenDisplay(None);assert d
X.XFlush.argtypes=[C.c_void_p]; T.XTestFakeMotionEvent.argtypes=[C.c_void_p,C.c_int,C.c_int,C.c_int,C.c_ulong];T.XTestFakeButtonEvent.argtypes=[C.c_void_p,C.c_uint,C.c_int,C.c_ulong]
def click(x,y,b=1,delay=.15):
 T.XTestFakeMotionEvent(d,0,x,y,0);T.XTestFakeButtonEvent(d,b,1,0);T.XTestFakeButtonEvent(d,b,0,0);X.XFlush(d);time.sleep(delay)
def shot(name):
 subprocess.run(['ffmpeg','-loglevel','error','-y','-f','x11grab','-video_size','1280x900','-i',os.environ['DISPLAY']+'+0,0','-frames:v','1','-threads','1',str(root/(name+'.png'))],check=True)
def wait_input(name):
 path=root/name
 for _ in range(600):
  if path.exists():
   vals=path.read_text().split();return tuple(map(int,vals))
  time.sleep(.1)
 raise RuntimeError('timeout waiting '+name)
with (root/'native-inspect.log').open('wb') as log:
 app=subprocess.Popen([str(root/'head-viewer'),str(Path.home()/'workspace/dot-scratch/profiler-presentation.pe8uXa/actual-writer.json'),'--proof'],stdout=log,stderr=subprocess.STDOUT)
 try:
  for _ in range(500):
   if b'VIEWER scene ready' in (root/'native-inspect.log').read_bytes():break
   if app.poll() is not None:raise RuntimeError('viewer exited')
   time.sleep(.05)
  else:raise RuntimeError('no scene ready')
  time.sleep(.2);shot('initial')
  for _ in range(4):click(730,200)
  shot('selected-draw')
  click(*wait_input('focus-coordinates'));time.sleep(.2);shot('focused-frame')
  click(442,142);time.sleep(.3);shot('returned-aggregate')
  # Switch to the different thread, explicitly select same row; timing retained, no jump.
  click(302,142)
  for _ in range(4):click(730,200)
  shot('different-thread')
 finally:
  app.terminate()
  try:app.wait(timeout=3)
  except subprocess.TimeoutExpired:app.kill();app.wait()
X.XCloseDisplay.argtypes=[C.c_void_p];X.XCloseDisplay(d)
