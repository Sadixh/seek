# Benchmarks

All numbers on this page were measured on one machine, in the session that
produced Seek 0.1.0. They are not averages of many machines, and they will
differ on yours. Every measurement can be reproduced with the commands below.

## Test machine

| | |
|---|---|
| CPU | Intel Core i5-9300H (4 cores / 8 threads, 2.4–4.1 GHz), laptop |
| RAM | 16 GB |
| Storage | `C:` SSD (user profile), `D:` HDD (detected as having seek penalty) |
| OS | Windows 11 (build 26300), one 1920×1080 display at 100 % |
| Build | `cargo build --release` (Rust 1.100.1, `x86_64-pc-windows-gnu`, fat LTO) |

Other applications were running, as on a normal desktop. No CPU pinning or power-plan changes were made, so results
carry ordinary desktop noise: repeated runs of the same query set varied by
up to ±2 ms at p95.

## Summary against the targets

The table reports the redesigned build (the one in this repository), as measured on 19 December 2026; the sections *In-app latency* to *Effect of the typo prefilter* keep the original 0.1.0 session's figures, and [the comparison below](#old-versus-new-the-redesign-against-010) sets the two builds side by side.

| Target | Result | Status |
|---|---|---|
| Idle private working set < 15 MB | 3.9 MB fresh, 7.7 MB after using the launcher | met |
| Launcher visible < 25 MB | 7.8 MB private working set with results and icons shown (range 7.65–8.23 MB) | met |
| Idle CPU ≈ 0 | 0.00–0.06 % of one core (file events in the watched profile) | met |
| Zero idle network | no TCP or UDP endpoints; no network code | met |
| Warm activation < 50 ms p95 | hotkey → launcher painted: p50 11.5, p95 13.5 ms (n = 100, quiet machine); p50 17.8, p95 22.0 ms (n = 300, about 10 % background load) | met |
| Cold start < 150 ms | process start → UI ready: p50 22.6, p95 24.8 ms warm (n = 50); 181 ms on the very first run after building | see note |
| Query < 20 ms p95 | 1.03M real entries: p95 17.67 ms, p99 19.12 ms; 1M synthetic: p95 12.02 ms in steady state | met |
| Keystroke → result < 50 ms p95 | p50 7.9, p95 19.4, p99 21.6 ms (n = 244, quiet machine); p50 11.3, p95 28.1, p99 33.1 ms (n = 732, about 10 % load); 431K entries, painted | met |
| Executable < 10 MB | 1.53 MB (1.50 MB before the visual redesign) | met |

*Cold start note.* A true cold start (after a reboot, nothing in the file
cache) was not measured: rebooting the test machine was out of scope. The
first launch after a fresh build took 181 ms, which includes loading the new
executable from disk; later launches took 24–31 ms. Treat cold start as
**not verified** against the 150 ms target.

## In-app latency

Measured inside `seek.exe` with `SEEK_TRACE=1`, which writes timings to
`seek.log`. Input was injected with `keybd_event` / `SendKeys`; times run
from the message arriving at Seek to the end of the paint that shows the
result (`RedrawWindow(RDW_UPDATENOW)` returned).

| Interval | n | min | p50 | p95 | max |
|---|---:|---:|---:|---:|---:|
| Startup → ready (index loads in background) | 6 | 24.3 | 28.3 | 31.1 | 31.1 ms |
| Hotkey (Alt+Space) → launcher painted | 16 | 8.8 | 10.0 | 15.5 | 29.9 ms |
| Keystroke → results painted (431K entries) | 41 | 3.6 | 8.0 | 17.5 | 24.3 ms |

Keystrokes were typed 120 ms apart (`report`, `notepad`, `budget`,
`screensht`, `settings`), so most keystrokes start a new query while icons
for the previous results are still loading.

## Memory and CPU

Measured with the `\Process(seek)\Working Set - Private` and `Private Bytes`
performance counters, sampled every 5 s for 60 s, and the process's total
processor time over the same window.

| State | Private working set | Private bytes | CPU |
|---|---:|---:|---:|
| Idle, 20 s after start (index of 431K entries mapped) | 4.05–4.14 MB | 5.5 MB | 47 ms in 74 s (0.063 %) |
| Launcher open with results and icons | 7.75 MB | 11.0 MB | — |
| Idle after a UI session | 7.58–7.63 MB | 10.9 MB | 31 ms in 73 s (0.043 %) |

