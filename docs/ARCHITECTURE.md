# Seek architecture

This document records how Seek is built and why. Where a decision had real
alternatives, they are listed with the reason for the choice.

## 1. Process model

Seek is **one per-user process** (`seek.exe`). There is no service, no helper
process, no elevation and no IPC beyond a single-instance handshake: a second
`seek.exe` sends its command (`show`, `settings`, `toggle-widget`, `quit`) to
the first with `WM_COPYDATA` and exits. The receiver accepts only those
whitelisted words.

| Thread | Lifetime | Idle cost |
|---|---|---|
| UI (main) | always | blocked in `GetMessageW` |
| `seek-search` (query dispatcher) | always | blocked on a condition variable |
| per-query workers | during a query on ≥ 150,000 entries | scoped threads, up to 8, joined before the query returns |
| `seek-index` (indexer) | always | blocked on a channel |
| `seek-watch` | while indexing roots exist | blocked in `GetQueuedCompletionStatus` |
| `seek-scan` + scanner workers | only during a scan | exit when done |
| `seek-icons` (COM STA) | while the launcher or widget has shown results | blocked on a channel |
| `seek-apps`, `seek-exec` (COM STA) | one short task each | exit when done |

No thread polls while Seek is idle. Timers run only while they have work:
index-progress text (500 ms, only while the launcher is visible during a
scan), the settings-save debounce (400 ms), a one-shot delta flush (2 s after
the launcher closes) and a one-shot app refresh 1.5 s after startup.
Measured idle cost: 0.06 % of one core and 4.1 MB private working set
(see [BENCHMARKS.md](BENCHMARKS.md)).

## 2. Crates

* `seek-core` — the engine: Unicode folding, matching, query language,
  ranking, calculator and unit conversion, settings model, usage history,
  the on-disk index format, the file-system scanner and watcher, the search
  orchestrator, protected locations and localisation. Everything except the
  scanner and watcher is platform-neutral and unit-tested.
* `seek` — the Windows application: Win32 windows, rendering, launcher,
  desktop widget, settings window, tray, global hotkey, shell integration
  (apps, icons, launching), accessibility hooks and resources.
* `tools/icongen` — reproducible generator for the icon and installer
  artwork (`assets/`), driven by `scripts/brand.ps1` from the logo in
  `assets/brand/`.

Dependencies are deliberately minimal: `windows-sys` (Microsoft's raw Win32
bindings) and `memchr` (SIMD substring search). Everything else — settings
format, CRC-32C, calculator, folding tables, PNG/ICO/BMP writers, icon
rasterizer — is implemented in the repository. The release executable
imports only Windows system DLLs.

## 3. User interface technology

**Decision:** native Win32 windows, standard `EDIT` and `LISTBOX` controls,
and custom rendering into a 32-bit DIB back buffer with GDI ClearType text and
an in-house anti-aliased shape rasterizer.

| Option | Memory | Accessibility | IME | Verdict |
|---|---|---|---|---|
| Electron / WebView2 | 80–200 MB | good | good | rejected: weight, Chromium |
| egui / iced (GPU) | 30–80 MB (GPU context) | partial (AccessKit) | partial | rejected: GPU context cost |
| Direct2D + custom controls | 15–30 MB (driver DLLs) | UIA by hand | TSF by hand | rejected for v1: risk to accessibility and IME |
| **Win32 controls + GDI + own AA** | lowest | standard controls expose MSAA/UIA | native `EDIT` handles IME | **chosen** |

How it works:

* The query box is a real `EDIT` control: IME, caret, selection, clipboard
  and UI Automation come from Windows.
* The result list is an owner-drawn `LISTBOX` with `LBS_HASSTRINGS`: every
  row carries an accessible string ("Notepad, Application"). While focus
  stays in the query box, result counts and selection changes are announced
  with `UiaRaiseNotificationEvent` (only when a UIA client is listening).
* Controls without a visible label get accessible names through
  `IAccPropServices::SetHwndPropStr` (Dynamic Annotation): "Search",
  "Results", "Settings sections".
* Rows are painted by Seek: anti-aliased rounded shapes come from a small
  coverage rasterizer; text is GDI ClearType; icons are alpha-composited.
* High-contrast mode switches every colour to system colours and draws
  borders instead of shadows.
