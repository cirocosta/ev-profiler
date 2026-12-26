from pathlib import Path
import ctypes as C,os,sys,time,subprocess
root=Path(sys.argv[1]);exe=root/sys.argv[2];label=sys.argv[3];fixture=Path(sys.argv[4]); assert os.environ.get('PRIVATE_BRUSH')=='1' and os.environ['DISPLAY'].startswith(':')
X=C.CDLL('libX11.so.6');T=C.CDLL('libXtst.so.6');X.XOpenDisplay.restype=C.c_void_p;X.XOpenDisplay.argtypes=[C.c_char_p];d=X.XOpenDisplay(None);assert d
X.XFlush.argtypes=[C.c_void_p]; T.XTestFakeMotionEvent.argtypes=[C.c_void_p,C.c_int,C.c_int,C.c_int,C.c_ulong];T.XTestFakeButtonEvent.argtypes=[C.c_void_p,C.c_uint,C.c_int,C.c_ulong]
def click(x,y,b=1,delay=.12):
 T.XTestFakeMotionEvent(d,0,x,y,0);T.XTestFakeButtonEvent(d,b,1,0);T.XTestFakeButtonEvent(d,b,0,0);X.XFlush(d);time.sleep(delay)
def shot(name):
 subprocess.run(['ffmpeg','-loglevel','error','-y','-f','x11grab','-video_size','1280x900','-i',os.environ['DISPLAY']+'+0,0','-frames:v','1','-threads','1',str(root/(label+'-'+name+'.png'))],check=True)
with (root/(label+'.log')).open('wb') as log:
 app=subprocess.Popen([str(exe),str(fixture),'--proof'],stdout=log,stderr=subprocess.STDOUT)
 try:
  for _ in range(500):
   if b'VIEWER scene ready' in (root/(label+'.log')).read_bytes():break
   if app.poll() is not None:raise RuntimeError('viewer exited')
   time.sleep(.05)
  else:raise RuntimeError('no scene ready')
  time.sleep(.2);shot('initial');click(442,142);time.sleep(.3);shot('overview')
  click(522,142);time.sleep(.2)
  for _ in range(8):click(650,305,6,.08)
  time.sleep(.3);shot('ui-pan')
  # passive strip click, no selected occurrence or aggregate change
  click(640,280);shot('ui-strip-click')
  click(307,142);time.sleep(.3);shot('display-full')
  click(522,142);time.sleep(.2)
  for _ in range(8):click(650,305,6,.08)
  time.sleep(.3);shot('display-pan')
  click(441,142);time.sleep(.3);shot('return-aggregate')
 finally:
  app.terminate()
  try:app.wait(timeout=3)
  except subprocess.TimeoutExpired:app.kill();app.wait()
X.XCloseDisplay.argtypes=[C.c_void_p];X.XCloseDisplay(d)