The total working set (63–87 MB) is mostly the memory-mapped index file and
shared system DLLs. Mapped index pages are shared, file-backed memory that
Windows can drop at any time; they are not private memory.

The idle CPU is not polling: it is the watcher handling real file changes
in the indexed profile (browser caches, app logs).

## Index build and query speed

`seek-bench` (in `crates/seek-core/src/bin`) uses the app's own scanner,
index writer, loader and search code. For each query it runs one warm-up and
then *n* timed iterations with 8 search threads, and reports p50/p95/p99/max.
The query set mixes prefixes, multi-word, filters, Unicode folding (`sekil`,
`отчет`) and typos (`reprot`, `screensht`), plus a query with no matches
(`zzzzqx`), which forces the typo pass over the whole index.

```powershell
cargo build --release -p seek-core --bin seek-bench
.\target\release\seek-bench.exe synth 1000000 --iters 50
.\target\release\seek-bench.exe scan "$env:USERPROFILE" --iters 30
```

| Data set | Entries | Index file | Open + validate | p50 | p95 | p99 | max |
|---|---:|---:|---:|---:|---:|---:|---:|
| Synthetic | 10,000 | 0.7 MiB | 5.15 ms | 0.14 | 0.47 | 0.48 | 0.54 ms |
| Synthetic | 100,000 | 6.6 MiB | 10.85 ms | 0.53 | 4.82 | 5.13 | 6.01 ms |
| Synthetic | 1,000,000 | 66.3 MiB | 62.61 ms | 3.21 | 11.51 | 12.07 | 14.79 ms |
| Real: user profile (SSD) | 431,069 | 36.4 MiB | 32.79 ms | 3.07 | 7.59 | 8.15 | 8.73 ms |
| Real: whole `D:` drive (HDD) | 1,008,412 | 76.1 MiB | 64.79 ms | 5.32 | 16.49 | 18.21 | 23.68 ms |

Percentiles are over all queries and iterations of each run. The slowest
individual queries on the 1M real set are single letters (`r`, about 14 ms,
every name is a candidate) and typo searches with common letters
(`reprot`, `screensht`, 17–19 ms).

### Scanning

| Data set | Scanner threads | Time | Rate | Notes |
|---|---:|---:|---:|---|
| User profile, SSD, warm cache | 4 | 3.52 s | 122,468 entries/s | 0 access-denied folders |
| `D:` HDD, warm cache | 2 | 13.37 s | 75,431 entries/s | 3 access-denied folders, skipped |
| `D:` HDD, cold cache | 2 | 927.9 s | 1,086 entries/s | the disk was also busy with compilation |

Scans run below normal thread priority; searching works from the previous
index while a scan runs. The cold HDD figure is the honest worst case seen:
a first full index of a busy mechanical drive can take many minutes.

### Effect of the typo prefilter

