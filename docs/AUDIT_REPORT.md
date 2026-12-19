# Seek — engineering, security and release-readiness audit

19 December 2026. Independent audit of the repository at `27e34fd` (the
redesign plus benchmarks), with fixes. Everything below separates what was
**confirmed** (reproduced, then shown fixed by a test or a live run) from what
is **hypothetical** (found by reading code or documentation, not
reproduced).

All tests ran on the development machine (Intel Core i5-9300H, 4 cores and 8
threads, Windows 11 build 26300, one 1080p display at 100 %). No real user
data, credentials or Seek configuration were read or changed. Live checks
used isolated portable copies (`seek.portable`) on synthetic trees in a
scratch folder. Input went only to Seek's own windows as posted messages,
never as global keystrokes. Nothing was pushed, published, installed, signed
or elevated, and the machine was not rebooted.

## 1. Baseline claims

| Claim | Result | How |
|---|---|---|
| Commits `8acbe19`, `675c4de`, `27e34fd` | confirmed | `git log` |
| `seek.exe` ≈ 1.53 MB | confirmed: 1,527,808 bytes | release build of `27e34fd` in a separate worktree |
| Idle private working set 3.9 MB | confirmed: 3.70–4.01 MB | portable instance, 121K entries, 4 processes |
| Launcher open 7.75 MB | consistent: 7.18–7.21 MB | smaller synthetic data set than the original 431K profile |
| p95 startup 24.8 ms | not reproduced exactly: startup is bimodal, about 22 or 35 ms per process (§6) | `SEEK_TRACE=1` |
| p95 hotkey 22.0 ms | 13.2 ms | posted `WM_HOTKEY`, which is a different method from the original's |
| p95 keystroke 28.1 ms | 28.0 ms | posted `WM_CHAR`, 121K entries |
| p95 1M search 17.7 ms | not re-run on the real 1.03M-entry `D:` drive, to avoid a long disk-bound test while the machine was in use; synthetic 1M: 11.5–15.6 ms | `seek-bench synth 1000000` |
| 119 tests | confirmed | `cargo test --workspace --locked` at `27e34fd` |
| 0 clippy warnings | confirmed, also with `-D warnings` | `cargo clippy --workspace --all-targets` |
| Two dependencies | confirmed: `windows-sys` and `memchr` direct; the lockfile has 11 more crates, all from the `windows-sys` family (`windows-targets`, `windows-link`, import libraries) | `Cargo.lock` |

## 2. Confirmed findings

Severity: **P0** data loss or a security hole reachable without user
action; **P1** a crash, hang or privacy breach that normal use can reach;
**P2** wrong behaviour with a workaround, or a breach that needs local write
access; **P3** minor issues, documentation and hygiene.

| ID | Sev. | Area | Finding | Status |
|---|---|---|---|---|
| F1 | P1 | Search | `date:` with a non-ASCII last character kills the search thread | fixed, tested, live-verified |
| F2 | P1 | Privacy | Exit after adding an exclusion could store excluded entries under the new configuration | fixed, tested |
| F3 | P1 | Reliability | Watcher can deadlock the indexer (full queue while the watcher is being stopped) | fixed, tested |
| F4 | P2 | Privacy | Newly excluded folders stay in results until the rescan ends | fixed, tested |
| F5 | P2 | Privacy | Content search opens cloud placeholders (can start downloads) | fixed, tested |
| F6 | P2 | Robustness | Index file crafted with valid checksums panics the indexer at every start | fixed, tested, live-verified |
| F7 | P2 | Reliability | No live updates on FAT32 or exFAT volumes | fixed, unit-tested (simulated) |
| F8 | P2 | Reliability | Watcher overflow during a scan is ignored | fixed |
| F9 | P2 | Reliability | Reconnected drives are never re-indexed | fixed, tested, live-verified (simulated arrival) |
| F10 | P2 | Performance | 145–361 µs of CPU per file event under churn | fixed, measured |
| F11 | P2 | Function | *Run as administrator* fails for apps launched by known-folder path | fixed, unit-tested |
| F12 | P3 | Visual | One folder's `desktop.ini` icon changes the icon of every folder | fixed, tested, live-verified |
| F13 | P3 | Diagnostics | Thread panics leave no trace | fixed, live-verified |
| F14 | P3 | Docs | `docs/BUILDING.md` garbled (`S`→`e`, `T`→`o`) | fixed |
| F15 | P3 | Docs | ARCHITECTURE says `seek.log` exists only with `SEEK_TRACE` | fixed |
| F16 | P3 | Benchmarks | `bench-compare.ps1` sums memory of every `seek*` process | fixed |
| F17 | P3 | CI | Workflows ignore the lockfile and the local `master` branch | fixed (not run) |
| F18 | P3 | Hygiene | Mixed CRLF/LF with no `.gitattributes` | fixed |

