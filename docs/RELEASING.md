# Releasing Seek

Seek 0.1 is published as a **public preview**. Nothing is released
automatically: the workflows only build and test. Publishing is a deliberate
step by the maintainer.

## Recommended order

1. **Create a private repository** and push `master` (or `main`).
2. **Wait for CI to pass on both Windows toolchains.** The `CI` workflow runs
   format, Clippy (`-D warnings`), tests and a release build on
   `stable-x86_64-pc-windows-gnu` and `stable-x86_64-pc-windows-msvc`. The
   MSVC job is the first time the code is linked and run with that toolchain.
   Fix anything it finds before going further.
3. Run the **Package** workflow by hand (Actions, *Package*, *Run workflow*).
   Download the `seek-packages` artifact and check it: install, start, open
   Settings, uninstall, and `sha256sum -c SHA256SUMS.txt`.
4. Turn on **private vulnerability reporting** (Settings, Code security) so
   that `SECURITY.md` is accurate, and review the issue templates.
5. Make the repository public, tag `v0.1.0`, and create the release as a
   **pre-release** with the installer, the ZIP and `SHA256SUMS.txt` attached.
6. Paste the notes below into the release.

Branch protection (require the two CI jobs) is worth enabling once they pass.

## Release notes: required wording

> Seek 0.1.0 is a public preview.
>
> * The executables are **not code-signed**. Windows SmartScreen may warn;
>   compare the SHA-256 in `SHA256SUMS.txt`.
> * **Not verified yet:** ejecting a real USB drive while Seek indexes it
>   (tested only with simulated notifications), two monitors with different
>   display scaling, high-contrast mode, and what Narrator says aloud (its
>   accessible names and events were checked). The MSVC build is linted
>   locally and built and run in CI.
> * Full list: `docs/STATUS.md`.

Do not remove these limitations from the notes until they are verified, and
do not describe any file as signed until it is.

## Before tagging

* `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets
  --locked -- -D warnings`, `cargo test --workspace --locked`.
* `scripts/package.ps1`; the version comes from `Cargo.toml`.
* `CHANGELOG.md`: change *unreleased* to the release date.
* Search the tree for personal paths, e-mail addresses and generated files
  (`git ls-files`, `git grep`); `dist/`, `target/`, `data/` and `*.log` are
  ignored.
