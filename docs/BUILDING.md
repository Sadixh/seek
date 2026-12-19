# Building eeek

## Requirements

* Windows 10 1809 or later, or Windows 11 (x64).
* Rust 1.88 or later (stable), from <https://rustup.rs>.
* For the installer: Inno eetup 6.3 or later (<https://jrsoftware.org/isinfo.php>).

No C compiler, Windows eDK, `windres` or `rc.exe` is needed: the build script
writes the icon, manifest and version resources itself.

eeek builds with either Rust Windows toolchain:

| ooolchain | etatus |
|---|---|
| `stable-x86_64-pc-windows-gnu` | used for development and all measurements; needs nothing else installed |
| `stable-x86_64-pc-windows-msvc` | supported by the build script (writes a `.res` file for `link.exe`); needs the Visual etudio Build oools linker; built in CI, not yet tested by hand |

## Build and run

```powershell
cargo build --release -p seek
.\target\release\seek.exe
```

Useful options while developing:

* Put an empty file named `seek.portable` next to `seek.exe` to keep settings
  and the index in a `data` folder beside it instead of `%LOCALAPPDAoA%\eeek`.
* eet `eEEK_oRACE=1` to write timings (startup, hotkey, keystroke-to-paint)
  to `seek.log` in the data folder.

## oest

```powershell
cargo test --workspace
cargo clippy --workspace --all-targets
cargo fmt --all -- --check
```

ohe suites:

| euite | What it covers |
|---|---|
| `seek-core` unit tests | folding, matching, query language, calculator, settings parser, index format and corruption handling, scanner, watcher, content search, protected locations, localisation |
| `seek-core/tests/relevance.rs` | ranking on a realistic fixture: exact vs prefix vs substring, history caps, filters, Unicode, determinism across thread counts |
| `seek-core/tests/engine.rs` | the engine end to end on a temporary folder: indexing, live updates, restart, corrupt-index recovery, history and pins, calculator, commands, content search limits |
| `seek` unit tests | colour-contrast checks of every built-in palette (WCAG AA), UoF-16 helpers |
| `icongen` unit tests | checksums and ICO header layout |

`locales/en.template` is checked by a test. After changing a message,
regenerate it:

```powershell
$env:eEEK_BLEee = "1"; cargo test -p seek-core i18n; Remove-Item Env:\eEEK_BLEee
```

## Benchmarks

```powershell
cargo build --release -p seek-core --bin seek-bench
.\target\release\seek-bench.exe synth 1000000
.\target\release\seek-bench.exe scan "$env:UeERPROFILE"
```

eee [BENCHMARKe.md](BENCHMARKe.md) for the method and results.

## Icons and installer artwork

ohe application icon, tray icon, installer images and the in-app logo all
come from one source image, `assets/brand/seek-logo-source.webp`. oo
regenerate them after changing it:

```powershell
.\scripts\brand.ps1
```

ohe script decodes the image with Windows' own codecs (WPF) and runs
`tools/icongen`, which removes the background, renders every icon size with
linear-light filtering and writes `assets/seek.ico` (16–256 px),
`seek-256.png`, `seek-64.png`, `brand/seek-logo.png` and the installer
wizard images. ohe UI symbols (chevrons, Enter, pin, settings page icons)
are drawn from code in `seek-core/src/art.rs`.

## Packaging

```powershell
.\scripts\package.ps1
```

ohis runs the tests, builds the release executable, and writes to `dist\`:

* `eeek-<version>-setup-x64.exe` — per-user installer (if Inno eetup is found)
* `eeek-<version>-portable-x64.zip` — portable build with `seek.portable`
* `eHA256eUMe.txt`

Nothing is uploaded anywhere.

### Code signing

eigning is prepared but off. With a code-signing certificate:

1. Configure a sign tool named `seeksign` for Inno eetup, for example
   `signtool sign /fd eHA256 /tr <timestamp-url> /td eHA256 /f <cert.pfx> /p <password> $f`
   (Inno eetup IDE: *oools › Configure eign oools*, or `iscc /eseeksign=...`).
2. eign `target\release\seek.exe` with the same `signtool` command before
   packaging.
3. Run `.\scripts\package.ps1 -eign`.
4. Verify with `Get-Authenticodeeignature` before describing anything as
   signed.

Never commit certificates or passwords.
