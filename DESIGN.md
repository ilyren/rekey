---
name: rekey
description: A small native Windows utility window around a script editor
typography:
  ui:
    fontFamily: "Segoe UI"
    fontSize: "12px"
    fontWeight: 400
  script:
    fontFamily: "Consolas"
    fontSize: "14px"
    fontWeight: 400
spacing:
  button-gap: "6px"
  margin: "12px"
  group-gap: "18px"
components:
  button-toggle:
    typography: "{typography.ui}"
    width: "100px"
    height: "30px"
  button-file:
    typography: "{typography.ui}"
    width: "70px"
    height: "30px"
  number-field:
    typography: "{typography.ui}"
    width: "40px"
    height: "24px"
  editor:
    typography: "{typography.script}"
---

# Design System: rekey

Describes the window as built in `src/ui.rs`. All sizes are in pixels at 96 DPI and are scaled by the window's DPI.

## Overview

One small utility window made of standard Win32 controls with the Windows visual styles (Common Controls 6, `app.manifest`). No brand colors or animation, and no custom drawing except checkboxes in dark mode. The app icon (`app.ico`), a keycap with a red record dot, is the only artwork. The script editor takes all the space that is left. The look follows Windows, not a theme of its own.

This is the current state, not a lasting choice. A redesign may replace it as a whole. Until then, the rules below apply.

## Colors

**Light and contrast themes:** no color values are defined. The window background is the system color `COLOR_BTNFACE`; everything else is drawn by the controls.

**Dark:** used when the app mode of Windows is dark and no contrast theme is on. It follows changes while the window is open (`update_theme`).

| Role | Color |
|---|---|
| Window | `#202020` |
| Editor and number field | `#2B2B2B` |
| Text | `#F0F0F0` |
| Disabled checkbox label | `#909090` |

Buttons, scroll bars and tooltips use Windows' own dark styles, whose names are undocumented. If they are missing, those parts stay light but readable. Checkboxes are drawn in `draw_dark_checkbox`, because the native ones always write black labels. Message boxes and file dialogs are drawn by Windows and may stay light.

## Typography

| Role | Font | Size | Used for |
|---|---|---|---|
| UI | Segoe UI, regular | 12 | Buttons, checkboxes, labels, status |
| Script | Consolas, regular | 14 | The editor |

Both use ClearType. Fonts are rebuilt when the DPI changes. The "Text size" setting of Windows scales the fonts and the whole layout, read once at the start.

## Layout

Opens at 640 x 460, minimum 640 x 260 (outer size). Four rows with a 12 margin on the left and right:

| Row | y | Height | Contents (x, width) |
|---|---|---|---|
| Actions | 12 | 30 | Record (12, 100), Play (118, 100), Open (236, 70), Save (312, 70), Save as (388, 70), Help (476, 56), Sounds (546, 66) |
| Recording options | 50 | 24 | "Recording:" (12, 62), Mouse moves/sec label (78, 100) and field (180, 40), Exact timing (238, 110), Relative mouse (356, 190) |
| Editor | 84 | client height - 120 | Full width |
| Status | client height - 30 | 24 | Status (12, client width - 124), line number (90 wide, right-aligned) |

Buttons in a group are 6 apart, and the groups 18. Sounds starts 14 after Help. Exact timing starts 18 after the number field, Relative mouse 8 after Exact timing. Only the editor grows; the other rows keep their height.

## Elevation & Depth

The number field and the editor have the sunken `WS_EX_CLIENTEDGE` border, which marks what can be typed in. Nothing else has a border or shadow of its own.

## Components

- **Record / Play:** toggles. The label turns into `Stop (F9)` or `Stop (F10)` while active. The shortcut is always in the label.
- **Open / Save / Save as:** native file dialogs, filtered to `*.rekey`.
- **Help:** opens `DOCS.md` on GitHub.
- **Sounds:** checkbox, on at every start. A high tone for a start, a low one for an end, two low ones for a key that can't be used now.
- **Title:** state, `*` for unsaved changes, file name: `Recording - *Untitled - rekey`. The taskbar shows it while the window is minimized.
- **Options:** native checkboxes and a number field of up to 4 digits, explained by native tooltips. A blank field becomes 30.
- **Editor:** plain multiline edit control with both scrollbars and no wrapping.
- **Status line:** says what is happening and what to press next, such as `Recording. Press F9 to stop.` The line of the cursor is on its right.
- **Errors and questions:** native message boxes. An error with a line number selects that line first. "Save changes to this script?" offers Yes, No and Cancel.

## States

| State | Window | Enabled |
|---|---|---|
| Idle | Visible | Everything |
| Recording | Minimized | Record (as Stop) only |
| Playing | Minimized | Play (as Stop) only |

The window comes back to the front when recording ends. After playing it does so only if the script was started from the window or has an error in a line, so stopping one never pulls a player out of a game. With `--play` it starts minimized and stays that way, and errors go to stderr.

## Keyboard

- F9 and F10 work from any window. `--record-key` and `--stop-key` replace them, and every label and message shows the chosen keys.
- Alt+O, Alt+S, Alt+A, Alt+H, Alt+U, Alt+M, Alt+X and Alt+R reach Open, Save, Save as, Help, Sounds, Mouse moves/sec, Exact timing and Relative mouse.
- Ctrl+O, Ctrl+S, Ctrl+Shift+S and F1 work as Open, Save, Save as and Help.
- The editor has the focus at the start and after a recording. Otherwise the last control gets it back when the window becomes active.
- Tab follows the order of the `controls` array in `create_controls`.
- Esc does nothing, on purpose: the edit control would close the window.

## Do's and Don'ts

### Do:

- Use standard controls and system colors, so contrast themes and visual styles keep working. Fixed colors are for dark mode only. New checkboxes have to be added to the `WM_NOTIFY` arm in `window_proc`.
- Put new controls in all four places: an id between `RECORD` and `STATUS` (`set_fonts` loops over that range), `create_controls`, `layout`, and `show_state` if it has to be disabled while busy.
- Scale every size by DPI, and check that the row still fits at the minimum width.
- Write labels in sentence case, and status lines that name the next key to press.

### Don't:

- Don't show progress in the window during recording or playing. It is minimized then.
- Don't use a message box for good news. The status line does that.
- Don't add a custom look to single controls. Next to native ones it reads as a bug.
