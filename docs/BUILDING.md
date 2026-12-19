# Building Seek

## Requirements

* Windows 10 1809 or later, or Windows 11 (x64).
* Rust 1.88 or later (stable), from <https://rustup.rs>.
* For the installer: Inno Setup 6.3 or later (<https://jrsoftware.org/isinfo.php>).

No C compiler, Windows SDK, `windres` or `rc.exe` is needed: the build script
writes the icon, manifest and version resources itself.

Seek builds with either Rust Windows toolchain:

| Toolchain | Status |
|---|---|
| `stable-x86_64-pc-windows-gnu` | used for development and all measurements; needs nothing else installed |
| `stable-x86_64-pc-windows-msvc` | supported by the build script (writes a `.res` file for `link.exe`); needs the Visual Studio Build Tools linker; built in CI, not yet tested by hand |

## Build and run

```powershell
cargo build --release -p seek
.\target\release\seek.exe
```

Useful options while developing:

* Put an empty file named `seek.portable` next to `seek.exe` to keep settings
  and the index in a `data` folder beside it instead of `%LOCALAPPDATA%\Seek`.
* Set `SEEK_TRACE=1` to write timings (startup, hotkey, keystroke-to-paint)
  to `seek.log` in the data folder.

## Test

```powershell
cargo test --workspace
cargo clippy --workspace --all-targets
cargo fmt --all -- --check
```

The suites:

| Suite | What it covers |
|---|---|
| `seek-core` unit tests | folding, matching, query language, calculator, settings parser, index format and corruption handling, scanner, watcher, content search, protected locations, localisation |
| `seek-core/tests/relevance.rs` | ranking on a realistic fixture: exact vs prefix vs substring, history caps, filters, Unicode, determinism across thread counts |
| `seek-core/tests/engine.rs` | the engine end to end on a temporary folder: indexing, live updates, restart, corrupt-index recovery, history and pins, calculator, commands, content search limits |
| `seek` unit tests | colour-contrast checks of every built-in palette (WCAG AA), UTF-16 helpers |
| `icongen` unit tests | checksums and ICO header layout |

`locales/en.template` is checked by a test. After changing a message,
regenerate it:

```powershell
$env:SEEK_BLESS = "1"; cargo test -p seek-core i18n; Remove-Item Env:\SEEK_BLESS
```

## Benchmarks

```powershell
cargo build --release -p seek-core --bin seek-bench
.\target\release\seek-bench.exe synth 1000000
.\target\release\seek-bench.exe scan "$env:USERPROFILE"
```

See [BENCHMARKS.md](BENCHMARKS.md) for the method and results.

## Icons and installer artwork

The application icon, tray icon, installer images and the in-app logo all
come from one source image, `assets/brand/seek-logo-source.webp`. To
regenerate them after changing it:

```powershell
.\scripts\brand.ps1
```

The script decodes the image with Windows' own codecs (WPF) and runs
`tools/icongen`, which removes the background, renders every icon size with
linear-light filtering and writes `assets/seek.ico` (16–256 px),
`seek-256.png`, `seek-64.png`, `brand/seek-logo.png` and the installer
wizard images. The UI symbols (chevrons, Enter, pin, settings page icons)
are drawn from code in `seek-core/src/art.rs`.

## Packaging

```powershell
.\scripts\package.ps1
```

This runs the tests, builds the release executable, and writes to `dist\`:

* `Seek-<version>-setup-x64.exe` — per-user installer (if Inno Setup is found)
* `Seek-<version>-portable-x64.zip` — portable build with `seek.portable`
* `SHA256SUMS.txt`

Nothing is uploaded anywhere.

### Code signing

Signing is prepared but off. With a code-signing certificate:

1. Configure a sign tool named `seeksign` for Inno Setup, for example
   `signtool sign /fd SHA256 /tr <timestamp-url> /td SHA256 /f <cert.pfx> /p <password> $f`
   (Inno Setup IDE: *Tools › Configure Sign Tools*, or `iscc /Sseeksign=...`).
2. Sign `target\release\seek.exe` with the same `signtool` command before
   packaging.
3. Run `.\scripts\package.ps1 -Sign`.
4. Verify with `Get-AuthenticodeSignature` before describing anything as
   signed.

Never commit certificates or passwords.
