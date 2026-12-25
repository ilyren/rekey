"""Drives the real exe on a real Windows desktop. Usage: python tests/smoke.py path/to/rekey.exe"""

import contextlib
import ctypes
import ctypes.wintypes
import shutil
import subprocess
import sys
import tempfile
import threading
import time
import tkinter
from pathlib import Path

user32 = ctypes.windll.user32
user32.SetProcessDPIAware()
HWND = ctypes.wintypes.HWND
user32.FindWindowW.restype = user32.GetDlgItem.restype = HWND
user32.GetDlgItem.argtypes = [HWND, ctypes.c_int]
user32.GetWindowTextW.argtypes = [HWND, ctypes.c_wchar_p, ctypes.c_int]
user32.SendMessageW.argtypes = [HWND, ctypes.c_uint, ctypes.c_size_t, ctypes.c_wchar_p]
user32.PostMessageW.argtypes = [HWND, ctypes.c_uint, ctypes.c_size_t, ctypes.c_ssize_t]

F9, F10, LEFT_SHIFT = 0x78, 0x79, 0xA0


def play(commands, script=None, timeout=20, options=(), exe=sys.argv[1]):
    args = [str(exe), "--play", *map(str, options)]
    if script is not None:
        path = Path(tempfile.mkdtemp()) / "test.rekey"
        path.write_text(script, encoding="utf-8")
        args.append(str(path))
    return subprocess.run(args, input=commands, capture_output=True, encoding="utf-8", timeout=timeout)


def check(result, code, position=None, error=""):
    assert result.returncode == code, result
    assert error in result.stderr, result
    if position:
        assert cursor() == position, cursor()


def cursor():
    point = ctypes.wintypes.POINT()
    assert user32.GetCursorPos(ctypes.byref(point))
    return point.x, point.y


def tap(key):
    KEY_UP = 2
    for flags in (0, KEY_UP):
        user32.keybd_event(key, user32.MapVirtualKeyW(key, 0), flags, 0)
        time.sleep(0.05)


def wait_for(done, problem):
    deadline = time.monotonic() + 10
    while not done():
        assert time.monotonic() < deadline, problem
        time.sleep(0.05)


check(play("move 300 200\n"), 0, (300, 200))
check(play("move 310 210 100\n"), 0, (310, 210))
check(play("x = 123\n", "x = 0\nwhile x == 0\nend\nmove x (x + 1)"), 0, (123, 124))
check(play("", "for i in 1..5\nmove (i * 10) 50\nend"), 0, (50, 50))
script = "function double(n)\nreturn n * 2\nend\nrepeat\nx = double(35)\nbreak\nend\nmove x double(x)"
check(play("", script), 0, (70, 140))
# `held` needs the hooks too, but must not keep the script running.
check(play("", "x = 60\nif held(mouse4) or held(a)\nx = 0\nend\nmove x 60"), 0, (60, 60))


def run_in_text_box(command):
    """Returns the text that arrived and the virtual-key codes that typed it."""
    window = tkinter.Tk()
    window.geometry("300x100+200+200")
    window.attributes("-topmost", True)
    box = tkinter.Entry(window)
    box.pack(fill="both", expand=True)
    codes, results = [], []
    box.bind("<KeyPress>", lambda event: codes.append(event.keycode))
    window.update()
    x, y = box.winfo_rootx() + 50, box.winfo_rooty() + 20
    commands = f"move {x} {y}\npress mouseleft\nwait 500\n{command}\nwait 500\n"
    thread = threading.Thread(target=lambda: results.append(play(commands)))
    thread.start()

    # The box handles long text more slowly than rekey sends it, so wait until nothing new has arrived for a second.
    def poll(before="", quiet=0):
        now = box.get()
        quiet = 0 if thread.is_alive() or now != before else quiet + 1
        if quiet < 20:
            window.after(50, poll, now, quiet)
        else:
            window.quit()

    poll()
    window.mainloop()
    typed = box.get()
    window.destroy()
    check(results[0], 0)
    return typed, codes


# The snowman has no key, so it has to arrive as a plain character.
typed, codes = run_in_text_box("type aB 2255!\u2603")
assert typed == "aB 2255!\u2603", (typed, codes)
# Real keys: A, Shift, B, space, 2, 2, 5, 5, Shift, 1. A plain "a" would be 97, and need no Shift for "B".
assert codes[:10] == [65, 16, 66, 32, 50, 50, 53, 53, 16, 49], codes

# Caps Lock changes while the script runs, and must not turn the letters around.
typed, codes = run_in_text_box("type a\npress capslock\nwait 200\ntype aB\npress capslock\nwait 200\ntype aB")
assert typed == "aaBaB", (typed, codes)

# Long text arrives complete and in order, although it is all sent at once.
text = "aB 2255!\u2603#" * 100
for command in ("type(0 0)", "paste"):
    typed, _ = run_in_text_box(f"{command} {text}")
    assert typed == text, (command, typed)

# F10 stops a script that holds Shift, and Shift is released.
stop = threading.Timer(3, tap, [F10])
stop.start()
check(play("", "down shift\nrepeat\nwait 10\nend"), 0)
assert not user32.GetAsyncKeyState(LEFT_SHIFT) & 0x8000, "Shift is still down"

# DLLs next to the exe are ignored. These aren't even valid, so loading one would fail.
downloads = Path(tempfile.mkdtemp())
exe = shutil.copy(sys.argv[1], downloads)
for name in ("dwmapi.dll", "uxtheme.dll"):
    (downloads / name).write_text("planted")
check(play("move 75 75\n", exe=exe), 0, (75, 75))

# Hotkeys keep a script running, so this also checks that the hooks install. Only F10 would end it.
try:
    play("", "on f6\nend", timeout=3)
    raise AssertionError("a script with a hotkey should keep running")