### F1 — `date:` filter crash (P1)

* **Where:** `crates/seek-core/src/query.rs:393` (was `:392`,
  `s.split_at(s.len() - 1)`).
* **Cause:** the unit was cut off as the last *byte*. A value ending in a
  multi-byte character (`date:həftə`, `date:5ş`) split inside it and panicked.
* **Impact:** the panic ended the search thread. From then on, no query
  showed results until Seek was restarted. Live, at `27e34fd`: after typing
  `date:həftə` the launcher stayed blank for every later query and the
  process had 11 threads instead of 12. Azerbaijani and Turkish users can hit
  this by normal typing.
* **Fix:** take the unit with `char_indices().last()`, require a non-empty
  number, and use `checked_mul` for weeks, months and years (overflow was a
  second panic path).
* **Tests:** new cases in `dates()` (`:683`); `random_queries_never_panic`
  (`:719`) parses 20,000 random queries mixing every filter, Unicode
  (`Şəkil`, `İstanbul`, `ß`, `ǅ`, emoji, BOM, NUL) and extreme numbers.
  `random_highlights_are_char_aligned` (`results.rs`) checks 20,000 random
  highlight ranges and found nothing.
* **Verified:** the live check shows "Invalid date filter", and later
  queries work.

### F2 — excluded entries stored after an early exit (P1, privacy)

* **Where:** `crates/seek-core/src/engine.rs:1441` (`compact`); at `27e34fd`
  it was `:1243`, which installed with `self.hash()`.
* **Cause:** compaction stamped the segment and delta with the hash of the
  *current* settings, although they were built under the *old* ones. If the
  user added an exclusion (or removed a folder) and Seek exited before the
  rescan finished, the stored index claimed to match the new settings and
  still held the excluded names. With *Rescan at startup* off, they stayed
  searchable until a manual rebuild.
* **Fix:** compaction uses the segment's own `config_hash()`, so the next
  start sees a mismatch and rebuilds. A failed compaction now waits 60 s
  before retrying (`:1455`) instead of retrying on every event batch.
* **Test:** `exit_after_settings_change_does_not_keep_excluded_items`
  (`tests/engine.rs:280`). It fails with the old line and passes with the
  fix.

### F3 — watcher/indexer deadlock (P1)

* **Where:** `engine.rs:129` (`WatchGate`) and `:1285`; at `27e34fd`,
  `:1122` (`tx.send(Cmd::Watch(m))`).
* **Cause:** the watcher thread blocked on a bounded channel (4,096
  commands) that the indexer drains. When the indexer stopped the watcher
  (settings change, pause, shutdown), it joined the watcher thread. A
  watcher blocked on a full queue could never finish, so the indexer hung,
  and with it settings changes, pause and exit.
* **Reproduction:** a burst of file events that fills the queue while
  settings are changed. This is timing-dependent and was not reproduced
  live. The blocking send and join are plain from the code, so the cause is
  confirmed.
* **Fix:** the watcher never blocks. `WatchGate::forward` counts batches in
  flight (at most 1,024). If the queue is full it drops the batch and sets a
  flag, and the indexer then runs one rescan, the same recovery as a kernel
  overflow. Batches are tagged with a watcher epoch, so a replaced watcher's
  leftovers are ignored (`:1648`).
* **Test:** `watcher_forwarding_never_blocks` (`engine.rs:1780`).

### F4 — excluded folders visible until the rescan ends (P2, privacy)

