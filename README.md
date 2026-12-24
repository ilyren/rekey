# rekey

A macro language and input recorder for Windows. Record your keyboard and mouse, edit the result as plain text, or write scripts by hand with variables, conditions, functions, hotkeys and remaps. Scripts are `.rekey` files.

```
# F6 switches an autoclicker on and off
clicking = false

on f6
  clicking = not clicking
end

repeat
  if clicking
    press mouseleft
    wait 80..120
  end
end
```

## Use

1. Download `rekey.exe` from the latest run under [Actions](../../actions) (artifact `rekey`), or build it with `cargo build --release`.
2. Press **F9** to start recording and **F9** again to stop. The script appears in the window.
3. Press **F10** to play it, and **F10** again to stop.
4. Edit the script right in the window. **Save** and **Open** work with `.rekey` files.

To open `.rekey` files with a double click, use Windows' "Open with" and pick `rekey.exe`.

### Recording options

- **Mouse moves/sec** limits how many mouse moves are kept. The position of every click is always kept.
- **Exact timing** writes every single event with its timing. Without it, recordings are cleaned up: typing becomes `type`, taps become `press`, steady mouse paths become one `move`, and input that repeats at a similar pace becomes a `repeat` with average waits. Text typed without long pauses is entered all at once. Turn exact timing on when every millisecond counts, and for drawing.
- **Relative mouse (games)** records how far the mouse moves instead of where it is. Use it for games that lock the cursor. It also keeps the pace: keys and buttons held longer than 50 ms, or overlapping others, are written as `down`, `wait` and `up`. Only shorter taps become `press`. On the desktop, Windows' pointer acceleration makes relative moves inexact.

## Commands

One per line. `#` starts a comment, except after `type` and `paste`.

| Command | What it does |
|---|---|
| `press ctrl+c` | Press a key, a mouse button or a combination for 20 ms. `press {slot}` presses the key named by a value |
| `down shift` / `up shift` | Hold or release a key or mouse button |
| `type Hello {name}!` | Type the rest of the line at once, as real key presses. `{ }` fills in a value, `{{` types a `{` |
| `paste Hello {name}!` | The same as plain characters instead of key presses |
| `move 500 300` | Move the mouse to a screen position in pixels |
| `moveby 10 -5` | Move the mouse relative to where it is |
| `move 500 300 250` | Glide there in 250 ms. Works for `moveby` too |
| `scroll -1` / `hscroll 1` | Turn the wheel. Negative is down or left |
| `wait 250` | Wait, in milliseconds |
| `x = 5` | Set a variable |
| `repeat 5` ... `end` | Repeat the lines between. Without a number, repeat until stopped |
| `while x < 5` ... `end` | Repeat as long as the condition holds |
| `for i in 1..5` ... `end` | Repeat with `i` counting 1, 2, 3, 4, 5 |
| `if x == 1` ... `else if x == 2` ... `else` ... `end` | Run only the lines that apply |
| `break` | Leave the innermost loop |
| `function add(a, b)` ... `return a + b` ... `end` | Define a function |
| `add(1, 2)` | Call a function. Works inside math too: `x = add(1, 2) * 3` |
| `on ctrl+x` ... `end` | Hotkey: run the lines when the keys are pressed |
| `on *mouse4` ... `end` | The same, also while you hold shift, ctrl, alt or win |
| `remap capslock esc` | Make one key act as another |

### Values

- Numbers `5`, `0.5`, text `"hello"`, `true` and `false` (the same as 1 and 0).
- Math `+ - * / %`, comparisons `== != < <= > >=`, and `and`, `or`, `not`. `+` also joins text.
- A range such as `50..100` picks a random number from it each time: `wait 50..100`, `move 500..510 300..310`.
- `x in 1..10` checks whether a number is in a range, both ends included. `1 < x < 10` is an error.
- `held(shift)` checks whether you are holding a key or mouse button. Keys that the script itself presses do not count.
- `move` and `moveby` take several values, so math with spaces needs parentheses there: `move (x + 10) y`.

`type` is instant. Games that check the keyboard once per frame can miss it, so use `press` there: it holds the key long enough. Characters without a simple key on your keyboard layout, and text typed while the script holds a modifier, are sent as plain characters, which many games ignore.

