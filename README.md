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

1. Download `rekey.exe` from the latest [build of main](../../actions/workflows/build.yml?query=branch%3Amain+event%3Apush) (artifact `rekey`), or build it with `cargo build --release`.
2. Press **F9** to start recording and **F9** again to stop. The script appears in the window.
3. Press **F10** to play it, and **F10** again to stop.
4. Edit the script right in the window. **Save** and **Open** work with `.rekey` files.

To open `.rekey` files with a double click, use Windows' "Open with" and pick `rekey.exe`.

## Documentation

**[DOCS.md](DOCS.md)** explains every command, option and key name, with examples. The basics:

| Command | What it does |
|---|---|
| `press ctrl+c` | Press keys or mouse buttons |
| `type Hello {name}!` | Type text |
| `type(10 5) hello` | The same with a 10 ms hold and a 5 ms gap per key. `timing 10 5` sets that for the whole script |
| `move 500 300` / `moveby 10 -5` | Move the mouse |
| `wait 50..100` | Wait, in milliseconds |
| `x = 5` | Set a variable |
| `repeat 5`, `while`, `for`, `if`, `function` ... `end` | Loops, conditions and functions |
| `on ctrl+x` ... `end` | Hotkey |
| `remap capslock esc` | Make one key act as another |

Scripts can also be [controlled from Python](DOCS.md#control-from-python-and-other-programs).

Good to know: recordings store everything you type, passwords included, as plain text.

## License

[MIT](LICENSE)