* **Where:** `engine.rs:747` (`Visible`) and `:972` (in `compose`).
* **Cause:** after a settings change, the old index was served unfiltered
  until the new scan replaced it. On a large hard disk that took from
  seconds to many minutes (the first `D:` scan took 903 s).
* **Fix:** while the index's configuration hash differs from the settings,
  results and content-search candidates are filtered by the current roots,
  exclusions and hidden/system options. The filter then asks for 4× the
  results so the list stays full.
* **Test:** `new_exclusions_apply_before_the_rescan`
  (`tests/engine.rs:243`), with the index paused so the rescan cannot help.
  `root_containment` (`engine.rs:1828`) covers drive roots and trailing
  backslashes.

### F5 — content search hydrates cloud files (P2, privacy and cost)

* **Where:** `crates/seek-core/src/content.rs:92` and `:113`, plus
  `engine.rs:1088`.
* **Cause:** `content:` opened every candidate file, including OneDrive and
  other placeholders. Reading a placeholder makes Windows download it. That
  contradicted the threat model and ARCHITECTURE ("never read").
* **Fix:** skip entries flagged offline in the index, and check the file's
  attributes (`OFFLINE`, `RECALL_ON_OPEN`, `RECALL_ON_DATA_ACCESS`) before
  opening.
* **Tests:** `offline_files_are_not_read` (`content.rs:177`) and
  `content_search_skips_offline_files` (`tests/engine.rs:312`), both using
  `SetFileAttributesW(OFFLINE)` on a synthetic file. Real OneDrive hydration
  was not tested, because no cloud account was used.

### F6 — crafted index panics the loader (P2)

* **Where:** `crates/seek-core/src/index/segment.rs:515`.
* **Cause:** validation read `fold[b - 1]` with `b = fold_off[i + 1]`
  before that offset had been bounded. Later offsets are checked in later
  rounds of the loop. A file with a correct CRC and one huge offset panicked
  with an index out of bounds. Rust's bounds check made this a panic, not
  memory corruption.
* **Impact:** anyone who can write `%LOCALAPPDATA%\Seek` (that is, code
  running as the user) could stop file search at every start, without a
  rebuild. Random disk corruption cannot do this, because the CRC would
  fail.
* **Fix:** bound the offset first.
* **Test:** `crafted_files_with_valid_checksums_never_panic` (`:762`)
  mutates 1–4 bytes of header fields or payload, recomputes both CRCs, then
  loads and walks the result, 20,000 times per run. It found this bug on its
  first run. A one-off run of 2,000,000 iterations found nothing more.
* **Live check:** a 584-byte index crafted in Python with valid CRCs. With
  the old loader, `seek.log` showed "panic in thread seek-index at
  …segment.rs:515" and 10 threads ran. With the fix, 12 threads ran, the
  file was rejected and a correct index was written.

### F7 — no live updates on FAT32/exFAT (P2)

