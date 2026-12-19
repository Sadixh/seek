# Changelog

All notable changes are listed here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow
[Semantic Versioning](https://semver.org/).

## [0.1.0] — unreleased

First version.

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
