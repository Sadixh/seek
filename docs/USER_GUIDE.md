# Seek user guide

## Getting started

After installing, Seek starts in the background and shows its blue logo
in the notification area. Press <kbd>Alt</kbd>+<kbd>Space</kbd> anywhere to
open the launcher, type, and press <kbd>Enter</kbd>.

The first time, Seek indexes your user folder in the background. Apps,
settings and the calculator work immediately; files appear as indexing
progresses (Settings › Indexing shows the progress). Until you have searched
for something, the launcher shows a few example searches to get you started.

If another app already uses <kbd>Alt</kbd>+<kbd>Space</kbd>, Seek uses
<kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>Space</kbd> instead and tells you so.
You can pick any shortcut in Settings › Launcher.

## The launcher

The launcher opens on the monitor with your mouse pointer (or the active
window's monitor, or the primary monitor; see Settings › Launcher). It closes
when you press <kbd>Esc</kbd>, open something, or click elsewhere, and focus
returns to the window you were using.

Results are grouped by relevance, not by type: an exact app name beats a
file with the same word in it, and things you open often for a search rise
over time (without overriding a clearly better match).

### Keys

| Keys | Action |
|---|---|
| <kbd>↑</kbd> <kbd>↓</kbd>, <kbd>PgUp</kbd> <kbd>PgDn</kbd>, <kbd>Ctrl</kbd>+<kbd>Home</kbd>/<kbd>End</kbd> | move the selection |
| <kbd>Enter</kbd> | open |
| <kbd>Ctrl</kbd>+<kbd>Enter</kbd> | open the containing folder with the item selected |
| <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>Enter</kbd> | run as administrator (Windows asks first) |
| <kbd>Alt</kbd>+<kbd>Enter</kbd> | properties |
| <kbd>Tab</kbd> / <kbd>Shift</kbd>+<kbd>Tab</kbd> | show / hide more actions for the selected result |
| <kbd>Ctrl</kbd>+<kbd>C</kbd> | copy the path (or the calculator result) |
| <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>C</kbd> | copy the name |
| <kbd>Ctrl</kbd>+<kbd>P</kbd> | pin to the top / unpin |
| <kbd>Ctrl</kbd>+<kbd>F</kbd> | search inside the selected folder |
| <kbd>Ctrl</kbd>+<kbd>Delete</kbd> | remove from history |
| <kbd>Alt</kbd>+<kbd>1</kbd> … <kbd>9</kbd> | open result 1–9 |
| <kbd>Ctrl</kbd>+<kbd>Backspace</kbd> | delete the previous word |
| <kbd>Esc</kbd> | leave the actions list, otherwise close the launcher |

Right-click a result for the same actions.

## The desktop widget

Turn it on with **Show the desktop widget** in Settings › Desktop widget,
in Settings › General › *Open Seek with*, or from the tray menu.

* Click it and type; results drop down below (or above, near the bottom of
  the screen).
* Drag it by the logo or the dotted grip to move it. It remembers
  its position, and moves back on screen if that place is no longer visible
  (for example after a monitor is disconnected). In the widget,
  <kbd>Esc</kbd> first clears the text, then closes the results.
* Right-click for **Lock position**, **Keep on top**, **Collapse**,
  **Settings** and **Hide widget**.
* Settings › Widget sets width, size, opacity, keep on top, auto-collapse to
  a small button, lock, hiding behind full-screen apps, and resets the
  position.

The widget never takes focus until you click it, stays visible after
*Show desktop* (<kbd>Win</kbd>+<kbd>D</kbd>), and hides while a full-screen
app or game covers its monitor.

## What you can search

| Source | Examples |
|---|---|
| Apps | `word`, `vsc` (Visual Studio Code), `calc` |
| Files and folders | `invoice`, `tax 2024`, `IMG_2041` |
| Windows settings | `bluetooth`, `display`, `default apps`, `wifi` |
| Calculator | `2^10 / 4`, `sqrt(2)`, `15% of 80`, `(3+4)*2` |
| Conversions | `10 km to mi`, `72 f to c`, `1.5 GB in MB`, `3 h in min` |
| Web | `google: rust lifetimes`, `ddg: weather`, `wiki: Baku`, `web: …` |
| Seek commands | `seek settings`, `rebuild index`, `pause indexing`, `quit seek` |

Matching ignores case and accents: `sekil` finds *Şəkil*, `ozel` finds
*Özel*, `отчет` finds *Отчёт*. For apps, settings and commands, initials
work too: `vsc` finds *Visual Studio Code*. A small typo is forgiven when few
names match exactly (`screensht`).

### Filters

| Filter | Meaning |
|---|---|
| `"exact phrase"` | the name must contain the phrase as typed (no typo matching) |
| `ext:pdf`, `ext:jpg,png`, `*.dll` | extension |
| `type:folder` `file` `app` `setting` `image` `video` `audio` `document` `archive` `code` `exe` | kind |
| `in:"C:\Projects"` | inside a folder (a full path) |
| `path:work` | the path contains a word |
| `size:>100MB`, `size:<10KB`, `size:1MB..5MB`, `size:empty` `tiny` `small` `medium` `large` `huge` | size |
| `date:today`, `date:yesterday`, `date:7d`, `date:2024`, `date:2024-05`, `date:>2024-01-01`, `date:2024-01..2024-03` | date modified |
| `-word` | exclude names containing a word |
| `content:word` | files containing a word (needs *Search inside files*) |
| `= expression` | calculator only |

Filters combine: `report ext:pdf date:2024 in:Documents`. An invalid filter
shows a short explanation instead of results.

Typing a path such as `C:\Users\` lists that folder; keep typing to filter it.

## Search inside files

Off by default. Turn it on in Settings › Indexing › *Search inside files*.
Then `content:budget` reads indexed text files (by extension: `.txt`, `.md`,
`.csv`, `.json`, source code and similar) looking for the word. Use `ext:` or
`in:` to narrow it. Limits keep it fast: files larger than the size you set
(default 1 MB) are skipped, and one search reads at most 256 MB or runs for
1.5 seconds. Nothing from inside your files is stored.

## Settings

Open them from the tray menu, by typing `settings` in the launcher, or with
`seek.exe --settings`. Changes apply immediately and are saved automatically.

| Page | What's there |
|---|---|
| General | open Seek with (launcher / widget / both), start with Windows, tray icon, open on startup, language, restore defaults |
| Appearance | theme (system / light / dark), accent colour (Seek blue, the Windows accent or your own `#RRGGBB`), text size, density |
| Launcher | shortcut, monitor, position, width, number of results, what happens to the last search, hide on focus loss, ignore the shortcut in full-screen apps |
| Widget | on/off, width, size, opacity, keep on top, auto-collapse, lock, hide in full screen, reset position |
| Search | which sources to search, typo tolerance, hidden files, web fallback, search engine (or your own URL with `{query}`) |
| Indexing | status, pause / resume, rebuild, indexed and excluded folders, excluded names, hidden / system files, links, rescan at startup, search inside files |
| Privacy | history on/off, clear history, clear index and caches, data folder |
| About | version, licence, third-party notices |

## Privacy

Seek works offline and has no account, telemetry, ads or update checks. It
indexes only folders you choose, with your own permissions, and never
indexes browser password and cookie stores, Windows credential stores or SSH
keys. History stays on your PC; turn it off or clear it in Settings ›
Privacy. Web searches happen only when you pick a web result, which opens
your browser.

Data folder: `%LOCALAPPDATA%\Seek` (installed) or `data\` next to
`seek.exe` (portable).

## Command line

| Command | Effect |
|---|---|
| `seek.exe` | start, or open the launcher if Seek is already running |
| `seek.exe --background` | start without showing anything (used at sign-in) |
| `seek.exe --settings` | open Settings |
| `seek.exe --toggle-widget` | show or hide the desktop widget |
| `seek.exe --quit` | close the running Seek |

## Uninstalling

Use *Settings › Apps › Installed apps › Seek › Uninstall*. You'll be asked
whether to delete your settings, history and index too. For the portable
version, quit Seek from the tray and delete its folder.
