# rekey documentation

- [The window](#the-window)
- [Recording](#recording)
- [Writing scripts](#writing-scripts)
- [Keyboard and mouse buttons](#keyboard-and-mouse-buttons): `press` `down` `up` `type` `paste` `timing`
- [Mouse](#mouse): `move` `moveby` `scroll` `hscroll`
- [Waiting](#waiting): `wait`
- [Values and variables](#values-and-variables)
- [Conditions and loops](#conditions-and-loops): `if` `repeat` `while` `for` `break`
- [Functions](#functions): `function` `return`
- [Hotkeys and remaps](#hotkeys-and-remaps): `on` `remap` `held`
- [Key names](#key-names)
- [Control from Python and other programs](#control-from-python-and-other-programs)
- [Errors](#errors)
- [Limits](#limits)

## The window

- **Record (F9)** starts and stops recording. The result replaces the text in the window. If you have unsaved changes, rekey asks whether to save them first. It doesn't ask about a recording that you haven't edited. Ctrl+Z brings the old text back, but only until the next edit.
- **Play (F10)** plays the script in the window. F10 stops it again.
- **Open** and **Save** work with `.rekey` files. These are plain UTF-8 text, so any editor can change them. **Save as** saves under another name.
- **Help** opens this page in the browser.
- **Sounds** plays a high tone when recording or playing starts and a low one when it ends. Two low tones mean that nothing happened: F9 while a script plays, F10 while recording, or F10 without a script.

The window follows the light or dark app mode of Windows.

Ctrl+O, Ctrl+S, Ctrl+Shift+S and F1 do the same as Open, Save, Save as and Help.

F9 and F10 work from any window. While rekey records or plays, they also work together with Ctrl, Shift, Alt or the Windows key, so a held key can't keep you from stopping. rekey minimizes while it records or plays, and the taskbar shows which. After a recording it comes back. After playing it comes back only if you started the script from its window, or if a line has an error, which is then selected. When a script ends or is stopped, all keys it still held are released.

### Other keys than F9 and F10

If another program needs these keys, choose others when you start rekey: `rekey.exe --record-key f7 --stop-key f8`. To always use them, make a shortcut to `rekey.exe` and add the options at the end of its Target. Both can be `f1` to `f24`, except `f12`, and they have to be different. With `--play` the options work the same. Wherever this page says F9 and F10, your keys apply.

### Opening files

`rekey.exe file.rekey` opens a script without playing it. To open scripts with a double click, choose rekey under "Open with" in Windows.

## Recording

By default, recordings are cleaned up to be short and readable:

- Typing becomes `type`, other key taps and clicks become `press`.
- Steady mouse paths become one `move` with a duration.
- Input that repeats at a similar pace becomes a `repeat` with average waits.

Three options change what is recorded:

| Option | Effect |
|---|---|
| **Mouse moves/sec** | How many mouse moves are kept. Less is shorter, more is smoother. The position of a click is always kept, whatever the number |
| **Exact timing** | Keeps every event and its timing, without any cleaning up. For drawing, or when every millisecond counts |
| **Relative mouse (games)** | Records how far the mouse moves, not where it is, for games that lock the cursor. Also keeps the timing of keys: whatever is held longer than 50 ms, or overlaps something else, becomes `down`, `wait` and `up`. Shorter taps become `press` |

Recordings contain everything you type, passwords included, as plain text.

## Writing scripts

One command per line. Empty lines and spaces at the start of a line don't matter. Commands can be written in upper or lower case, but variable and function names are case sensitive.

`#` starts a comment. The exceptions are `type` and `paste`, where it is part of the text.

```
# A comment
press enter   # another one
type #1 fan
```

Commands that belong together form a block, which goes on until its `end`. Blocks can be inside other blocks.

## Keyboard and mouse buttons

Mouse buttons are keys too: `press mouseleft` clicks. See [Key names](#key-names) for the names.

### press

`press key` presses a key and releases it. `+` combines keys. They go down from left to right, and up the other way around.

`press(hold) key` holds it for that many milliseconds. Without it, the hold comes from [`timing`](#timing), which is 20 ms at first. `press(hold gap) key` also waits after releasing it, like a `wait gap` on the next line.

`{ }` puts a value into the key name.

```
press enter
press ctrl+shift+esc
press(500) w
press(random(5, 10), 10) e
press(random(10, 15), gaussian(25, 10)) e
slot = 3
press {slot}
press ctrl+{slot}
```

Without a gap, there is no pause after `press`. If a game misses the second of two presses, add one. Hotkeys can't run while `press` holds a key. For long holds, use `down`, `wait` and `up`.

### down, up

`down key` holds a key until `up key` or the end of the script.

```
down shift
press a
wait 200
up shift
```

### type

`type text` types the rest of the line, spaces included, by pressing the real keys. Each key is held for 20 ms, and there is a pause of 20 ms after it.

| Written as | Effect |
|---|---|
| `type hello` | The usual hold and gap |
| `type(10) hello` | 10 ms hold, the usual gap |
| `type(10 5) hello` | 10 ms hold, 5 ms gap |
| `type(0 0) hello` | All at once, without any waiting. Fastest, but many games miss it |

The parentheses have to follow `type` directly. With a space before them, they are part of the text.

`{ }` fills in a value or a calculation. `{{` types a single `{`.

```
name = "Bob"
count = 2
type Hello {name}, that is {count + 1} times.
type(5 5) fn main() {{ }
```

- Characters that have no key of their own on your keyboard layout, and those that need AltGr or an accent key, are sent as plain characters without hold and gap. Many games ignore those.
- If the script itself holds Shift, Ctrl, Alt or Win with `down`, the whole text is sent as plain characters. The keys would become shortcuts otherwise.
- Hotkeys wait until the line is done. For long text, use `type(0 0)` or `paste`.

### paste

`paste text` enters the rest of the line all at once as plain characters, without pressing keys. It leaves the clipboard alone. `{ }` works like in `type`. Most games ignore it.

```
paste Kind regards, and see you on Monday!
```

### timing

`timing hold gap` changes how long keys are held and how long the pause after each typed key is, both in milliseconds. It counts for every `press` and `type` that runs after it, in functions and hotkeys too. Put it at the top to set it for the whole script. Without it, both are 20.

```
timing 10 5

press e            # held for 10 ms
type hello         # 10 ms hold, 5 ms gap
type(30 30) hello  # only this line is different
press(100) e       # and this one
```

The gap only counts for `type`. `press` waits only for a gap of its own. If a game misses keys, use higher values: a game that runs at 60 frames per second needs a hold of about 17 ms or more. All times can be [random](#values-and-variables), such as `type(15..30 gaussian(25, 10)) hello`. That picks one hold and one gap for the whole line. `timing` picks them once, when it runs.

## Mouse

### move, moveby

- `move x y` moves the mouse to a position on the screen, in pixels. `0 0` is the top left corner of the main screen, so screens to the left of it or above it have negative positions.
- `moveby x y` moves it relative to where it is. Positive is right and down.
- A third value makes it glide there in that many milliseconds.

```
move 500 300
move 800 300 250
moveby -100 0
x = 500
move (x + 10) 300..320
```

Spaces separate the values, so calculations with spaces in them need parentheses. Outside of games, Windows' pointer acceleration makes `moveby` inexact.

### scroll, hscroll

`scroll n` turns the mouse wheel by `n` notches. Positive is up, negative is down. `hscroll n` scrolls sideways, and positive is right. Parts of a notch work too.

```
scroll -3
hscroll 0.5
```

## Waiting

`wait ms` waits that many milliseconds. A range waits for a random time.

```
wait 500
wait 50..100
```

Small delays don't add up: if something takes up to 50 ms longer, the next long waits are shorter, but never below 100 ms. Waits of up to 100 ms, and the hold and gap of `press` and `type`, always last at least their full time. Hotkeys can run during a wait.

## Values and variables

`name = value` sets a variable. Names consist of letters, digits and `_`, and can't start with a digit or be the name of a command.

| Value | Examples |
|---|---|
| Number | `5` `0.5` `-3` |
| Text | `"hello"` |
| True and false | `true` `false`, the same as 1 and 0 |
| Random number in a range | `1..6`, a new one each time it is used. With whole numbers at both ends, the result is whole too |
| The same, as a function | `random(1, 6)` |
| Random number around a mean | `gaussian(25, 10)`: mean 25, standard deviation 10. About two thirds are from 15 to 35, and nearly all from 5 to 45. Rarely whole |

| Operators | Meaning |
|---|---|
| `+` `-` `*` `/` | Math. If one side of `+` is text, it joins them: `"slot " + 5` |
| `%` | Remainder: `7 % 3` is 1 |
| `==` `!=` | Equal, not equal. The text `"5"` is not equal to the number `5` |
| `<` `<=` `>` `>=` | Compare numbers |
| `x in 1..10` | Whether a number is in a range, both ends included |
| `and` `or` `not` | Combine conditions |
| `held(key)` | Whether you hold a key, see [held](#held) |
| `( )` | Work this out first |

`gaussian` can go below 0. Written directly as a time, as in `wait gaussian(25, 10)`, that counts as 0. From a variable, a time below 0 is an error.

`1 < x < 10` is an error. Write `x in 1..10`, or `x > 1 and x < 10`.

```
x = 5
roll = 1..6
text = "rolled " + roll
lucky = roll == 6 or x * 2 > 10
type {text}
```

As a condition, 0 and empty text count as false and everything else as true.

## Conditions and loops

### if

Runs the first part whose condition is true. `else if` and `else` are optional, and there can be any number of `else if`.

```
x = 1..100
if x <= 10
  type rare
else if x in 11..40
  type uncommon
else
  type common
end
```

### repeat

`repeat n` runs its lines `n` times. `repeat` alone goes on until the script is stopped or a `break`.

```
repeat 10
  press 2
  wait 100
  press 5
  wait 100
end
```

### while

Runs its lines as long as the condition is true. It checks before every pass.

```
x = 1
while x < 100
  x = x * 2
end
```

### for

Counts through a range, one by one from the lowest to the highest number.

```
for i in 1..5
  type {i}
  press enter
end
```

### break

Leaves the innermost loop at once.

```
repeat
  x = 1..10
  if x == 7
    break
  end
end
```

`repeat` without a number and `while` take at least 1 ms per pass, so an empty loop can't use up the processor.

## Functions

A function gives a name to a group of lines, with values that differ from call to call.

```
function switch(first, second)
  press {first}
  wait 50
  press {second}
  wait 50
end

function double(n)
  return n * 2
end

switch(2, 5)
x = double(4) + 1
```

- Call it on a line of its own, or anywhere a value fits.
- `return value` leaves the function with a result. `return` alone, or reaching the `end`, gives 0.
- It can be defined anywhere in the script, also below the lines that call it, but not inside another block.
- The parameters and the variables of `for` loops belong to the function. Functions that it calls don't see them. All other variables are shared with the whole script.
- Functions can call themselves. More than about 100 calls inside each other are an error.
- Unknown names and a wrong number of values are found before the script starts.

## Hotkeys and remaps

A script with hotkeys or remaps keeps running until you press F10. Both react to real key presses only, not to those that scripts and other programs send.

### on

`on keys` runs its lines when you press the keys. The last key sets it off, the ones before it have to be held.

```
clicking = false

on f6
  clicking = not clicking
end

on ctrl+shift+d
  type(0 0) 2026-01-31
end

on *mouse4
  press e
end

repeat
  if clicking
    press mouseleft
  end
  wait 80..120
end
```

- **Extra modifiers:** `on x` does not run on Ctrl+X. With a `*` it runs whatever Shift, Ctrl, Alt or Win you hold, for example while sprinting or crouching. These extra keys stay down, so `press 2` arrives as Shift+2 while you hold Shift. If several hotkeys match, the most exact one runs.
- **Hidden key:** other programs don't see the last key. They do see the keys before it.
- **Modifiers of the hotkey:** Ctrl in `on ctrl+x` is released while the hotkey runs. If you still hold it afterwards, it is pressed again.
- **When it runs:** during waits, between passes of a loop, and once the main part is done. The main part continues afterwards. Everything above the first wait or loop runs before any hotkey, so set variables there.
- **Pressed again while running:** ignored. Different hotkeys can interrupt each other.
- The variables of `for` loops belong to the hotkey. All others are shared with the whole script.
- Two hotkeys with the same keys are an error.

### remap

`remap from to` makes one key act as another for as long as the script runs. Mouse buttons work too.

```
remap capslock esc
remap mouse5 e
```

It works in one direction. To swap two keys, write both directions. Remapping a key twice, or using a remapped key for a hotkey, is an error. As a modifier of a hotkey, a remapped key counts as what it is remapped to: with `remap capslock ctrl`, Caps Lock and X set off `on ctrl+x`.

### held

`held(key)` is true while you hold a key or a mouse button. It only looks at what you hold yourself, not at what the script presses, and a remapped key counts as the original one.

```
on *mouse4
  while held(mouse4)
    press mouseleft
    wait 50
  end
end
```

`held` alone does not keep a script running. It notices keys that go down after the script has started.

## Key names

| Kind | Names |
|---|---|
| Letters, digits | `a` to `z`, `0` to `9` |
| Function keys | `f1` to `f24`. F9 and F10 control rekey, or [the keys you chose](#other-keys-than-f9-and-f10), so they can't be hotkeys or remapped. Scripts can't press F10 either, because that would stop them |
| Modifiers | `ctrl` `shift` `alt` `win` are the left ones, `rctrl` `rshift` `ralt` `rwin` the right ones |
| Editing | `enter` `esc` `space` `tab` `backspace` `delete` `insert` `menu` |
| Moving | `left` `right` `up` `down` `home` `end` `pageup` `pagedown` |
| Locks and others | `capslock` `numlock` `scrolllock` `printscreen` `pause` |
| Number pad | `numpad0` to `numpad9` `numpadadd` `numpadsubtract` `numpadmultiply` `numpaddivide` `numpaddecimal` `numpadenter` |
| Symbols | `semicolon` `equals` `comma` `minus` `period` `slash` `backtick` `lbracket` `backslash` `rbracket` `quote` `intl` |
| Media | `volumemute` `volumedown` `volumeup` `medianext` `mediaprev` `mediastop` `mediaplay` |
| Mouse | `mouseleft` `mouseright` `mousemiddle` `mouse4` `mouse5` |
| Any other key | Its Windows virtual-key code, such as `0x5f` |

The names of symbols stand for Windows key codes and come from the US layout. On other layouts they are on other keys: `backtick` is the ö key on German and Hungarian ones. To find the name of a key, record it with **Exact timing** on.

## Control from Python and other programs

`rekey.exe script.rekey --play` plays a script right away, then quits. While it plays, it also runs every line that it gets on its standard input. Without a script file, it only runs those lines.

```python
import subprocess

rekey = subprocess.Popen(["rekey.exe", "bot.rekey", "--play"], stdin=subprocess.PIPE, encoding="utf-8")

def send(line):
    rekey.stdin.write(line + "\n")
    rekey.stdin.flush()

send("target = 500")         # set a variable the script uses
send("click(20)")            # call a function of the script
send("press ctrl+s")         # or run any command

rekey.stdin.close()          # no more input: rekey quits once the script is done
rekey.wait()
```

A `bot.rekey` that goes with it:

```
target = 0

function click(hold)
  press(hold) mouseleft
end

while target == 0
end
move target 300
```

- Lines run in order. Like hotkeys, they interrupt the script during waits and between passes of a loop.
- A block runs once its `end` has arrived.
- `on`, `remap`, `function` and `held` only work in the script itself.
- rekey keeps running until the input is closed and the script is done. A script with hotkeys or remaps only ends with F10.
- The exit code is 0 if everything worked. If not, everything stops, the reason goes to the standard error output and the exit code is 1.

## Errors

Errors name the line they are in. Unknown commands, keys and functions, missing `end` lines and conflicting hotkeys are found before the script starts. Others, such as an unknown variable or a division by zero, only show up when the line runs, and stop the script.

## Limits

- Nothing plays without F10, because it has to be able to stop every script. Only one rekey can have it, so `--play` refuses to start while another rekey is open, unless you give it another `--stop-key`.
- To control a program that runs as administrator, run rekey as administrator too.
- If hotkeys stop working after locking the PC with Win+L, tap the Win key once.
