<p align="center"><img src="assets/seek-256.png" width="96" alt="Seek logo"></p>

<h1 align="center">Seek</h1>
<p align="center"><b>Find anything. Instantly.</b></p>

Seek is a fast, lightweight search app for Windows 10 and 11. Press a
shortcut, type a few letters, and open the app, file, folder or setting you
were looking for. It can also sit on your desktop as a small search bar.

- **Native and small.** One 1.5 MB executable written in Rust on the Win32
  API. No Electron, no browser engine, no background services.
- **Private.** Works fully offline. No account, no telemetry, no ads. Your
  file names, searches and history never leave your PC. Web results open in
  your browser only when you pick them.
- **Fast.** Queries take 3 ms (p50) and 7.6 ms (p95) on a real 431,000-file
  profile, and stay under 17 ms at p95 on a 1,000,000-file drive. The launcher
  is on screen 10 ms after the shortcut. Measured on a mid-range laptop; see
  [docs/BENCHMARKS.md](docs/BENCHMARKS.md) for the method.

## Features

| | |
|---|---|
| **Launcher** | Opens with <kbd>Alt</kbd>+<kbd>Space</kbd> (configurable) on the monitor with your mouse pointer. Type, use the arrow keys, press <kbd>Enter</kbd>. <kbd>Esc</kbd> closes it and returns focus to where you were. |
| **Desktop widget** | An optional search bar on the desktop: drag it anywhere, lock it, set its size and opacity, keep it on top, or collapse it to a button. It never takes focus until you click it, stays visible after *Show desktop* and hides behind full-screen apps. Use it instead of the launcher or together with it. |
| **Apps** | Everything in the Start menu: classic desktop apps, Microsoft Store apps and shortcuts, with their real icons. Initials work: `vsc` finds *Visual Studio Code*. |
| **Files and folders** | Your user folder by default (add or exclude any folder). Prefix, word-start and typo-tolerant matching, Unicode aware (`sekil` finds *Şəkil*, `отчет` finds *Отчёт*). The index updates live as files change. |
| **Windows settings** | Jump straight to Display, Bluetooth, Wi-Fi, Default apps and about 70 other pages. |
| **Calculator and conversions** | `2^10 / 4`, `sqrt(2)`, `15% of 80`, `10 km to mi`, `72 f to c`, `1.5 GB in MB`. <kbd>Enter</kbd> copies the result. |
| **Web search** | `google: rust lifetimes`, `ddg: …`, `wiki: …`, `web: …`, or pick *Search the web* at the end of the list. Google, Bing, DuckDuckGo, Brave Search, Wikipedia or your own engine. Nothing is sent anywhere until you choose a web result. |
| **History and pins** | Seek learns what you open for a given search (stored only on this PC) and you can pin favourites to the top. Both can be cleared or turned off. |
| **Search inside files** | Optional, off by default: `content:invoice ext:txt` reads matching text files on demand, within size and time limits. Nothing from inside your files is stored. |

### Search syntax

| Type | To find |
|---|---|
| `report 2024` | names containing both words, in any order |
| `"annual report"` | the exact phrase |
| `ext:pdf invoice` or `*.pdf` | by extension (`ext:jpg,png` for several) |
| `type:image beach` | by kind: `folder`, `file`, `app`, `image`, `video`, `audio`, `document`, `archive`, `code`, `exe`, `setting` |
| `in:"C:\Projects" readme` | inside a folder |
| `path:work notes` | with a word anywhere in the path |
| `size:>100MB`, `size:1MB..5MB`, `size:large` | by size |
| `date:today`, `date:7d`, `date:2024-05`, `date:>2024-01-01` | by date modified |
| `-draft report` | excluding a word |
| `content:budget` | inside text files (when enabled) |
| `= 2*(3+4)` | calculator only |
| `C:\Users\` | browse a folder by typing its path |

### Keyboard

| Keys | Action |
|---|---|
| <kbd>Enter</kbd> | open |
| <kbd>Ctrl</kbd>+<kbd>Enter</kbd> | open the containing folder |
| <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>Enter</kbd> | run as administrator (Windows asks first) |
| <kbd>Alt</kbd>+<kbd>Enter</kbd> | properties |
| <kbd>Tab</kbd> | more actions for the selected result |
| <kbd>Ctrl</kbd>+<kbd>C</kbd> / <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>C</kbd> | copy path / copy name |
| <kbd>Ctrl</kbd>+<kbd>P</kbd> | pin or unpin |
| <kbd>Ctrl</kbd>+<kbd>Delete</kbd> | remove from history |
| <kbd>Ctrl</kbd>+<kbd>F</kbd> | search inside the selected folder |
| <kbd>Alt</kbd>+<kbd>1</kbd>…<kbd>9</kbd> | open result 1–9 |
| <kbd>Esc</kbd> | back / close |

## Status: public preview

Seek 0.1 is a preview. It passes its automated tests and has been tried by
hand on one Windows 11 machine with one monitor, but some things have **not**
been verified yet:

- The executables are **not code-signed**; SmartScreen may warn.
- Ejecting a real USB drive while Seek indexes it is tested only with
  simulated notifications.
- Two monitors with different display scaling, and high-contrast mode, have
  not been tried.
- Narrator's accessible names and events are verified; what it says aloud
  has not been listened to.
- The MSVC build is type-checked locally; it is linked and run only in CI.

The full list is in [docs/STATUS.md](docs/STATUS.md). Please report problems
in the issue tracker.

## Install

Download the files from the [Releases page](https://github.com/Sadixh/seek/releases).

- **Installer:** run `Seek-<version>-setup-x64.exe`. It installs for your
  account only (no administrator rights) and can start Seek when you sign in.
- **Portable:** unzip `Seek-<version>-portable-x64.zip` anywhere and run
  `seek.exe`. Settings and the index are kept in a `data` folder next to it.

Release files are listed with SHA-256 checksums in `SHA256SUMS.txt`.
Seek's executables are **not code-signed** yet, so Windows SmartScreen may
warn the first time you run them; check the checksum if in doubt.

Requires 64-bit Windows 10 (version 1809 or later) or Windows 11.

## Privacy

Seek has no network code paths of its own. It reads only folders you choose,
with your own permissions, and never reads system credential stores or
browser data. See [SECURITY.md](SECURITY.md) and
[docs/THREAT_MODEL.md](docs/THREAT_MODEL.md).

## Documentation

- [User guide](docs/USER_GUIDE.md) · [Troubleshooting](docs/TROUBLESHOOTING.md)
- [Architecture](docs/ARCHITECTURE.md) · [Benchmarks](docs/BENCHMARKS.md) · [Building](docs/BUILDING.md) · [Releasing](docs/RELEASING.md)
- [Project status](docs/STATUS.md) · [Engineering report](docs/ENGINEERING_REPORT.md) · [Release audit](docs/AUDIT_REPORT.md) · [Changelog](CHANGELOG.md) · [Contributing](CONTRIBUTING.md)

## License

Licensed under either of [Apache License 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT) at your option. Third-party notices are in
[THIRD-PARTY-NOTICES.txt](THIRD-PARTY-NOTICES.txt).