The typo pass (see [ARCHITECTURE.md](ARCHITECTURE.md#44-searching)) used to
run the approximate matcher over every name. Adding the exact byte-class
prefilter and a branch-free matcher changed the same query sets as follows:

| Data set | Before p50 / p95 | After p50 / p95 |
|---|---:|---:|
| Synthetic 1M | 3.49 / 18.81 ms | 3.21 / 11.51 ms |
| User profile, 431K | 12.28 / 15.29 ms | 3.07 / 7.59 ms |
| `D:` drive, 1M | 20.36 / 23.95 ms | 5.32 / 16.49 ms |

## Old versus new: the redesign against 0.1.0

The redesign (new logo and icons, one palette for every surface, the
restyled settings window, example searches, friendly paths, themed menus)
changed UI code, artwork and strings. The index, scanner, search and ranking
code did not change (`git diff 9d628b8 -- crates/seek-core/src/index` is
empty), so the search results further down describe the same code in both
builds. The comparison below was made on 19 December 2026 on the machine
described above, with both builds compiled the same way (`cargo build
--release`, same toolchain) and run **back to back, alternating order**
(old/new, new/old, ...) so that drift in machine load cancels out.

How it was done: `scripts/bench-compare.ps1` starts each build from its own
portable folder, each with its own index of the same files (431,595
entries), one build at a time. It injects Alt+Space and keystrokes with
`SendInput` and reads the same `SEEK_TRACE=1` timings as before. Besides the
in-app timings it records two measurements from outside the process:
start of process until the first log line, and Alt+Space until a window of
the process is visible. Percentiles use nearest rank; with fewer than 100
samples p99 is the maximum or close to it and should not be read as a
tail estimate.

The machine was not completely quiet: the desktop app that hosts this
session used about 7 % of total CPU, so total CPU was 4–12 % during the
runs. A second, shorter run of the final build was made when it was about
4 %.

### Startup, activation and typing

Main run: 12 alternating rounds per build.

| Measurement | n | 0.1.0 p50 / p95 / p99 | Redesign p50 / p95 / p99 |
|---|---:|---|---|
| Startup → ready (in-app) | 50 | 22.9 / 24.9 / 46.9 ms | 22.6 / 24.8 / 28.6 ms |
| Process start → ready (external) | 50 | 47.6 / 64.6 / 152.0 ms | 47.5 / 63.7 / 79.7 ms |
| Hotkey → launcher painted (in-app) | 300 | 17.7 / 21.5 / 49.0 ms | 17.8 / 22.0 / 34.6 ms |
| Hotkey → window visible (external) | 300 | 5.1 / 6.4 / 7.6 ms | 5.1 / 7.0 / 8.4 ms |
| Keystroke → results painted | 732 | 13.9 / 29.8 / 38.5 ms | 11.3 / 28.1 / 33.1 ms |

Confirmation run of the final build (including the footer change described
below), 4 alternating rounds, machine at about 4 % CPU:

| Measurement | n | 0.1.0 p50 / p95 / p99 | Redesign p50 / p95 / p99 |
|---|---:|---|---|
| Startup → ready (in-app) | 20 | 20.7 / 23.1 / 24.4 ms | 20.4 / 24.5 / 69.8 ms |
| Hotkey → launcher painted (in-app) | 100 | 11.2 / 13.7 / 31.0 ms | 11.5 / 13.5 / 22.4 ms |
| Hotkey → window visible (external) | 100 | 3.8 / 5.1 / 5.9 ms | 3.7 / 5.0 / 5.3 ms |
| Keystroke → results painted | 244 | 9.4 / 22.0 / 24.7 ms | 7.9 / 19.4 / 21.6 ms |

No Alt+Space press was missed by either build in either run (0 of 400 each).

Reading the results:

* **Hotkey activation: no regression found.** The earlier comparison had
  only five samples. With 300 and 100 samples per build, p50 and p95 are
  equal within 0.5 ms. Per-round medians differ by up to 1.8 ms in either
  direction (the redesign is faster in 6 rounds and slower in 6). Absolute
  values follow machine load: 17.7 ms at about 10 % load, 11.2 ms when
  quieter; 10.0 ms was measured in the original session.
* **Typing is faster**, by about 2.6 ms at p50 in the main run and 1.5 ms in
  the confirmation run, in each of the 12 rounds. p95 is 1.7 ms (main) and 2.6 ms
  (confirmation) lower, p99 5.4 and 3.1 ms lower.
* **Startup** is equal at p50 and p95. The single 69.8 ms in-app value in
  the confirmation run is one slow launch among 20; the main run (n = 50)
  has none.
* "Window visible" is earlier than "painted" because it ends when the
  window becomes visible, not when it has finished painting. It does not
  depend on the in-app trace points, and it shows the same picture: the
  two builds are equal.

### Memory and CPU

Private working set (`\Process V2(seek*)\Working Set - Private`) and
private bytes, sampled every 5 s over 40 s windows, plus the process's CPU
time over each window. Three repetitions per build in the main run, two
more in a repeat.

| State | 0.1.0 | Redesign |
|---|---:|---:|
| Idle, 17 s after start, private working set | 3.8–4.0 MB | 3.9–4.1 MB |
| Launcher open with results and icons, private working set | 7.64–7.80 (main), 7.57–7.82 (repeat) MB | 7.75–8.23 (main), 7.65–7.84 (repeat) MB |
| Idle after a UI session, private working set | 7.55–7.80 (main), 7.47–7.83 (repeat) MB | 7.66–8.23 (main), 7.57–7.84 (repeat) MB |
| Private bytes, launcher open | 10.8–11.1 MB | 10.9–11.6 MB |
| Idle CPU (40 s windows) | 0.00–0.10 % | 0.00–0.03 % |

The redesign uses on average 0.05–0.25 MB more once the launcher has been
used; the ranges overlap and both are far below the 15 MB target.

One window of the main run is not in the ranges above: in the third
repetition of the redesigned build, the first idle window shows a spike to
26 MB and 70 % of a core averaged over the 40 s. Both builds rescan the
profile at startup (`rescan_on_startup`), and a scan that finished late is
the likely cause: memory returned to 4.3 MB in the next sample. It did not
recur in the two repeat repetitions. It is kept here rather than dropped;
[the audit](#release-audit-19-december-2026) found three mechanisms that
can produce such a window (the startup rescan's transient tables, watcher
CPU under file churn in hidden folders, and this script summing every
`seek*` process), fixed the last two, and could not reproduce the exact
spike.

### Search over one million entries

`seek-bench`, same command for both builds, 100 iterations per query (50 for
the `D:` drive) over the 20-query set, 8 search threads. Values are the
median over runs of the "all queries" row, with the range of runs in
brackets.

| Data set | Runs | Build | p50 | p95 | p99 |
|---|---:|---|---:|---:|---:|
| Synthetic, 1,000,000 | 4 | 0.1.0 | 3.37 (3.33–4.94) | 12.16 (12.02–17.71) | 13.35 (12.48–19.55) ms |
| | | Redesign | 3.34 (3.33–4.77) | 13.40 (11.96–17.32) | 15.13 (12.46–18.05) ms |
| Real: user profile, 431,595 | 3 | 0.1.0 | 3.18 (3.11–3.18) | 7.75 (7.71–7.91) | 8.31 (8.22–8.44) ms |
| | | Redesign | 3.18 (3.16–3.22) | 7.85 (7.76–7.87) | 8.26 (8.26–8.37) ms |
| Real: whole `D:` drive, 1,027,670 | 2 | 0.1.0 | 5.32 (5.30–5.34) | 16.86 (16.73–16.99) | 18.07 (17.93–18.20) ms |
| | | Redesign | 5.46 (5.41–5.50) | 17.67 (17.66–17.67) | 19.12 (18.85–19.39) ms |

* The first run of each build on the synthetic set is slower (4.8–4.9 ms at
  p50) because of cold caches; the three later runs are identical between
  builds (median p50 3.36 / 3.33 ms, p95 12.03 / 12.02 ms, p99 12.52 /
  12.56 ms).
* On the `D:` drive the redesigned build was 0.8 ms slower at p95 in both
  runs. The search source is identical and the profile data set
  shows no such gap, so this is measurement and code-layout noise rather
  than a regression, but it was consistent and is reported.
* Open and validate: 61–100 ms for 1M entries (66.3 MiB index) in both
  builds; scan of the profile 3.4–3.5 s in both.
* The first `D:` scan of the session (0.1.0 build) took 903 s because the
  drive's metadata was not cached; the next scans took 13 s for both builds.
  That figure is the cold-cache worst case, not a comparison.

### Binary size

| | 0.1.0 | Redesign |
|---|---:|---:|
| `seek.exe` | 1,502,208 bytes | 1,527,808 bytes (+1.7 %) |

Code +57,856 bytes (the settings window's own drawing, symbols, friendly
paths, example searches), resources −37,888 bytes (one icon instead of
three).

## Package sizes

| Artifact | 0.1.0 | Redesigned |
|---|---:|---:|
| `seek.exe` | 1,502,208 bytes | 1,527,808 bytes |
| `Seek-0.1.0-setup-x64.exe` (Inno Setup, LZMA2) | 2,712,037 bytes | 2,801,810 bytes |
| `Seek-0.1.0-portable-x64.zip` | 721,387 bytes | 764,257 bytes |

Sizes are from the build packaged in this session; rebuilding changes them
slightly. `SHA256SUMS.txt` in `dist/` lists the hashes of the packaged files.

## Release audit, 19 December 2026

Measured during the independent audit ([AUDIT_REPORT.md](AUDIT_REPORT.md)).
**HEAD** is commit `6ad7626`, built in its own worktree; **audit** is the
working tree with the audit fixes. Both were release builds with the same
toolchain, run alternately from one portable folder (`seek.portable`) on a
synthetic tree of 121,207 entries, so no real user data or configuration
was touched. Input was posted to Seek's own windows (`WM_HOTKEY`, `WM_CHAR`)
instead of being typed globally, so these figures are not directly
comparable with the 431K-entry profile figures above.

### Memory, CPU, latency (4 processes per build, alternating order)

| Measure | HEAD | Audit |
|---|---:|---:|
| Idle, 17–27 s after start: private working set | 3.70–4.01 MB (p50 3.86) | 3.75–3.95 MB (p50 3.75) |
| Idle: private bytes | 4.96–5.27 MB | 5.01–5.21 MB |
| Idle: total working set (includes shared DLL pages) | 34.6–34.9 MB | 34.6–34.8 MB |
| Launcher open with results: private working set | 7.18–7.21 MB | 7.18–7.27 MB |
| Launcher open: private bytes | 10.41–10.43 MB | 10.40–10.48 MB |
| Launcher open: total working set | 51.3 MB | 51.3–51.4 MB |
| Idle CPU (15 s windows, 15.6 ms timer resolution) | 0 ticks | 0 ticks |
| Startup → ready | 21.2–35.1 ms | 22.3–36.4 ms |
| Hotkey → launcher painted (n = 48) | p50 9.9, p95 13.2 ms | p50 6.5, p95 10.5 ms |
| Keystroke → results painted (n ≈ 330) | p50 26.7, p95 28.0 ms | p50 16.4, p95 27.4 ms |

The latency rows are **not** a speed-up. Each process settles into one of
two modes for its whole life: a fast one (hotkey about 6.5 ms, keystroke
about 16 ms) and a slow one (about 10 ms and 26.5 ms); startup is bimodal
too (about 22 or 35 ms). Across five runs both builds landed in both modes:
in the first three runs HEAD was fast and the audit build slow, in the
last run mostly the reverse. Per-query engine time stayed the same in both modes
(about 11.5 ms for `report`), so the extra 10 ms is spent after the query
in message delivery and painting. The cause is outside Seek's code
(probably processor power management or scheduling; not verified). Both
modes are far inside the 50 ms targets. This bimodality also explains the
spread between earlier benchmark sessions.

### Engine time per query on the same index

Inside the engine (`search_now`), 40 repetitions per query, 121K entries:
`report` p50 11.36 ms (audit) vs 11.23 ms (HEAD); `folder` 10.00 vs 9.89 ms;
`holiday` 1.08 vs 1.08 ms. Equal within noise.

### Search over one million entries (`seek-bench synth 1000000`)

Seven alternating runs per build, "all queries" row, 50 iterations:

| Build | p50 | p95 |
|---|---:|---:|
| HEAD | 3.31 (3.25–3.37) ms | 11.97 (11.53–15.56) ms |
| Audit | 3.49 (3.30–3.82) ms | 12.93 (11.72–13.64) ms |

The search code (`index/`, `matcher.rs`, `fold.rs`) is byte-for-byte
unchanged, yet the two `seek-bench.exe` files differ in 284,511 bytes at the
same size: fat LTO laid the code out differently because other modules
changed. The audit build is about 5 % slower at p50 in this benchmark and
equal in the engine measurement above. This is the same effect as the
16.9 vs 17.7 ms gap on the `D:` drive above, and both builds stay under the
20 ms target.

### Watcher cost under file churn

A script created and deleted files in a loop (3 runs × 10,000 cycles per
case) inside the synthetic tree while the portable instance ran; CPU time
of the Seek process per cycle, medians:

| Folder the churn happens in | Before | After |
|---|---:|---:|
| Excluded folder (`node_modules`) | 145 µs | 9.4 µs |
| Hidden, not indexed (like `AppData` caches) | 361 µs | 7.8 µs |
| Indexed folder | 147 µs | 23.4 µs |

"Before" is HEAD's watcher; "After" adds the 25 ms re-arm delay (bursts
arrive as one batch) and the 30 s memory of declined hidden folders.

### Index and binary

* First index of the 120,000-file synthetic tree: 135 ms; restart with an
  unchanged tree: background rescan 180–193 ms, nothing written, private
  bytes peak 19.5 MB during the rescan, back to 5.2 MB within about 3 s.
* `seek.exe`: 1,527,808 bytes (HEAD) → 1,546,240 bytes (audit, +18 KB),
  under the 2 MB target.