`paste` leaves the clipboard alone. Use it if a program reacts to the keys that `type` presses.

### Functions

```
function switch(first, second)
  press {first}
  wait 50
  press {second}
  wait 50
end

# Switches slots for as long as mouse4 is held, but ten times at most
on *mouse4
  repeat 10
    if not held(mouse4)
      break
    end
    switch(2, 5)
  end
end
```

- Functions can be defined anywhere in the script, also below the lines that use them, but not inside other blocks.
- `return` leaves the function early and gives back a value. Without it, the result is 0.
- Parameters and `for` variables belong to the function. Hotkeys have their own `for` variables too. All other variables are shared with the whole script.

### Hotkeys and remaps

- A script with hotkeys or remaps keeps running until you press F10.
- The hotkey's last key is hidden from other programs. Extra modifiers don't match: `on x` ignores Ctrl+X. With a `*` they do: `on *x` also runs while you sprint or crouch. The extra modifiers stay down, so `press 2` is then Shift+2 for other programs.
- The modifiers that the hotkey names are released while the hotkey runs, and pressed again afterwards if you still hold them.
- Hotkeys interrupt waits and loops, then the script continues where it was. Lines before the first wait or loop always run first, so set your variables there.
- Pressing a hotkey again while it is still running does nothing.
- `ctrl`, `shift`, `alt` and `win` mean the left key. The right ones are `rctrl`, `rshift`, `ralt` and `rwin`.

### Key names

- `a` to `z`, `0` to `9`, `f1` to `f24`
- `ctrl` `shift` `alt` `win` `rctrl` `rshift` `ralt` `rwin` `menu`
- `enter` `esc` `space` `tab` `backspace` `delete` `insert` `home` `end` `pageup` `pagedown` `left` `up` `right` `down`
- `capslock` `numlock` `scrolllock` `printscreen` `pause`
- `numpad0` to `numpad9` `numpadadd` `numpadsubtract` `numpadmultiply` `numpaddivide` `numpaddecimal` `numpadenter`
- `semicolon` `equals` `comma` `minus` `period` `slash` `backtick` `lbracket` `backslash` `rbracket` `quote` `intl`: these are Windows key codes, named after the US layout. On other layouts the same name is a different key: `backtick` is the ö key on German and Hungarian ones. To find the name of a key, record it with **Exact timing** on
- `volumemute` `volumedown` `volumeup` `medianext` `mediaprev` `mediastop` `mediaplay`
- `mouseleft` `mouseright` `mousemiddle` `mouse4` `mouse5`
- Any other key: its Windows virtual-key code, such as `0x5f`

## Control it from Python

`rekey.exe script.rekey --play` plays a script right away and runs every line it receives on stdin. Any command works except `on`, `remap`, `function` and `held`, but lines can call functions of the script. The script file is optional.

```python
import subprocess

rekey = subprocess.Popen(["rekey.exe", "bot.rekey", "--play"], stdin=subprocess.PIPE, encoding="utf-8")

def send(line):
    rekey.stdin.write(line + "\n")
    rekey.stdin.flush()

send("target = 500")         # set a variable the script uses
send("press ctrl+s")         # or run a command directly

rekey.stdin.close()          # no more input: rekey quits once the script is done
rekey.wait()
```

With this `bot.rekey`, the script waits until Python sends a `target`, then moves the mouse there:

```
target = 0
while target == 0
end
move target 300
```

Lines run in order, and interrupt the script during waits and loops, like hotkeys do. If a line is wrong, everything stops, the reason goes to stderr and the exit code is 1. A script with hotkeys or remaps keeps running after the input ends.

## Limits

- F9 and F10 control rekey, so scripts and recordings can't use them. Only one rekey can have them: while a window is open, `--play` refuses to start, because F10 could not stop it.
- Recordings store everything you type, passwords included, as plain text.
- To control a program that runs as administrator, run rekey as administrator too.
- Hotkeys, remaps and `held` react to real key presses only, not to ones sent by programs.
- If hotkeys stop working after locking the PC with Win+L, tap the Win key once.

## License

[MIT](LICENSE)
