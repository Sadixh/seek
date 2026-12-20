# Changelog

All notable changes are listed here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow
[Semantic Versioning](https://semver.org/).

## [0.1.0] — 2026-12-20 (public preview)

First version.

### Fixed during the release audit

- A `date:` filter ending in a non-ASCII letter (`date:həftə`) crashed the
  search thread, after which no query showed results until restart.
- Adding an exclusion or removing a folder left its files in results until
  the rescan finished; quitting before then could keep them in the index.
- Search inside files opened cloud placeholders, which could start
  downloads.
- The watcher could deadlock the indexer when its queue filled while
  settings changed; overflows during a scan were ignored; FAT32 and exFAT
  drives got no live updates (the extended API is NTFS-only).
- An index file crafted with valid checksums could panic the indexer at
  startup instead of being rebuilt.
- Panics are now logged (thread and source location only) in `seek.log`.
- Reconnected drives and wake from sleep now re-check missing folders.
- Much lower CPU per file event under churn (coalescing, and no repeated
  `stat` inside hidden folders).
- A folder with a custom `desktop.ini` icon no longer changes the icon
  shown for every folder.
- *Run as administrator* works for desktop apps whose launch name is a
  known-folder path.
- `docs/BUILDING.md` text restored; CI and packaging use `--locked`.

### Fixed in the final readiness pass

- Screen readers no longer hear the result kind twice for apps ("Notepad++,
  Application, Application").
- `SHA256SUMS.txt` is written with LF line endings so `sha256sum -c` works on
  Linux, macOS and Git Bash.

### Changed

- Safe removal of indexed drives: Seek now closes its watch on a drive as
  soon as Windows starts to eject it, instead of holding the drive "in use",
  and watches it again if the eject is cancelled. Scans and missing-folder
  re-checks leave a drive alone while it is being removed. A drive that is
  removed is listed as unavailable and indexed again when it returns, as
  before.

### Added

- Global launcher (<kbd>Alt</kbd>+<kbd>Space</kbd>, configurable, with
  conflict detection and a fallback), opening on the monitor with the mouse
  pointer, keyboard-first, with secondary actions and focus restoration.
- Desktop widget: movable, lockable, collapsible search bar with opacity,
  keep-on-top and full-screen hiding; usable alone or with the launcher.
- Search providers: installed apps (desktop and Store), files and folders,
  Windows settings pages, calculator and unit conversion, web search
  (Google, Bing, DuckDuckGo, Brave, Wikipedia, custom), Seek commands.
- Query language: `ext:`, `type:`, `in:`, `path:`, `size:`, `date:`,
  `-exclude`, quoted phrases, `content:` and `=`.
- Opt-in, bounded search inside text files.
- Unicode-aware matching (Azerbaijani, Turkish, Cyrillic and more), typo
  tolerance, deterministic ranking with capped learning from history, pins.
- Live file index: memory-mapped, validated, crash-safe, updated from
  file-system notifications, rebuilt automatically when damaged.
- Protected locations: credential stores, browser password and cookie
  databases and SSH keys are never indexed.
- Native settings window with eight pages; changes apply immediately.
- Seek logo as the application, tray, installer and Start menu icon.
- One visual design across the launcher, widget and settings: Seek blue
  accent (or the Windows accent, or a custom colour), soft selection,
  friendly folder paths (“Documents › Tax”), key hints in the footer, example
  searches before the first query (the footer shows a key hint on every kind of
  row), and a settings window drawn in the same
  style with switches, drop-downs and fields that keep native keyboard and
  screen-reader behaviour.
- Light, dark and high-contrast themes throughout, including popup menus;
  text size; density.
- Accessibility: keyboard operation throughout, accessible names, screen
  reader announcements for results.
- Translation infrastructure with an English template.
- Per-user installer (Inno Setup), portable ZIP, SHA-256 checksums.
- Benchmark tool (`seek-bench`), a side-by-side comparison script for two
  builds (`scripts/bench-compare.ps1`) and documented measurements, including
  the redesign against the first build.