* Windows 11 rounded corners, border colour, caption colour and dark title
  bars come from documented DWM attributes. Per-Monitor V2 DPI awareness is
  declared in the manifest; every size is in device-independent pixels.
* One palette (`theme.rs`) drives every surface: launcher, widget, settings
  and the key hints, in light, dark and high contrast. The accent defaults to
  the logo's blue; the Windows accent or a custom colour can replace it, and
  every combination is checked against WCAG contrast ratios in a unit test.
* The settings window keeps real Win32 controls so that Tab order, access
  keys, screen readers and high contrast behave as in any Windows dialog
  (`IsDialogMessage`). Only their painting is Seek's: check boxes become
  full-row switches and push buttons are restyled through the common
  controls' `NM_CUSTOMDRAW` notification; drop-downs are owner-drawn
  `COMBOBOX`es whose closed state is painted by a subclass; text fields are
  borderless `EDIT`s inside a frame painted by the page; the page scrolls
  with `ScrollWindowEx` and a thin overlay scroll thumb.
* Popup menus (tray, right-click) follow the theme through uxtheme's
  app-mode export (`SetPreferredAppMode`, ordinal 135, and `FlushMenuThemes`,
  136). This is the one undocumented call in Seek, used by Windows' own apps
  for the same purpose. It is only attempted on Windows 10 1903 (build
  18362) or later, it affects only this process, and if the export is
  missing menus simply keep the system style.
* Symbols (chevrons, Enter, pin, the settings page icons) are drawn from
  signed-distance shapes in `seek-core/src/art.rs`; the logo is the
  application icon resource, loaded at the exact pixel size needed.

The desktop widget is a normal top-level tool window (`WS_EX_NOACTIVATE`
until clicked). It stays visible after *Show desktop* by re-asserting its
z-order when the foreground window changes (`SetWinEventHook`,
`EVENT_SYSTEM_FOREGROUND`, out of context) and hides itself while a
full-screen application covers its monitor (`SHAppBarMessage`
`ABN_FULLSCREENAPP` plus a foreground-bounds check). It does not reparent
itself into the desktop's `WorkerW`/`Progman` windows: that trick is
undocumented and breaks between Windows builds.

## 4. Index

### 4.1 What is indexed and how

Directory enumeration runs **as the current user** with
`GetFileInformationByHandleEx(FileFullDirectoryInfo)` (64 KiB batches per
system call). Windows enforces ACLs, so the index can only contain names the
user is allowed to list; folders that deny access are counted and skipped.
Seek never reads the MFT or USN journal, never opens volume handles and never
enables backup privileges (those need administrator rights and would expose
other users' file names).

* SSD vs HDD is detected with `IOCTL_STORAGE_QUERY_PROPERTY`
  (`StorageDeviceSeekPenaltyProperty`): 4 scanner threads on SSD, 2 when any
  root is on a drive with seek penalty.
* Reparse points (junctions, symbolic links) are recorded but not followed by
  default; following is optional and cycle-safe (volume serial + file ID set).
* Cloud placeholders are indexed by name only and never read; content search
  skips files marked offline or recall-on-access, so it never starts a
  download.
* Hidden and system entries are skipped unless enabled in Settings.
* **Protected locations** (`seek-core/src/protect.rs`) are never indexed,
  listed or read, whatever the settings say: Windows credential stores and
  key material (`Microsoft\Credentials`, `Protect`, `Crypto`, `Vault`,
  `SystemCertificates`, `TokenBroker`, `IdentityCache`), the profiles of
  installed browsers, `.ssh`, `.gnupg`, `.aws`, `.azure`, `.kube`, `.docker`,
  and, **by file name wherever they appear**, browser password, cookie and key
  stores (`Login Data`, `Web Data`, `Cookies`, `Local State`, `key4.db`,
  `logins.json`, …, including copies inside apps with embedded browsers), SSH
  private keys and similar credential files. The list's version is part of
  the index configuration hash, so changing it rebuilds existing indexes.

### 4.2 Storage: immutable memory-mapped segment + in-memory delta

The index is a single file, `index.<generation>.seek`, laid out as columns:
parent ids, folded names (search form), display names, sizes, modification
times, flags and child ranges. Entries are stored breadth-first, so

* every parent id is smaller than its children's ids (validated on load,
  which also rules out cycles), and
* the children of a directory are contiguous and sorted, so resolving a path
  is a binary search per path component with no extra memory.

