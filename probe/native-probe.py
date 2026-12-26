import ctypes as C, os, pathlib, subprocess, sys, time
root=pathlib.Path(sys.argv[1])
exe=root/sys.argv[2]
label=sys.argv[3]
fixture=pathlib.Path(sys.argv[4])
assert os.environ.get("DISPLAY","").startswith(":") and os.environ.get("PRIVATE_BRUSH")=="1"
X=C.CDLL('libX11.so.6'); T=C.CDLL('libXtst.so.6')
X.XOpenDisplay.restype=C.c_void_p; X.XOpenDisplay.argtypes=[C.c_char_p]
d=X.XOpenDisplay(None); assert d
X.XFlush.argtypes=[C.c_void_p]; X.XKeysymToKeycode.argtypes=[C.c_void_p,C.c_ulong]; X.XKeysymToKeycode.restype=C.c_ubyte
T.XTestFakeKeyEvent.argtypes=[C.c_void_p,C.c_uint,C.c_int,C.c_ulong]; T.XTestFakeMotionEvent.argtypes=[C.c_void_p,C.c_int,C.c_int,C.c_int,C.c_ulong]; T.XTestFakeButtonEvent.argtypes=[C.c_void_p,C.c_uint,C.c_int,C.c_ulong]
def flush(delay=.1): X.XFlush(d); time.sleep(delay)
def move(x,y): T.XTestFakeMotionEvent(d,0,x,y,0); flush()
def key(sym,down): T.XTestFakeKeyEvent(d,X.XKeysymToKeycode(d,sym),int(down),0); flush()
def button(down): T.XTestFakeButtonEvent(d,1,int(down),0); flush()
def shot(name):
 out=root/(label+'-'+name+'.png')
 subprocess.run(['ffmpeg','-loglevel','error','-y','-f','x11grab','-video_size','1280x900','-i',os.environ['DISPLAY']+'+0,0','-frames:v','1','-threads','1',str(out)],check=True)
with (root/(label+'.log')).open('wb') as log:
 app=subprocess.Popen([str(exe),str(fixture),'--proof'],stdout=log,stderr=subprocess.STDOUT)
 try:
  for _ in range(300):
   if b'VIEWER scene ready' in (root/(label+'.log')).read_bytes(): break
   if app.poll() is not None: raise RuntimeError('viewer exited')
   time.sleep(.05)
  else: raise RuntimeError('no scene ready')
  time.sleep(.15); shot('initial')
  def phase(name):
   log.write(('PHASE '+name+'\n').encode()); log.flush()
  x1,x2,y=335,701,295
  phase('begin'); move(x1,y); key(0xffe1,True); button(True); move(x1+10,y)
  phase('motion');
  for i in range(1,41): move(x1+(x2-x1)*i//40,y)
  phase('commit'); button(False); key(0xffe1,False); time.sleep(.3)
  phase('cancel'); move(x2,y); key(0xffe1,True); button(True); move(x1,y); key(0xff1b,True); key(0xff1b,False); button(False); key(0xffe1,False); time.sleep(.15)
  phase('done')
 finally:
  app.terminate()
  try: app.wait(timeout=3)
  except subprocess.TimeoutExpired: app.kill(); app.wait()
X.XCloseDisplay.argtypes=[C.c_void_p]; X.XCloseDisplay(d)