* **Where:** `crates/seek-core/src/watch.rs:114` (`issue`).
* **Cause:** Microsoft documents `ReadDirectoryChangesExW` as supported only
  on NTFS ([docs](https://learn.microsoft.com/windows/win32/api/winbase/nf-winbase-readdirectorychangesexw));
  plain `ReadDirectoryChangesW` works more widely
  ([docs](https://learn.microsoft.com/windows/win32/api/winbase/nf-winbase-readdirectorychangesw)).
  Seek only tried the extended call, so on most USB sticks the root got no
  watcher.
* **Fix:** per root, if the extended call is refused, fall back to the plain
  call for good, and parse both record formats.
* **Tests:** `falls_back_when_extended_api_is_refused` (`:405`) uses a fake
  extended function that always fails; the change still arrives.
  `parses_both_record_formats_and_survives_truncation` (`:456`) tries every
  truncation of synthetic records. No real FAT volume was available, and
  making one needs administrator rights.

### F8 — overflow during a scan ignored (P2)

* **Where:** `engine.rs:1305` (`events_lost`); at `27e34fd`, `:1429`.
* **Cause:** on kernel-buffer overflow, Seek started a rescan only if no
  scan was running. During a scan, the lost events were simply gone, and the
  running scan may already have passed those folders.
* **Fix:** during a scan, set the replay-overflow flag so another scan
  follows.
* **Verification:** code review plus the shared recovery path in F3's test.
  A real kernel overflow was not triggered.

### F9 — reconnected drives never re-indexed (P2)

* **Where:** `crates/seek/src/app.rs:816` and `:826`;
  `engine.rs:413` and `:1314`.
* **Cause:** a root that went missing stayed missing until a rebuild or
  restart (STATUS listed this as a known gap).
* **Fix:** on `WM_DEVICECHANGE`/`DBT_DEVICEARRIVAL` and on resume from
  sleep, missing roots that exist again get a watcher and a rescan.
  `lParam` is not read, so a forged broadcast can only cause a re-check.
* **Tests:** `missing_folder_is_indexed_when_it_returns`
  (`tests/engine.rs:341`). Live: a real 20-byte `DEV_BROADCAST_VOLUME` sent
  to the portable instance produced "1 missing folder(s) are back", a
  rescan, and 121,204 → 121,207 entries. Windows rejects a posted
  `WM_DEVICECHANGE` (error 1159) and one with a null `lParam` (error 87).
  A physical USB plug-in was not tested.

### F10 — watcher CPU under churn (P2)

This is one mechanism behind the 26 MB / 70 % idle spike (§6).

* **Cause:** every completion re-armed the read at once, so each create or
  delete cost a wake-up. Events under hidden, unindexed folders (for example
  browser caches in `AppData` when the profile is a root) cost a `stat` each
  time.
* **Fix:**
  * After a small batch, wait 25 ms before re-arming (`watch.rs:33`). The
    kernel keeps recording on the open handle in the meantime. Large batches
    and overflows re-arm at once.
  * Remember up to 64 declined hidden or system folders for 30 s
    (`engine.rs:708`).
* **Measured:** a 10,000-cycle create/delete loop, CPU per cycle (medians of
  3 runs):

  | Folder | Before | After |
  |---|---:|---:|
  | Excluded | 145 µs | 9.4 µs |
  | Hidden | 361 µs | 7.8 µs |
  | Indexed | 147 µs | 23.4 µs |

  `skipped_folders` (`engine.rs:1811`) covers the cache. The model test (§5)
  shows that the delayed re-arm loses nothing.

### F11 — *Run as administrator* for known-folder apps (P2)

* **Where:** `crates/seek/src/shell.rs:78`.
* **Cause:** any app ID containing `\` was treated as a file path. Desktop
  apps are often listed under a known-folder path (`{GUID}\Vendor\app.exe`),
  so they failed with "not found" instead of showing the UAC prompt.
* **Fix:** only absolute drive or UNC paths are files; anything else goes
  through `shell:AppsFolder`.
* **Test:** `runas_targets`. The UAC prompt itself was not shown.

### F12 — folder icon leak (P3)

* **Where:** `crates/seek/src/icons.rs:70`.
* **Cause:** all folders shared one cache key, filled from whichever folder
  was drawn first. A folder with a custom `desktop.ini` icon, for example one
  extracted from a downloaded ZIP, changed the icon of every folder.
* **Fix:** the shared folder icon is always taken from Seek's own data
  folder.
* **Verified:** live at `27e34fd`, both a starred and a plain folder showed
  the star; after the fix, both showed the plain icon.
  `folder_icons_come_from_a_plain_folder` (`icons.rs:316`).

### F13 — panics leave no trace (P3)

* **Where:** `crates/seek/src/main.rs:140`.
* **Fix:** a panic hook writes the thread name and source location to
  `seek.log`. It deliberately does not write the message, which can quote
  query text or file names.
* **Verified:** live with F6.

### F14–F18 — documentation, scripts, CI, hygiene (P3)

* **F14:** `docs/BUILDING.md` at `27e34fd` had every capital `S` replaced by
  `e` and `T` by `o` ("# Building eeek"). It is now restored line by line
  from `675c4de`, with `27e34fd`'s new icon section fixed by hand.
* **F15:** `seek.log` also records rare errors (hotkey registration, failed
  saves) without `SEEK_TRACE`. ARCHITECTURE §8 now says so.
* **F16:** `scripts/bench-compare.ps1` read
  `\Process V2(seek*)\Working Set - Private`, which adds every `seek*`
  process (a second instance that is still exiting, `seek-bench`). It now
  samples the measured process by id.
* **F17:** `ci.yml` and `package.ps1` now pass `--locked`, CI also triggers
  on `master` (the local branch), and checkout no longer keeps the token
  (`persist-credentials: false`). The workflows have **never run**, because
  that needs a push.
* **F18:** 27 tracked text files were CRLF and 55 were LF, with no
  attributes. A `.gitattributes` (`* text=auto`, binary assets marked) and a
  separate renormalising commit fix this.

## 3. Hypothetical findings and residual risks

Not reproduced, or out of reach without disruptive steps:

| ID | Sev. | Risk | Notes |
|---|---|---|---|
| H1 | P2 | A safe eject of a removable root may be refused while Seek keeps its watch handle open | Seek did not register for device-removal notifications. Workaround: pause indexing. **Since addressed:** the watcher now releases the handle on removal requests (see ARCHITECTURE.md, *Safe removal*); tested with simulated notifications, a real USB eject is still to be tested. |
| H2 | P3 | Shell icon extraction for `.lnk`, `.url` or `desktop.ini` that names an icon on a UNC path may contact that host | Explorer behaves the same way. Not tested; it would need a network share. |
| H3 | P3 | Query terms beyond 8 are ignored silently | `index/search.rs:49` (`MAX_TERMS`). By design for bounded cost; not surfaced in the UI. |
| H4 | P3 | Memory-mapped index on removable media: if the device vanishes, reading a page could raise an in-page error | Normal roots keep the index in `%LOCALAPPDATA%`, so this applies only to portable mode run from a USB stick. Not tested. |
| H5 | P3 | Same-user processes can send the whitelisted `WM_COPYDATA` words or a fake device arrival | Same trust boundary as the user. Effects are limited to show, settings, quit and re-check. |
| H6 | — | FAT/exFAT fallback, real kernel overflow, real USB arrival, real OneDrive hydration | Covered by simulated tests only. |

## 4. Security review summary

* **Network:** there is no network code. A search of all crates for sockets,
  WinHTTP, WinINet and `URLDownload` finds nothing. Web rows open the
  default browser only when chosen.
* **Privileges:** per-user install (`PrivilegesRequired=lowest`), no
  services or drivers. No raw-disk access, MFT, USN journal or backup
  privilege. Elevation only through the shell's `runas` with the user's
  click. None of this was changed.
* **Inputs:**
  * the settings parser, `WM_COPYDATA` whitelist and query parser were
    reviewed;
  * the index loader was tested with every byte flipped and with crafted,
    correctly checksummed files (F6);
  * the parser was tested with random queries (F1).
* **Privacy:** protected locations are unchanged. F2, F4 and F5 closed
  three ways that names or content could leak past the user's settings.
* **`unsafe`:** 355 blocks, each with a `SAFETY` comment (enforced by
  `clippy::undocumented_unsafe_blocks`). `unsafe_op_in_unsafe_fn` is denied.
* **Dependencies:** `windows-sys` 0.60.2 and `memchr` 2.8.4. No advisories
  were found for either in the [RustSec database](https://rustsec.org/advisories/)
  on 19 December 2026. `cargo audit` was not installed, to avoid installing
  software.
* **Supply chain:**
  * The workflow actions are pinned by tag, not by commit SHA.
  * `package.yml` installs the latest Inno Setup from Chocolatey, without a
    pinned version.
  * Both are left as recommendations: pinning to a SHA or version needs
    values that can be checked against the publishers, which this offline
    audit could not do.
* **Signing:** binaries are unsigned. Nothing was signed or bought.

## 5. Search correctness and index reliability

* **Unicode folding:** existing tests cover Azerbaijani `Ə/ə`, Turkish
  dotted and dotless `I`, Cyrillic and Greek. The audit added random queries
  and highlight ranges over the same alphabets (F1).
* **Model-based index test:** `tests/model.rs:187`. For 5 seeds:
  * grow a tree of at least 300 entries;
  * apply 600 random creates, deletes, renames, cross-folder moves and file
    replacements through the real event path, compacting every 150 rounds;
  * after each step, compare paths, lookups, live count and search results
    against a model, against a fresh rebuild and against brute force.

  The test also asserts that each kind of event occurred at least 50 times,
  so it cannot pass vacuously. It found no divergence.

## 6. Anomalies

### The 26 MB / 70 % CPU idle window

This window was seen once in `27e34fd`'s benchmark run and did not recur
there. It was not reproduced exactly in this audit. Three mechanisms can
each produce such a window; the cause is **probable, not confirmed**:

1. **The startup rescan's transient tables.** A rescan of an unchanged
   121K-entry tree peaked at 19.5 MB private bytes and settled to 5.2 MB
   within about 3 s, using 781 ms of CPU. The original profile had 431K
   entries, so its peak would be larger. A scan that finished late in the
   window explains the memory figure.
2. **Watcher CPU under file churn in hidden folders** (F10): 145–361 µs per
   event before the fix. A few thousand events per second from browser
   caches would give tens of percent of a core. Fixed.
3. **The benchmark's counter summed all `seek*` processes** (F16). Fixed.

### 16.9 vs 17.7 ms p95 on the 1.03M-entry drive

The same effect appeared in this audit. The search code (`index/`,
`matcher.rs`, `fold.rs`) is byte-identical between HEAD and the audit build,
yet the two `seek-bench.exe` files differ in 284,511 bytes at the same size,
because fat LTO lays out code differently when other modules change.

Over seven alternating 1M runs, the audit build was about 5 % slower at
p50 (3.49 vs 3.31 ms) and about 8 % at p95 (12.9 vs 12.0 ms). Measured
inside the engine on a real index, the two builds were equal (`report`
11.36 vs 11.23 ms). Conclusion: code-layout noise, not a regression. Both
stay under the 20 ms target.

### Bimodal latency

Each Seek process settles into one of two modes for its whole life:

* **fast:** hotkey about 6.5 ms, keystroke about 16 ms;
* **slow:** hotkey about 10 ms, keystroke about 26.5 ms.

Both builds landed in both modes across runs, so the mode does not come from
the build. Engine time per query was the same in both modes, so the extra
time is spent in message delivery and painting. The likely cause is
processor power management or scheduling (not verified). It explains most
of the spread between earlier benchmark sessions. Both modes are far inside
the targets.

## 7. Performance against the audit targets

The audit build was run on a portable synthetic tree of 121,207 entries, in
4 processes; details are in
[BENCHMARKS.md](BENCHMARKS.md#release-audit-19-december-2026).

| Target | Measured | Status |
|---|---|---|
| Fresh idle private working set < 5 MB | 3.75–3.95 MB | met |
| Launcher open < 10 MB (private working set) | 7.18–7.27 MB | met |
| Private bytes (reported separately) | idle 5.0–5.2 MB; launcher 10.4–10.5 MB | — |
| Total working set (includes shared DLL pages) | idle 34.6–34.8 MB; launcher 51.3–51.4 MB | — |
| Idle CPU ≈ 0 | no CPU ticks in 15 s idle windows; under churn 8–23 µs per event (F10) | met |
| Activation p95 < 50 ms | 10.5 ms (HEAD 13.2 ms; see the note on modes) | met |
| Keystroke p95 < 50 ms | 27.4 ms (HEAD 28.0 ms) | met |
| 1M-entry search p95 < 20 ms | synthetic 11.7–13.6 ms; the real 1.03M drive was not re-run (17.7 ms in the previous session) | met |
| `seek.exe` < 2 MB | 1,546,240 bytes | met |

Note that private bytes with the launcher open are just above 10 MB. Only
the private working set is under 10 MB.

## 8. Other areas

* **Windows integration:**
  * single instance and `--quit` were used throughout;
  * resume and device arrival now re-check roots (F9);
  * sleep/resume itself, Explorer restart and session end were not
    exercised: they need a sleep cycle or a sign-out.
* **Accessibility:** no change and no new verification. A Narrator pass,
  high contrast and IME are still open (STATUS).
* **Visual:** launcher captures with `PrintWindow` before and after the
  fixes show the same design, except that folder icons are now correct
  (F12). No styling was changed.
* **Settings integrity:** the parser and atomic save were reviewed and not
  changed. All live tests used isolated portable settings; the real user
  configuration was never touched.
* **Installer:**
  * `installer/seek.iss` was compiled with Inno Setup 6 to a scratch folder
    (2,807,407 bytes). It was not run, because installing changes the Start
    menu and the uninstall list.
  * The script installs per user, needs no administrator rights, asks
    before deleting data on uninstall, removes the `Run` value only when it
    points at this install, and stops Seek with `--quit`.
* **Testing:** 135 tests (119 → 135), passing in debug and release. Added:
  * randomized parser and highlight tests;
  * the model-based index test;
  * crafted-file loader fuzzing;
  * watcher fallback and truncation tests;
  * engine tests for exclusions, early exit, placeholders and reconnect;
  * app tests for icons and *Run as administrator*.

  There is still no UI automation and no coverage-guided fuzzer. The
  randomized tests are deterministic, so CI stays reproducible.

## 9. Scores

These are judgement calls. "Before" is `27e34fd` as found by this audit,
with the defects above counted against it. "After" is the audit build.
Unverified items count against both.

| Dimension | Before | After | Basis |
|---|---:|---:|---|
| Security | 76 | 86 | F2, F4, F5, F6 fixed; unsigned binaries and tag-pinned actions remain |
| Performance | 86 | 90 | F10; all targets met; cold start still unmeasured |
| Search correctness | 74 | 90 | F1 crash; random parser tests; model-based index test |
| Reliability | 64 | 82 | F3, F7, F8, F9, F13; eject (H1) and real-device paths unverified |
| Accessibility | 65 | 65 | unchanged; no screen-reader pass |
| Visual quality | 84 | 86 | F12; no styling changes |
| Code quality | 86 | 88 | fixes are local, no new dependencies, clippy `-D warnings` clean |
| Testing | 72 | 85 | +16 tests including three randomized suites; no UI automation |
| Release readiness | 55 | 63 | docs and CI fixed; CI never run; unsigned |
| **Overall** | **73** | **82** | |

## 10. Release gates

### Public 0.1 preview: CONDITIONAL GO

No known P0 or P1 defect. The final readiness pass (after the audit) closed
these former gates on one machine:

* interactive installer, upgrade over a running older build, and uninstaller
  with each answer to the data question (isolated profile; the real data
  folder was set aside and restored byte for byte);
* keyboard navigation, accessible names (MSAA) and Narrator events;
* 125, 150 and 175 % scaling changed live, with 100 % restored afterwards.

Before publishing:

1. **CI green on both toolchains.** This needs the code pushed to GitHub,
   which was not done without permission. MSVC was only type-checked and
   linted locally (never linked or run).
2. **Recommended:** listen to Narrator read the launcher and settings; check
   two monitors with different scaling; plug in a real FAT32 or exFAT USB
   drive once (live updates, reconnect, eject; H1).
3. **Ship unsigned only with a clear note and `SHA256SUMS.txt`.**

### Stable 1.0: NO-GO

1.0 needs everything above, and also:

* signed binaries;
* a CI history on the release branch;
* eject handling verified on a real drive (implemented and tested with
  simulated notifications, H1);
* a cold-start measurement after a reboot;
* an upgrade test from a released previous version (tested from a test build);
* actions pinned by commit SHA and a pinned Inno Setup version;
* a multi-day soak test on a real profile;
* screen-reader and high-contrast verification.

## 11. Not done, and why

* **Hosted CI, pushing, publishing, signing:** not authorized.
* **Reboot (cold start), sleep/resume, installing the setup, a real USB
  drive, OneDrive hydration, a FAT VHD (needs administrator rights), and
  re-running the 1.03M-entry real-drive benchmark:** each needs permission,
  hardware or a disruptive step.
* **`cargo audit` and `cargo fuzz`:** they would install software.
