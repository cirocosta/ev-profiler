"""Run only in an explicitly private 1280x900 Xvfb display (see README)."""
import ctypes as C
import os
from pathlib import Path
import subprocess
import sys
import time
from PIL import ImageGrab

if os.environ.get("EVP_VIEWER_PRIVATE_X11") != "1" or not os.environ.get("DISPLAY"):
    raise SystemExit("run only in a private Xvfb display")
root = Path(__file__).resolve().parent.parent
out = Path(sys.argv[1]).resolve()
out.mkdir(parents=True)
with (out / "native.log").open("wb") as log:
    process = subprocess.Popen(
        [root / "target/debug/ev-profiler-viewer", root / "example.folded", "--proof"],
        stdout=log, stderr=subprocess.STDOUT,
    )
    try:
        for _ in range(100):
            if "VIEWER scene ready: total=108 rows=4 visible_bars=6" in (out / "native.log").read_text():
                break
            if process.poll() is not None:
                raise RuntimeError((out / "native.log").read_text())
            time.sleep(0.1)
        else:
            raise RuntimeError("scene did not become ready")
        time.sleep(0.3)
        x11, xtest = C.CDLL("libX11.so.6"), C.CDLL("libXtst.so.6")
        x11.XOpenDisplay.restype = C.c_void_p
        x11.XOpenDisplay.argtypes = [C.c_char_p]
        x11.XFlush.argtypes = [C.c_void_p]
        x11.XCloseDisplay.argtypes = [C.c_void_p]
        xtest.XTestFakeMotionEvent.argtypes = [C.c_void_p, C.c_int, C.c_int, C.c_int, C.c_ulong]
        xtest.XTestFakeButtonEvent.argtypes = [C.c_void_p, C.c_uint, C.c_int, C.c_ulong]
        display = x11.XOpenDisplay(None)
        assert display
        def shot(name):
            image = ImageGrab.grab(xdisplay=os.environ["DISPLAY"]).convert("RGB")
            assert image.size == (1280, 900)
            image.save(out / name)
            return image
        def click(x, y, button=1, count=1):
            xtest.XTestFakeMotionEvent(display, 0, x, y, 0)
            for _ in range(count):
                xtest.XTestFakeButtonEvent(display, button, 1, 0)
                xtest.XTestFakeButtonEvent(display, button, 0, 0)
            x11.XFlush(display)
            time.sleep(0.4)
        try:
            before = shot("viewer-before.png")
            # Locate the fixture's red draw bar at the existing click column.
            # The header can gain a caption without changing the scene.
            red = (231, 111, 81)
            draw_rows = [y for y in range(180, before.height)
                         if before.getpixel((500, y)) == red]
            assert draw_rows and draw_rows == list(range(draw_rows[0], draw_rows[-1] + 1))
            draw_y = draw_rows[len(draw_rows) // 2]
            def red_width(image):
                return sum(image.getpixel((x, draw_y)) == red for x in range(152, 1128))
            click(500, draw_y)
            zoom = shot("viewer-zoom.png")
            # X11 buttons 7/6 are horizontal wheel right/left. Pan within the
            # existing zoom, then reverse to the original visible range.
            click(500, draw_y, button=7, count=4)
            pan = shot("viewer-pan.png")
            click(500, draw_y, button=6, count=4)
            reversed_pan = shot("viewer-pan-reversed.png")
            click(374, 142)
            fit = shot("viewer-fit.png")
            counts = tuple(red_width(image) for image in (before, zoom, pan, reversed_pan, fit))
            print("draw-red widths, initial/zoom/pan/reverse/Fit:", counts)
            assert counts[1] > counts[0] + 200
            assert counts[1] > counts[2] + 50
            assert counts[1] == counts[3]
            assert counts[0] == counts[4]
        finally:
            x11.XCloseDisplay(display)
    finally:
        process.terminate()
        try:
            process.wait(timeout=1)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait()