The file is **memory-mapped read-only**: opening and validating a
1,000,000-entry index takes about 65 ms, its pages do not count as private
memory, and Windows can trim them when Seek is idle. Changes from the watcher
go to a small in-memory **delta** (tombstones, renames and moves, added
entries, metadata overrides). When the delta grows, shortly after the
launcher closes, and at exit, a new generation is written beside the old one
(write → flush → rename) and swapped in.

The file is validated before use: magic, format version, configuration hash,
header and payload CRC-32C, section bounds and alignment, UTF-8, offset
monotonicity, parent ordering and child ranges. Any failure discards the file
and triggers a rebuild; a corrupt index cannot cause out-of-bounds access.
An index built with different roots, exclusions or options (or an older
protected-locations list) is discarded the same way.

### 4.3 Keeping it current

* **While running:** `ReadDirectoryChangesExW` (extended information, so no
  extra `stat` calls) on each root with an I/O completion port. The extended
  call is documented for NTFS only; where a volume refuses it (FAT32, exFAT,
  some network shares) that root falls back to `ReadDirectoryChangesW` for
  good. After a small batch the watcher waits 25 ms before re-arming, so
  bursts of changes arrive as one batch (the kernel keeps recording on the
  open handle meanwhile); large batches and overflows re-arm at once. New
  folders are scanned as subtrees and grafted in. A kernel-buffer overflow
  triggers a full rescan, also when it happens during a scan.
* **Watcher → indexer** uses a bounded queue (1,024 batches in flight). The
  watcher never blocks on it: when it is full, the batch is dropped and one
  rescan is scheduled, the same recovery as a kernel overflow. Batches from a
  watcher that has since been replaced (settings change, pause) are ignored.
* Folders declined as hidden or system are remembered for 30 seconds, so
  churn inside them (for example browser caches under `AppData`) costs no
  `stat` per event.
* **At startup:** the previous index is served immediately. With *Rescan at
  startup* on (the default), a background scan builds a fresh segment; if its
  content is identical to the stored one nothing is written, otherwise a new
  generation replaces it. Events that arrive during a scan are recorded and
  replayed onto the new segment.
* **Unavailable roots** (a disconnected drive) are reported on the Indexing
  page. Their entries stay until the next scan. When a volume arrives
  (`WM_DEVICECHANGE` / `DBT_DEVICEARRIVAL`) or the PC resumes from sleep,
  Seek checks the missing roots again; those that are back get a watcher and
  a rescan.
* **Safe removal.** An open handle on a drive blocks Windows' eject, so the
  watcher registers each root's handle with `CM_Register_Notification`. On
  `QUERYREMOVE` (safe eject) or `REMOVEPENDING` (surprise removal) it closes
  the handle *before the notification returns* (the callback waits for the
  watcher thread, at most two seconds, and never vetoes the removal), then
  reports the root as released. The indexer marks it unavailable and, if a
  scan is running, restarts that scan without the drive. While a device is
  being removed its roots are quarantined (`watch::is_removing`): no new
  watcher, scan or missing-root re-check opens them. If another program
  vetoes the removal (`QUERYREMOVEFAILED`), or nothing more is heard within
  10 seconds, the watcher reopens the root and the indexer rescans it,
  since changes in between were not seen. When the device is gone
  (`REMOVECOMPLETE`) the root is reported lost like any missing folder, and
  the arrival re-check above brings it back when the drive returns. File
  handles held by other programs, or by Seek's own short-lived reads (a
  directory listing, a content search), are not touched: those last
  milliseconds and are not held between operations.
* **After a settings change** the existing index is still served while the
  new scan runs, but results are filtered by the new roots, exclusions and
  hidden/system options, so a newly excluded folder disappears at once. The
  delta is compacted under the configuration the index was built with, so an
  exit before the rescan finishes cannot store excluded entries under the new
  configuration.

### 4.4 Searching

* Every result must contain at least one query term in its own name (or, with
  no terms, match an extension filter). Candidates come from SIMD `memmem`
  scans of the contiguous folded-name arena, mapped back to entries with a
  moving cursor; with several terms the hits are combined in a bitset.
* Candidates are filtered by kind, extension, size, date and exclusions, then
  matched and scored. Terms that are not in the name must be in an ancestor
  folder's name; folder masks are memoised per directory.
