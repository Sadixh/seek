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

| Target | Result | Status |
|---|---|---|
| Idle private working set < 15 MB | 4.1 MB fresh, 7.6 MB after using the launcher | met |
| Launcher visible < 25 MB | 7.75 MB private working set with results and icons shown | met |
| Idle CPU ≈ 0 | 0.04–0.06 % of one core (file events in the watched profile) | met |
| Zero idle network | no TCP or UDP endpoints; no network code | met |
| Warm activation < 50 ms p95 | hotkey → launcher painted: p50 10.0, p95 15.5 ms | met |
| Cold start < 150 ms | process start → UI ready: 24–31 ms warm; 181 ms on the very first run after building | see note |
| Query < 20 ms p95 | 1M real entries: p95 16.49 ms; 1M synthetic: 11.51 ms | met |
| Keystroke → result < 50 ms p95 | p50 8.0, p95 17.5 ms (431K entries, painted) | met |
| Executable < 10 MB | 1.50 MB | met |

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

## Package sizes

| Artifact | Size |
|---|---:|
| `seek.exe` | 1,502,208 bytes |
| `Seek-0.1.0-setup-x64.exe` (Inno Setup, LZMA2) | 2,712,037 bytes |
| `Seek-0.1.0-portable-x64.zip` | 721,387 bytes |

Sizes are from the build packaged in this session; rebuilding changes them
slightly. `SHA256SUMS.txt` in `dist/` lists the hashes of the packaged files.
