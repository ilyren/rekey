# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

rekey is a macro language and input recorder for Windows: one Rust exe, raw Win32 through `windows-sys` (the only dependency), no GUI framework. `DOCS.md` is the full language reference and is checked by tests. `PRODUCT.md` and `DESIGN.md` cover the product and the window.

## Commands

```
cargo test --locked                          # unit tests
cargo test a_steady_path                     # tests whose name contains this
cargo build --release --locked               # Windows only
python tests/smoke.py target/release/rekey.exe
cargo fmt                                    # max_width 120, see rustfmt.toml
```

- Unit tests run on any OS. A normal build fails on purpose outside Windows (`compile_error!` in `src/main.rs`).
- Off Windows, `ui/` and `input.rs` are not compiled at all, so passing tests there say nothing about them. `cargo check --all-targets --target x86_64-pc-windows-msvc` type-checks them anywhere. `ui/` has no unit tests: only `tests/smoke.py` covers it. Those in `input.rs` run only on Windows.
- `smoke.py` needs a real Windows desktop and Python with tkinter. It moves the mouse and types, and fails if another rekey is open.
- CI (`.github/workflows/build.yml`, `windows-latest`) runs `cargo fmt --check`, clippy with warnings as errors, tests, release build and smoke test, then uploads the exe.

## Architecture

Two paths meet at the script text in the window:

- **Record:** hooks in `ui/session.rs` -> `Recorder` (`recorder.rs`) -> script text. `finish(exact)` either writes every event or tidies them: taps to `press`, typing to `type`, paths to glides, then `fold_repeats`.
- **Play:** text -> `script::parse` -> `Script` -> `Player` (`player.rs`) -> `System::send` (`input.rs`) -> `SendInput`.

Everything that touches Windows is in `ui/` and `input.rs`. `player.rs` reaches it only through the `System` trait, which its tests replace with `Fake`. Time goes through it too, so tests run on a virtual clock. Put logic in the portable files so it can be tested.

**Window.** `ui/mod.rs` has the message loop, `session.rs` recording and playing, `document.rs` the script and its file, `controls.rs` what is in the window, `theme.rs` dark mode. `Session` is idle, recording or playing, and what it owns (hooks, extra hotkeys, raw mouse input) is released when it is dropped. Never call `SendInput` or show a dialog while `SESSION` is borrowed: the hooks borrow it too.

**Threads.** The UI thread owns the window, the F9/F10 hotkeys and the low-level hooks. The player runs on its own thread with a 256 MB stack (script functions recurse on the native stack). They share the `STOP` flag and an `mpsc` channel of `player::Event` (hotkey, stdin input, error). With `--play`, a third thread runs `read_input` on stdin. `WM_PLAY_DONE` tells the UI thread that the player has ended.

**The channel decides how long a script lives.** The player keeps listening after the main part for as long as a sender exists. `Listening.events` is therefore `None` for scripts that only use `held`, which must not keep them running.

**Hotkeys.** `triggers.rs` decides per key event whether to pass, block, remap or run. The player handles events only in interruptible waits and between loop passes, never while `press` or `type` holds a key. Injected input is ignored by triggers, so scripts can't set each other off, but it is recorded.

**Parsing.** `Parser::feed` works line by line, so stdin and files share it. Commands are matched in `feed`, expressions in `expr.rs`. `Parser::watch` collects calls and `held` keys from each expression, so new places that hold an expression have to go through it (`self.expr` does). `parse` checks calls and hotkey/remap conflicts at the end.

**Keys** (`keys.rs`) are Windows virtual-key codes plus `EXT` (0x100) for extended keys. Mouse buttons are keys too, with codes up to 6.

## Rules that are easy to break

- F9/F10 are only the defaults (`--record-key`, `--stop-key`, see `options.rs`). Code and messages take the keys from `keys::control_keys()`.
- Nothing plays without the stop key registered, and the two control keys can't be hotkeys, remapped or used in `held` (`check_trigger`). Scripts can't press the stop key (`check_send`).
- Keys that are held are released however a script ends: `Player::play` for the script's own, `stop_listening` for remaps.
- Lateness may shorten only waits above 100 ms and glides. Holds, gaps and short waits always last their full time, because games miss brief ones (`Player::sleep`).
- `F10` and window closing set `STOP`. New loops and long operations in the player have to check it.

## Changing the language

1. Add the `Cmd` variant and its match arm in `Parser::feed`, and the name to `COMMANDS`.
2. Run it in `Player::run`.
3. Document it in `DOCS.md`. `everything_is_documented` requires every command and key name there in backticks.
4. Code blocks without a language in `README.md` and `DOCS.md` are parsed as scripts by `documented_scripts_are_valid`, which also asserts how many there are. Update the count when you add one, and give blocks that aren't scripts a language.

Errors are `String`s for the user: plain words, with a corrected example where it helps. The line number is added by `parse`, `read_input` or `Player::play`, not where the error is made.