* Indexes of 150,000 entries or more are split into ranges searched by up to
  8 scoped threads. Every query carries a generation number and stops as soon
  as a newer one arrives, so typing never queues work.
* Top-K selection uses a bounded heap; ordering is fully deterministic.
* **Typo tolerance** (one edit for 4–6 characters, two for longer terms;
  insertions, deletions, substitutions and adjacent swaps) runs only when the
  exact pass returns fewer results than the list can show. Names are first
  checked with an exact prefilter: each query byte class missing from a name
  costs at least one edit, so names missing more classes than the budget are
  skipped without running the matcher. The survivors are filtered as above
  and then matched with a branch-free bit-parallel Myers/Hyyrö matcher. A
  seeded randomized test checks that the prefilter never rejects a name the
  matcher accepts.

## 5. Text normalisation

Names and queries are *folded* for matching: lower-cased, diacritics removed
(é→e, ş→s, ç→c, ğ→g, ö→o, ü→u, ə→e), Turkish/Azerbaijani İ and ı → i,
Cyrillic ё→е, Greek tonos removed, full-width ASCII narrowed, combining marks
dropped. Ranking then rewards exact (unfolded) matches, so "Şəkil" still beats
"Sekil" for the query "şəkil". The fold table is hand-written and tested;
there is no ICU dependency. Result lists are naturally sorted where order is
by name (`file2` before `file10`).

## 6. Ranking

Scores are integers; ties break on kind, then title, then key, so ordering is
fully deterministic. Text relevance dominates:

| Match class | Base |
|---|---|
| exact name (or name without extension) | 1000 |
| prefix | 800 |
| word-boundary prefix (space, `_`, `-`, `.`, camelCase) | 650 |
| acronym (e.g. `vsc` → Visual Studio Code) | 600 |
| substring | 450 |
| fuzzy subsequence | 200–400 |
| typo (edit distance 1–2) | 150–300 |

Adjustments: category (applications +250, settings +120, folders +20),
usage frequency (capped), query-specific learning (capped), pins, recency of
modification, path depth, hidden/system/temporary penalties. The caps keep
history from overriding a clearly better textual match; the relevance suite
(`crates/seek-core/tests/relevance.rs`) checks this.

## 7. Applications

Installed applications come from the shell's **AppsFolder**
(`FOLDERID_AppsFolder`), the same source as Start's "All apps". It covers
desktop and Microsoft Store applications and shortcuts and is already
de-duplicated by Windows. Apps are enumerated on a short-lived COM thread,
cached on disk (`apps.cache`) for instant startup, refreshed 1.5 s after
startup and again when the launcher opens if the list is older than 60
seconds. Launch goes through the shell with the app's parsing name; files
and folders open with `ShellExecuteExW` and their default handler. Nothing is
ever executed because of what was typed: only the user's explicit choice of a
result runs it, and *Run as administrator* goes through the normal UAC prompt.

## 8. Settings and data

All per-user data lives in `%LOCALAPPDATA%\Seek` (or `.\data` beside the
executable when a `seek.portable` file is present): `settings.ini`,
`index.*.seek`, `apps.cache`, `usage.tsv`, `pins.tsv` and `seek.log`
(rare errors such as a failed hotkey registration or settings save; timing
and indexing traces only with `SEEK_TRACE=1`; rotated at 1 MiB). Writes are atomic (temporary file, flush,
replace). Settings are parsed by a strict, line-based reader with size limits:
unknown keys are ignored, invalid values fall back to defaults, and nothing in
the file is executed or expanded.

## 9. Localisation

Every user-visible string has an id (`seek-core/src/i18n.rs`). English is
compiled in; other languages are `locales/<code>.txt` files of `Id = text`
lines next to the executable, listed in Settings › General › Language.
Missing lines fall back to English. `locales/en.template` lists every id and
is kept current by a test; `i18n::check` reports unknown ids and placeholder
mismatches. Azerbaijani, Turkish and Russian are prepared for (folding,
template, language picker) but not yet translated.

## 10. Security model

See [THREAT_MODEL.md](THREAT_MODEL.md). Summary: least privilege, no network
code (a web search opens the user's browser, only on explicit choice), no
execution derived from text, protected locations, `https`-only web search
templates, sanitised display of control and bidirectional-override
characters, bounded file reads, and validated, bounds-checked index loading.