except subprocess.TimeoutExpired:
    pass


@contextlib.contextmanager
def open_window(*args):
    window = subprocess.Popen([sys.argv[1], *map(str, args)])
    try:
        wait_for(lambda: user32.FindWindowW("rekey", None), "the window did not open")
        yield window, user32.FindWindowW("rekey", None)
    finally:
        window.kill()
        window.wait()


def wait_for_title(hwnd, title):
    buffer = ctypes.create_unicode_buffer(1000)

    def matches():
        user32.GetWindowTextW(hwnd, buffer, len(buffer))
        return buffer.value == title

    wait_for(matches, f"the title is not {title!r}")


def editor(hwnd):
    TEXT = 20
    return user32.GetDlgItem(hwnd, TEXT)


def script_in(hwnd):
    WM_GETTEXT = 0x0D
    buffer = ctypes.create_unicode_buffer(1000)
    user32.SendMessageW(editor(hwnd), WM_GETTEXT, len(buffer), buffer)
    return buffer.value


CANCEL, YES, NO = 2, 6, 7


def answer(button):
    """Presses a button of the open question. Only questions have a Yes, so an error box doesn't count."""
    WM_COMMAND = 0x111

    def question():
        dialog = user32.FindWindowW("#32770", "rekey")
        return dialog if user32.GetDlgItem(dialog, YES) else None

    wait_for(question, "there was no question")
    user32.PostMessageW(question(), WM_COMMAND, button, 0)
    wait_for(lambda: not question(), "the question did not close")


def close(hwnd):
    WM_CLOSE = 0x10
    user32.PostMessageW(hwnd, WM_CLOSE, 0, 0)


def record_and_play_back(hwnd):
    """Records real input through the hooks, checks the script in the window, then plays it."""
    user32.SetCursorPos(400, 300)
    time.sleep(0.2)
    tap(F9)
    wait_for_title(hwnd, "Recording - rekey")
    WHEEL = 0x800
    user32.mouse_event(WHEEL, 0, 0, 120, 0)
    time.sleep(0.2)
    tap(ord("A"))
    tap(ord("B"))
    tap(F9)
    # The star shows that the recording is in the window, unsaved.
    wait_for_title(hwnd, "*Untitled - rekey")
    script = script_in(hwnd)
    # How long the waits are depends on how busy the computer is.
    lines = [line for line in script.splitlines() if not line.startswith("wait ")]
    assert lines == ["move 400 300", "scroll 1", "type ab"], script

    user32.SetCursorPos(80, 80)
    tap(F10)
    wait_for(lambda: cursor() == (400, 300), "the recording did not play")
    wait_for_title(hwnd, "*Untitled - rekey")


# An open window has F10, the key that stops scripts, so nothing else may play until it closes.
check(play("move 60 60\n"), 0, (60, 60))
with open_window() as (window, hwnd):
    time.sleep(1)
    check(play("move 1 1\n"), 1, (60, 60), "without F10")
    check(play("move 65 65\n", options=["--stop-key", "f8"]), 0, (65, 65))
    record_and_play_back(hwnd)

    # Closing asks about the unsaved recording. Cancel keeps it, No throws it away.
    script = script_in(hwnd)
    close(hwnd)
    answer(CANCEL)
    wait_for_title(hwnd, "*Untitled - rekey")
    assert script_in(hwnd) == script
    close(hwnd)
    answer(NO)
    assert window.wait(10) == 0


@contextlib.contextmanager
def open_edited_script():
    path = Path(tempfile.mkdtemp()) / "test.rekey"
    path.write_text("wait 1", encoding="utf-8")
    with open_window(path) as (window, hwnd):
        wait_for_title(hwnd, "test.rekey - rekey")
        WM_CHAR = 0x102
        user32.SendMessageW(editor(hwnd), WM_CHAR, ord("#"), None)
        wait_for_title(hwnd, "*test.rekey - rekey")
        yield window, hwnd, path


# Yes saves the changes before the window closes.
with open_edited_script() as (window, hwnd, path):
    close(hwnd)
    answer(YES)
    assert window.wait(10) == 0
    assert path.read_bytes() == b"#wait 1"

# A recording replaces the script, so it asks too. The recording itself must not end up in the file.
with open_edited_script() as (window, hwnd, path):
    tap(F9)
    wait_for_title(hwnd, "Recording - *test.rekey - rekey")
    tap(ord("A"))
    tap(F9)
    answer(YES)
    wait_for_title(hwnd, "*Untitled - rekey")
    assert "type a" in script_in(hwnd), script_in(hwnd)
    assert path.read_bytes() == b"#wait 1"

check(play("move 70 70\n"), 0, (70, 70))
check(play("", options=["--stop-key", "q"]), 1, error="--stop-key needs a function key")
utf16 = Path(tempfile.mkdtemp()) / "utf16.rekey"
utf16.write_text("wait 1", encoding="utf-16")
check(play("", options=[utf16]), 1, error="it isn't UTF-8 text")
nul = Path(tempfile.mkdtemp()) / "nul.rekey"
nul.write_bytes(b"wait 1\0wait 2")
check(play("", options=[nul]), 1, error="it isn't a text file")
check(play("", options=["--stop-key=f8"]), 1, error="unknown option")
check(play("press f10\n"), 1, error="f10 stops scripts")
# build.rs writes the icon resource by hand. This counts the icons in the exe.
assert ctypes.windll.shell32.ExtractIconExW(str(Path(sys.argv[1]).resolve()), -1, None, None, 0) == 1
check(play("jump\n"), 1, error="Input line 1: can't understand 'jump'")
check(play("", "wait 1 +"), 1, error="Line 1: expected a value")
print("ok")
