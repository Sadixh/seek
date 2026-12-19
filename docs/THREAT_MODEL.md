# Seek threat model

Seek runs as the signed-in user, reads the names of files the user can
already list, and launches what the user picks. This document lists what it
protects, who might attack it, how, and what stops them. Open risks are at
the end.

## Assets

| Asset | Where | Why it matters |
|---|---|---|
| File names and paths | index (`index.*.seek`) | reveal projects, people, health or legal matters |
| Search history and pins | `usage.tsv`, `pins.tsv` | reveal what the user looks for |
| File contents | read on demand only by opt-in content search | most sensitive; never stored |
| Credentials | browser stores, Windows credential stores, keys | must never be touched |
| The user's session | `seek.exe` runs with the user's rights | launching things is powerful |

## Trust boundaries

1. **Keyboard and mouse** of the signed-in user: trusted.
2. **Other processes of the same user**: can send window messages and read
   the user's files anyway. Seek does not try to defend against them beyond
   validating everything they can send it.
3. **File names on disk**: untrusted. Anyone who can write a file into an
   indexed folder (a download, an archive, a synced share) controls its name.
4. **Settings and index files**: untrusted input (they may be corrupt or
   edited), even though they live in the user's profile.
5. **Other users and the network**: no access to anything of Seek's. Seek
   opens no sockets and makes no network requests.

## Threats and mitigations

### Information disclosure

| Threat | Mitigation |
|---|---|
| Index exposes files the user cannot normally see | Scanning runs as the user through normal directory APIs; ACLs apply; access-denied folders are skipped and counted. No MFT/USN reading, no backup privilege, no volume handles. |
| Index or history leaves the machine | No network code. No telemetry, crash upload or update check. Data stays in `%LOCALAPPDATA%\Seek` (or the portable `data` folder). |
| Credential stores end up in the index | Built-in, non-configurable protected locations (`seek-core/src/protect.rs`): Windows credential and key stores, installed browsers' profiles, `.ssh`, `.gnupg`, `.aws`, `.azure`, `.kube`, `.docker`; plus credential files **by name anywhere** (`Login Data`, `Web Data`, `Cookies`, `Local State`, `key4.db`, `logins.json`, SSH private keys, `.git-credentials`, …), which covers browsers embedded in other apps. Applied to scanning, live updates, roots, typed-path browsing and history. |
| Content search reads sensitive files | Off by default. Only for files already in the index (so never protected ones), only listed text extensions, size limit per file (default 1 MiB), 256 MiB and 1.5 s per query, binary files skipped. Matches are shown; content is never stored. |
| Content search downloads cloud files | Files marked offline or recall-on-open/recall-on-data-access (OneDrive and other cloud placeholders) are skipped without being opened, so a search never starts a download. |
| Newly excluded folders stay visible | Results are filtered by the current roots, exclusions and hidden/system options until the rescan replaces the index; the delta is never written under a configuration it was not built for. |
| Queries sent to a search engine unintentionally | Web results are ordinary list rows; nothing is sent until the user picks one, which opens the default browser. Prefixes (`google:`, `wiki:`) only change which row is offered. |
| Results stay visible after permissions change | The startup rescan (default on) rebuilds the index as the user; entries that became unreadable disappear. Live updates stat new entries as the user. Between a permission change and the next scan, names already indexed remain searchable to the same user; see open risks. |
| Another user reads Seek's data | Data lives under the user's profile with default per-user ACLs. |
| Data remains after uninstall | The uninstaller offers to delete the data folder (it asks; silent uninstall keeps data). Settings › Privacy can clear history and the index at any time. |

### Tampering and code execution

