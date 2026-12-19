# Development status — Seek 0.1.0

Last updated: 19 December 2026, after the release-readiness audit
([AUDIT_REPORT.md](AUDIT_REPORT.md)). This page separates what was
**verified** (and how) from what is only **implemented**, and lists known
gaps. Nothing here is claimed as tested unless it was.

Legend: **A** = automated test · **L** = checked live in the running app on
the development machine · **M** = measured (see
[BENCHMARKS.md](BENCHMARKS.md)) · **—** = implemented, not yet verified.

## Features

### Launcher

| Item | Status |
|---|---|
| Alt+Space opens and closes the launcher; typing searches immediately | L, M (400 presses per build, none missed) |
| Arrow keys, Enter, Esc, Tab actions, Ctrl+Enter, Alt+1…9 | L (core keys); the full shortcut list is —  |
| Actions panel and right-click menu | L |
| Hotkey taken by another app: reported in notification and Settings › Launcher | L (both Alt+Space and the fallback were taken) |
| Fallback to Ctrl+Alt+Space when only Alt+Space is taken | — (the fallback was also taken on the test machine) |
| Focus returns to the previous window on Esc | — |
| Opens on the monitor with the pointer / focused window / primary | — (one monitor available) |
| Ignored while a full-screen app runs | — |
| Light and dark themes, rounded corners, accent colour | L |
| Example searches before the first query; friendly folder paths; key hints | L |
| Right-click menu in the dark theme | L |
| Launcher states in light and dark: empty, results, selected row, actions panel, context menu, no results, calculator, unit conversion, settings row, command, web row, long query | L (captured and inspected) |
| Text size 80 % and 150 %, compact density, narrow width (480 px), fewer results, Windows accent | L |
| Footer shows a key hint on every row type (Esc Close on rows without secondary keys) | L |
| High-contrast mode | — |
| Display scaling 125, 150 and 175 %, changed while Seek was running (launcher, widget, settings re-layout, no clipping, crisp text) | L (one display; 100 % restored afterwards) |
| Moving between monitors with different DPI | — (one monitor available) |
| IME input (Chinese/Japanese/Korean) | — (standard `EDIT` control; not tried) |

### Desktop widget

| Item | Status |
|---|---|
| Bar and dropdown results, focus only on click | L (light and dark) |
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
| Query language and error messages | A (incl. 20,000 random queries: no panic) |
| Unicode folding (Azerbaijani, Turkish, Cyrillic, Greek) | A |
| Typo tolerance; prefilter never drops a real match | A (randomized, 80,000 cases) |
| Deterministic ranking; history capped below text relevance | A |
| Natural order for equal-score results | A |
| Multi-word queries for apps, settings, commands (`rebuild index`) | A |
| History, pins, remove from history, clear history (with confirmation) | A, L (confirmation) |
| Search inside files: off by default, bounded; cloud placeholders (offline / recall-on-access) skipped | A |

### Index

| Item | Status |
|---|---|
| Initial scan, persistence, incremental updates, restart | A, L, M |
| Incremental index equals a full rebuild after random create/delete/rename/move sequences | A (model-based, 5 seeds × 600 steps) |
| Corrupt index detected and rebuilt | A (every byte flip; 20,000 crafted files with valid checksums per run); L (crafted file rejected and rebuilt) |
| Config changes (roots, exclusions, protected list) force a rebuild | L (protected-list change); A |
| New exclusions hide results before the rescan finishes; exit before it never stores excluded entries | A |
| Pause, resume, rebuild | — in the UI; commands exist |
| Protected locations never indexed (incl. embedded-browser `Login Data`) | A, L |
| Watcher overflow → rescan | — (kernel overflow not triggered in tests); the bounded-queue drop path that shares the recovery is A |
| Watcher on volumes without `ReadDirectoryChangesExW` (FAT32, exFAT) | A (simulated refusal; no real FAT volume tested) |
| Disconnected drives | reported; re-checked on device arrival and on resume: A (engine), L (simulated `WM_DEVICECHANGE` to the portable build); a real USB plug-in not tested |
| Safe removal: handle released on `QUERYREMOVE`/`REMOVEPENDING`, reopened on `QUERYREMOVEFAILED` or after 10 s, quarantine against scans and re-checks | A (simulated notifications; the system accepts the registration on a real directory handle); a real USB eject not tested |

### Windows integration

