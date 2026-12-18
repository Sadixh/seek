# Development status — Seek 0.1.0

Last updated: 18 December 2026. This page separates what was **verified**
(and how) from what is only **implemented**, and lists known gaps. Nothing
here is claimed as tested unless it was.

Legend: **A** = automated test · **L** = checked live in the running app on
the development machine · **M** = measured (see
[BENCHMARKS.md](BENCHMARKS.md)) · **—** = implemented, not yet verified.

## Features

### Launcher

| Item | Status |
|---|---|
| Alt+Space opens and closes the launcher; typing searches immediately | L, M |
| Arrow keys, Enter, Esc, Tab actions, Ctrl+Enter, Alt+1…9 | L (core keys); the full shortcut list is —  |
| Actions panel and right-click menu | L |
| Hotkey taken by another app: reported in notification and Settings › Launcher | L (both Alt+Space and the fallback were taken) |
| Fallback to Ctrl+Alt+Space when only Alt+Space is taken | — (the fallback was also taken on the test machine) |
| Focus returns to the previous window on Esc | — |
| Opens on the monitor with the pointer / focused window / primary | — (one monitor available) |
| Ignored while a full-screen app runs | — |
| Light and dark themes, rounded corners, accent colour | L |
| High-contrast mode | — |
| Display scaling 125–200 %, moving between monitors with different DPI | — (test display ran at 100 %) |
| IME input (Chinese/Japanese/Korean) | — (standard `EDIT` control; not tried) |

### Desktop widget

| Item | Status |
|---|---|
| Bar and dropdown results, focus only on click | L |
| Launcher and widget running together | L |
| Switching modes in Settings without restart | — |
| Drag, lock, collapse, opacity, keep on top, reset position | — |
| Visible after *Show desktop*; hidden behind full-screen apps | — |
| Position kept and brought back on screen after monitor changes | — |

### Search

| Item | Status |
|---|---|
| Apps (desktop + Store) with real icons | L |
| Files and folders | A, L |
| Live updates (create, rename, move, delete) | A |
| Windows settings pages (69) | A |
| Calculator and unit conversion | A |
| Web search rows; nothing sent until chosen | A |
| Query language and error messages | A |
| Unicode folding (Azerbaijani, Turkish, Cyrillic, Greek) | A |
| Typo tolerance; prefilter never drops a real match | A (randomized, 80,000 cases) |
| Deterministic ranking; history capped below text relevance | A |
| Natural order for equal-score results | A |
| Multi-word queries for apps, settings, commands (`rebuild index`) | A |
| History, pins, remove from history, clear history (with confirmation) | A, L (confirmation) |
| Search inside files: off by default, bounded | A |

### Index

| Item | Status |
|---|---|
| Initial scan, persistence, incremental updates, restart | A, L, M |
| Corrupt index detected and rebuilt | A |
| Config changes (roots, exclusions, protected list) force a rebuild | L (protected-list change) |
| Pause, resume, rebuild | — in the UI; commands exist |
| Protected locations never indexed (incl. embedded-browser `Login Data`) | A, L |
| Watcher overflow → rescan | — (code path not triggered in tests) |
| Disconnected drives | reported; no automatic rescan on reconnect (gap) |

### Windows integration

| Item | Status |
|---|---|
| Single instance; `--quit`, `--settings`, `--background` | L |
| Tray icon and menu | — (icon present; menu not exercised) |
| Start with Windows (HKCU Run) | — (not toggled, to avoid changing the developer's sign-in items) |
| Sleep/resume, display changes, Explorer restart (`TaskbarCreated`) | — |
| Session end saves and exits | — |
| Accessible names and roles (MSAA): search box, results, list items, settings controls | L |
| Screen reader (Narrator, NVDA) | — |

### Settings window

| Item | Status |
|---|---|
| Eight pages, immediate apply, atomic save | L (General, Launcher, Indexing pages); A (parser, round trip) |
| Hotkey capture | — |
| Folder pickers, validation messages | — |
| Dark mode for the settings window | not implemented (uses the standard light Win32 controls) |

### Packaging

| Item | Status |
|---|---|
| Installer: per-user, no admin, Start menu shortcut, uninstall entry | L (silent install) |
| Uninstall removes files, shortcut, Run value, uninstall entry; stops Seek | L (silent uninstall) |
| Uninstall asks about deleting data | — (silent mode skips the question by design) |
| Interactive wizard pages and branding | — |
| Upgrade over an older version | — (no older version exists) |
| Portable ZIP with `seek.portable` | L (portable mode used for all live tests) |
| SHA-256 checksums | L |
| Code signing | prepared, **not signed** |
| CI workflows | written, **never run** |
| MSVC toolchain build | — (GNU toolchain used; MSVC path built only in CI) |

## Performance targets

All met on the development machine except cold start, which was not
measured after a reboot. See [BENCHMARKS.md](BENCHMARKS.md).

## Known limitations

1. Settings window uses standard (light) Win32 controls even in dark mode.
2. No animations (none are needed for function; reduced-motion settings are
   therefore respected trivially).
3. Disconnected drives are not rescanned automatically when they return.
4. A full scan at startup rewrites the index file (about 38 MB for 430K
   entries) when anything changed; on slow drives, turn off *Rescan at
   startup*.
5. Initials matching (`vsc`) works for apps, settings and commands, not for
   file names.
6. App-internal folders (for example Chromium's `BudgetDatabase`) can crowd
   results when `AppData` is indexed. It is hidden, and skipped, on standard
   Windows profiles.
7. Translations: infrastructure only; no language besides English yet.
8. Single-monitor, 100 % scaling test machine: multi-monitor and high-DPI
   behaviour is implemented to the documented APIs but unverified.

## Quality gates

| Gate | Result |
|---|---|
| Builds without warnings (`clippy --all-targets`) | pass (0 warnings) |
| Formatting (`cargo fmt --check`) | pass |
| Tests | pass: 112 tests (94 unit, 9 relevance, 4 engine, 3 app, 2 icon tool) |
| Performance targets | pass, except cold start not verified |
| Security review (threat model, protected locations, no network) | pass, with open risks listed in the threat model |
| Live UI verification | partial (see tables above) |
| Accessibility with a real screen reader | not done |
| Packaging | installer and ZIP built and install/uninstall verified; unsigned |
| CI | not run |

**Verdict: CONDITIONAL GO** for a public 0.1 preview, after:

1. CI runs green on both toolchains;
2. a manual pass on a second machine at 150 % scaling with two monitors
   (launcher placement, widget, DPI switching);
3. a Narrator pass over the launcher and settings;
4. the interactive installer and uninstaller (data-removal question)
   are clicked through once.

**NO-GO** for a "1.0" or "stable" label until those are done and the
binaries are signed.
