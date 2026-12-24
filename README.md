# rekey

Records keyboard and mouse input on Windows and plays it back. Recordings are plain text `.rekey` files you can edit or write by hand.

## Use

1. Download `rekey.exe` from the latest run under [Actions](../../actions) (artifact `rekey`), or build it with `cargo build --release`.
2. Press **F9** to start recording and **F9** again to stop. The script appears in the window.
3. Press **F10** to play it, and **F10** again to stop early.
4. Edit the script right in the window. **Save** and **Open** work with `.rekey` files.

To open `.rekey` files with a double click, use Windows' "Open with" and pick `rekey.exe`.

"Mouse moves/sec" limits how many mouse moves get recorded. The position of every click is always kept, whatever the limit.

## Script format

One command per line. `#` starts a comment, except after `type`.

| Command | What it does |
|---|---|
| `press ctrl+c` | Press and release a key, a mouse button or a combination |
| `down shift` / `up shift` | Hold or release a key or mouse button |
| `type Hello!` | Type the rest of the line as text |
| `move 500 300` | Move the mouse to a screen position in pixels |
| `scroll -1` | Turn the wheel, negative is down |
| `wait 250` | Wait, in milliseconds |
| `repeat 5` ... `end` | Repeat the lines between. Without a number, repeat until stopped |

```
# click, type something, then press Enter, three times
repeat 3
  move 500 300
  press mouseleft
  type hello
  press enter
  wait 1000
end
```

### Key names

- `a` to `z`, `0` to `9`, `f1` to `f24`
- `ctrl` `shift` `alt` `win` `rctrl` `rshift` `ralt` `rwin` `menu`
- `enter` `esc` `space` `tab` `backspace` `delete` `insert` `home` `end` `pageup` `pagedown` `left` `up` `right` `down`
- `capslock` `numlock` `scrolllock` `printscreen` `pause`
- `numpad0` to `numpad9` `numpadadd` `numpadsubtract` `numpadmultiply` `numpaddivide` `numpaddecimal` `numpadenter`
- `semicolon` `equals` `comma` `minus` `period` `slash` `backtick` `lbracket` `backslash` `rbracket` `quote` `intl` (US layout positions)
- `volumemute` `volumedown` `volumeup` `medianext` `mediaprev` `mediastop` `mediaplay`
- `mouseleft` `mouseright` `mousemiddle` `mouse4` `mouse5`
- Any other key: its Windows virtual-key code, such as `0x5f`

## Limits

- F9 and F10 control rekey, so they are never recorded.
- Recordings store everything you type, passwords included, as plain text.
- To control a program that runs as administrator, run rekey as administrator too.
- Games that lock the cursor for camera control only report relative movement, which is not recorded.
