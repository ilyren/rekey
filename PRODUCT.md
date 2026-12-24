# Product

<!-- impeccable:product-schema 1 -->

## Platform

Windows desktop, native Win32. Mode: Operate.

## Users

Players come first when needs conflict (owner's decision). The groups themselves are inferred from the documented features and examples.

1. **Players:** autoclickers, slot switching, hotkeys while sprinting. Holds, gaps and relative mouse recording exist because games miss brief input.
2. **People who repeat desktop work:** text snippets, remaps, recorded clicks and typing.
3. **Script authors:** driving input from Python or another program through `--play` and stdin.

## Product Purpose

rekey records keyboard and mouse input on Windows, turns it into a short readable script, and plays it back. Scripts can also be written by hand, with variables, conditions, functions, hotkeys and remaps. It is a single exe under the MIT license.

## Operating Context

The main task: record with F9, edit the text, play with F10. F9 and F10 work from any window.

Users mostly look at another program, not at rekey. The window is where they edit a script before and after, and it minimizes while recording or playing.

## Capabilities and Constraints

- Recordings contain everything typed, passwords included, as plain text.
- Only one rekey can own a stop key, F10 by default. Two can play at once only if they were started with different ones.

## Brand Commitments

**Voice:** short, plain sentences. Everyday words over technical ones. Contractions are fine. Errors say what is wrong and, where useful, show the correct form: `'for' needs a range: for i in 1..10`.

The plain native look is not a commitment. It is how the window looks for now.

## Product Principles

- **The script is the interface.** A recording is plain text that a person can read and change, not a list of events.
- **Always stoppable.** Nothing plays unless F10 can stop it, and held keys are released at the end.
- **Fail early, in plain words.** Mistakes are found before a script starts where possible, and name the line.
- **Nothing lost silently.** Ctrl+Z brings back the text a recording replaced, unsaved changes prompt, and a new recording never saves over the old file.
- **Small and self-contained.** One dependency, native controls, no redistributable to install.

## Accessibility & Inclusion

The target is what native controls give, and any later look has to keep it:

- Everything works by keyboard.
- Contrast themes and display scaling work.
- Screen readers get what native controls provide. Testing with one is not required.

## Open questions

- What would a later look be, and when?
- Which products should it feel like, or avoid resembling?
