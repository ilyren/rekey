"""Drives the real exe on a real Windows desktop. Usage: python tests/smoke.py path/to/rekey.exe"""

import ctypes
import ctypes.wintypes
import subprocess
import sys
import tempfile
from pathlib import Path

user32 = ctypes.windll.user32
user32.SetProcessDPIAware()


def play(commands, script=None, timeout=20):
    args = [sys.argv[1], "--play"]
    if script is not None:
        path = Path(tempfile.mkdtemp()) / "test.rekey"
        path.write_text(script, encoding="utf-8")
        args.append(str(path))
    return subprocess.run(args, input=commands, capture_output=True, encoding="utf-8", timeout=timeout)


def check(result, code, position=None, error=""):
    assert result.returncode == code, result
    assert error in result.stderr, result
    if position:
        point = ctypes.wintypes.POINT()
        assert user32.GetCursorPos(ctypes.byref(point))
        assert (point.x, point.y) == position, (point.x, point.y)


check(play("move 300 200\n"), 0, (300, 200))
check(play("move 310 210 100\n"), 0, (310, 210))
check(play("x = 123\n", "x = 0\nwhile x == 0\nend\nmove x (x + 1)"), 0, (123, 124))
check(play("", "for i in 1..5\nmove (i * 10) 50\nend"), 0, (50, 50))
# Hotkeys keep a script running, so this also checks that the hooks install. Only F10 would end it.
try:
    play("", "on f6\nend", timeout=3)
    raise AssertionError("a script with a hotkey should keep running")
except subprocess.TimeoutExpired:
    pass
check(play("jump\n"), 1, error="Input line 1: can't understand 'jump'")
check(play("", "wait 1 +"), 1, error="Line 1: expected a value")
print("ok")
