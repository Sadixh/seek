# Contributing to Seek

Thanks for helping. Seek aims to be small, fast, private and dependable;
contributions are judged against those goals first.

## Ground rules

* **No network code.** Seek must work offline and send nothing anywhere.
  Web search opens the user's browser; that is the only exception.
* **No new dependencies** without discussing them in an issue first. The
  runtime depends on `windows-sys` and `memchr` only.
* **No placeholder features.** A setting or button ships only when it works.
* **Measure performance changes.** Include `seek-bench` numbers (before and
  after, same machine) for anything on the search or indexing path.
* **Security first.** Read [docs/THREAT_MODEL.md](docs/THREAT_MODEL.md).
  Never weaken the protected locations, never execute anything derived from
  text, never require administrator rights.

## Development setup

See [docs/BUILDING.md](docs/BUILDING.md). In short:

```powershell
cargo build --release -p seek
cargo test --workspace
cargo clippy --workspace --all-targets
cargo fmt --all
```

Pull requests must pass all four with no warnings.

## Code style

* `rustfmt` with the repository's `rustfmt.toml`.
* Every `unsafe` block has a `// SAFETY:` comment explaining why it is sound.
* User-visible text goes through `i18n::M`; no string literals in the UI.
* Sizes in the UI are device-independent pixels (`px(value, dpi)`).
* Prefer plain, small functions and explicit data over abstraction layers.

## Tests

* New behaviour needs a test in the closest place: a unit test in the module,
  `tests/relevance.rs` for ranking, `tests/engine.rs` for end-to-end engine
  behaviour.
* Ranking changes must keep `tests/relevance.rs` green; add a case that shows
  the improvement.
* Do not disable or weaken a failing test to make a change pass.

## Translations

1. Copy `locales/en.template` to `locales/<code>.txt` (for example `az.txt`,
   `tr.txt`, `ru.txt`).
2. Set `# name:` to the language's own name (`Azərbaycanca`, `Türkçe`,
   `Русский`).
3. Translate the text after each `=`. Keep `{0}`, `{1}` placeholders and
   `\n` line breaks. Lines you leave out stay in English.
4. Test: put the file in a `locales` folder next to `seek.exe` and choose the
   language in Settings › General.

Keep translations short: the launcher and settings have fixed widths.

## Commits and pull requests

* One topic per pull request, with a clear description of what and why.
* Reference the issue it addresses.
* Describe how you tested it, including Windows version and display scaling
  for UI changes.

By contributing you agree that your contributions are licensed under the
project's terms: MIT OR Apache-2.0, at the user's option.