| Item | Status |
|---|---|
| Single instance; `--quit`, `--settings`, `--background` | L |
| Tray icon and menu | — (icon present; menu not exercised) |
| Start with Windows (HKCU Run) | — (not toggled, to avoid changing the developer's sign-in items) |
| Sleep/resume (missing roots re-checked on resume), display changes, Explorer restart (`TaskbarCreated`) | — |
| Session end saves and exits | — |
| Accessible names and roles (MSAA): search box, results, list items, settings controls | L |
| Screen reader speech (Narrator, NVDA) | — (names and events verified; speech not listened to) |

### Settings window

| Item | Status |
|---|---|
| Eight pages, immediate apply, atomic save | L (all eight pages rendered in light and dark; theme, accent and widget switch changed live); A (parser, round trip) |
| Hotkey capture | — |
| Folder pickers, validation messages | — |
| Light and dark settings window (switches, drop-downs, fields, lists, scrolling) | L |
| Keyboard navigation: Tab order, section list, wrap-around, Esc (messages posted to Seek's own windows) | L |
| Accessible names, roles and states read through MSAA (launcher edit and results, settings sections, check boxes, combo boxes) | L |
| Narrator running while the launcher is driven: focus and selection events carry the row names | L (events observed; spoken output not heard) |

### Packaging

| Item | Status |
|---|---|
| Installer: per-user, no admin, Start menu shortcut, uninstall entry | L (silent and interactive install) |
| Uninstall removes files, shortcut, Run value, uninstall entry; stops Seek | L (silent uninstall) |
| Uninstall asks about deleting data (default No; Yes deletes, No keeps; silent keeps) | L (all three answered in an isolated profile) |
| Interactive wizard pages (destination, tasks, ready, finish with *Start Seek now*) | L |
| Upgrade over an older version | L (0.1.0 installed, then a 0.1.1 test build installed over the running app: Seek closed, files replaced, version updated, settings and autostart kept; no released older version exists) |
| Portable ZIP with `seek.portable` | L (portable mode used for all live tests) |
| SHA-256 checksums (`SHA256SUMS.txt`, LF line endings, `sha256sum -c` and `Get-FileHash` agree) | L |
| Code signing | prepared, **not signed** |
| CI workflows | written, **never run** |
| MSVC toolchain | Clippy on `x86_64-pc-windows-msvc` is clean (type-check only). Link, tests and run: — (no Visual Studio Build Tools here; only in CI) |

## Performance targets

All met on the development machine except cold start, which was not
measured after a reboot. The redesigned build was compared with 0.1.0 under
identical, alternating conditions (startup, hotkey activation, typing, memory,
idle CPU, search over 1M entries): equal within noise, typing about 2 ms
faster. The earlier open question on hotkey activation is closed (300 and 100
samples per build, p50 and p95 equal). See [BENCHMARKS.md](BENCHMARKS.md).
After the safe-removal and accessibility changes, a targeted re-check found
search over 1M entries at p50 3.49 ms / p95 12.49 ms (baseline 3.3–3.5 /
11.5–15.6), idle private bytes 5.3 MB, 0 ms idle CPU over 40 s, and 34 µs of
CPU per create/delete cycle in an indexed folder (single run on a real
profile; the earlier synthetic tree gave 23 µs, the pre-audit watcher 147 µs).

## Known limitations

1. Confirmation and information dialogs are standard Windows message boxes,
   which stay light in the dark theme.
2. No animations (none are needed for function; reduced-motion settings are
   therefore respected trivially).
3. Seek releases an indexed removable drive when Windows starts to eject
   it (see [ARCHITECTURE.md](ARCHITECTURE.md), *Safe removal*). The release,
   the reopen after a vetoed removal and the quarantine are tested with
   simulated notifications; ejecting a real USB drive is not yet tested.
4. A full scan at startup rewrites the index file (about 38 MB for 430K
   entries) when anything changed; on slow drives, turn off *Rescan at
   startup*.
5. Initials matching (`vsc`) works for apps, settings and commands, not for
   file names.
6. App-internal folders (for example Chromium's `BudgetDatabase`) can crowd
   results when `AppData` is indexed. It is hidden, and skipped, on standard
   Windows profiles.
7. Translations: infrastructure only; no language besides English yet.
8. One monitor on the test machine: moving the launcher or widget between
   monitors with different scaling is implemented to the documented APIs but
   unverified. Scaling changes on one monitor were tested (125, 150, 175 %).

## Quality gates

| Gate | Result |
|---|---|
| Builds without warnings (`clippy --all-targets`) | pass (0 warnings) |
| Formatting (`cargo fmt --check`) | pass |
| Tests | pass: 146 tests (114 unit, 9 relevance, 8 engine, 1 model-based, 9 app, 5 icon tool), debug and release |
| Performance targets | pass, except cold start not verified; audit fixes measured against the redesign commit: no regression beyond noise |
| Security review (threat model, protected locations, no network) | pass, with open risks listed in the threat model |
| Live UI verification | partial (see tables above) |
| Accessibility with a real screen reader | names, roles, states and events verified; spoken output not listened to |
| Packaging | installer and ZIP built; interactive install, upgrade, uninstall, silent mode and portable run verified; unsigned |
| CI | not run (workflows now use `--locked` and also trigger on `master`) |

**Verdict: CONDITIONAL GO** for a public 0.1 preview. The final
readiness pass found and fixed two defects (the screen-reader text repeated
the kind of a result, for example "Application, Application"; and
`SHA256SUMS.txt` had Windows line endings, so `sha256sum -c` failed). No known
release-blocking defect remains. Still open before publishing:

1. CI runs green on both toolchains. It needs the code pushed, which has not
   been done, and it is the only gate that blocks the release. MSVC has only
   been type-checked and linted here, never linked or run.
2. Recommended, not blocking: listen to Narrator read the launcher and
   settings, check two monitors with different scaling, and eject a real USB
   drive (all three are unverified here).

**NO-GO** for a "1.0" or "stable" label until those are done and the
binaries are signed.