| Threat | Mitigation |
|---|---|
| A crafted file name runs code when searched | Nothing runs on search. Launching needs an explicit Enter or click on a result, and opens it through the shell exactly like Explorer would. |
| A file name spoofs its type or location (RTL override, control characters) | Display text is sanitised: bidirectional overrides and control characters are replaced before drawing; the full path is shown under each name. |
| A folder's `desktop.ini` changes the icon shown for other folders | The shared folder icon is always taken from Seek's own plain data folder, never from the first folder that happened to be drawn. |
| Typed text runs a command | There is no shell or command runner. Built-in commands are a fixed list (settings, pause/resume, rebuild, clear history, widget, quit). Clearing history asks first. |
| Corrupt or malicious index file | Strict loader: magic, version, configuration hash, CRC-32C of header and payload, section bounds and alignment, UTF-8, offsets, parent order and child ranges are all checked before use, and the checks hold without the checksums (randomized test with crafted, correctly checksummed files; one such file used to panic the indexer). Failures rebuild the index. |
| Malicious `settings.ini` | Size-limited, line-based parser; unknown keys ignored, invalid values replaced by defaults; folder paths normalised and validated; nothing is expanded or executed. A custom web search template must be an `http(s)` URL with a host, exactly one `{query}`, no whitespace, quotes or angle brackets. |
| Another process sends commands to Seek | `WM_COPYDATA` is accepted only with Seek's tag, at most 64 bytes, and only the words `show`, `settings`, `toggle-widget`, `quit`, `background`. |
| Planted DLLs next to `seek.exe` | Seek links only to system DLLs; the installer puts it in a per-user folder that other users cannot write to. |
| Elevation abuse | Seek never asks for elevation. *Run as administrator* passes the user's choice to Windows, which shows the normal UAC prompt. |

### Denial of service

| Threat | Mitigation |
|---|---|
| Huge folders or millions of files | Background-priority scanning, cancellable queries, top-K results, bounded result lists; tested to 1M entries. |
| Event floods | Watcher coalesces bursts (25 ms) and batches events; kernel buffer overflow triggers one rescan, also during a scan; the watcher-to-indexer queue is bounded and never blocks the watcher (a full queue drops the batch and schedules one rescan); replay buffer capped at 500,000 events. |
| A crafted query crashes search | The query parser is tested with 20,000 random queries mixing filters, Unicode and edge values; a multi-byte `date:` value (`date:həftə`) used to kill the search thread and is fixed. |
| Huge or binary files in content search | Per-file and per-query byte and time budgets. |
| Long names, deep trees, path loops | Long-path support, links not followed by default, cycle detection when following is enabled. |

## Privileges

Seek needs no administrator rights to install or run. It registers one
per-user global hotkey, one tray icon, and, if the user chooses, one value
under `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`. It does not
install services, drivers, scheduled tasks, shell extensions or browser
add-ons, and it does not change policies or system settings.

## Open risks

* **Stale names after a permission change.** Names indexed before access was
  revoked stay searchable (to the same user) until the next scan. They are
  never opened by Seek; opening a result goes through Windows, which enforces
  the current permissions.
* **Same-user malware** can read Seek's index and history like any other file
  of the user. Encrypting them would not help against code running as the
  user, so they are stored in plain form.
* **Protected-location coverage** is a list. Credential stores with unusual
  names in unusual places are not recognised; users can add exclusions in
  Settings › Indexing.
* **Unsigned binaries.** Release artifacts are not code-signed until a
  certificate is available; users should check `SHA256SUMS.txt`.
* **Icons of shortcuts and folders** are read through the shell, like
  Explorer does. A `.lnk`, `.url` or `desktop.ini` that names an icon on a
  network path may make Windows contact that host when the result is drawn.
  Not tested; the behaviour is Explorer's, not Seek's own code.
* **Removable drives** that are indexed roots are released when Windows asks
  to remove the device (device-handle notification; the callback never vetoes
  a removal and waits at most two seconds for the watcher to close its
  handle). Tested with simulated notifications; a real USB eject is not yet
  tested. A program other than Seek holding files open on the drive can still
  make Windows refuse the eject.
* **Panics end only their thread.** A bug that panics in the search or
  indexer thread leaves the window running without that function until
  restart; `seek.log` records the thread and source location (not the
  message, which can contain query text).
* **Same-user window messages.** Any process of the user can post Seek the
  small set of `WM_COPYDATA` words above, or a fake device-arrival message,
  which only makes Seek re-check missing roots.
