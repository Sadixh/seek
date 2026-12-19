# Seek 0.1.0 — engineering report

18 December 2026. *Update, 19 December 2026:* the independent release
audit in [AUDIT_REPORT.md](AUDIT_REPORT.md) supersedes the test counts,
reliability notes and scores below where they differ (135 tests; two
crashes and two privacy defects fixed; drive reconnect now handled).

Evidence for every figure is in the linked documents;
measurements come from one development machine (i5-9300H laptop, Windows 11,
one 1080p display at 100 %).

## 1. Summary

Seek is a native Windows search app in Rust: a global launcher and an
optional desktop widget over one engine that searches apps, files and
folders, Windows settings, a calculator and the web. It is a single 1.5 MB
executable with two dependencies (`windows-sys`, `memchr`), no network code,
and no administrator rights. Every performance target that was measured is
met; cold start after a reboot was not measured. 119 automated tests pass
with zero lint warnings. Several UI behaviours (high DPI, multiple monitors,
screen readers, IME) are implemented against documented APIs but were not
verifiable on the development machine.

**Verdict: CONDITIONAL GO** for a public 0.1 preview (conditions in §12).

## 2. What was built

| Area | Delivered |
|---|---|
| Launcher | hotkey with conflict detection and fallback, monitor choice, keyboard-first list, actions panel, context menu, focus restore |
| Widget | movable, lockable, collapsible desktop bar with dropdown results, opacity, keep-on-top, full-screen hiding |
| Providers | apps (AppsFolder), files and folders, 69 settings pages, calculator and units, web (5 engines + custom), commands |
| Query language | `ext:` `type:` `in:` `path:` `size:` `date:` `-word` `"phrase"` `content:` `=` with clear errors |
| Index | memory-mapped validated segment + delta, live watcher, crash-safe writes, automatic rebuild |
| Settings | eight-page native window, immediate apply, atomic save, restore defaults |
| Privacy | protected locations, opt-in bounded content search, history controls with confirmation |
| Packaging | per-user Inno Setup installer, portable ZIP, SHA-256 sums, signing hooks |
| Repository | README, licences, notices, contributing, security policy, changelog, 8 docs, CI and packaging workflows, issue/PR templates |

Code: `seek-core` 11,114 lines (27 files) + 526 lines of integration tests;
`seek` app 8,220 lines (16 files); `icongen` 780 lines (2 files).

## 3. Architecture

One per-user process; UI thread plus parked engine threads; no polling when
idle. Native Win32 with real `EDIT`/`LISTBOX` controls (IME and MSAA for
free) and custom anti-aliased rendering. The index is a breadth-first
columnar file, mapped read-only and validated (CRC-32C, structure, bounds)
before use; changes go to an in-memory delta and are compacted atomically.
Details and rejected alternatives: [ARCHITECTURE.md](ARCHITECTURE.md).

## 4. Verification

[STATUS.md](STATUS.md) lists every feature as automated-tested, checked
live, measured, or unverified. Live checks in this session included: launcher
and results with icons, light and dark themes, actions, settings pages,
widget with dropdown in both themes, about 25 launcher states in light and
dark (text size, density, width, actions, context menu), MSAA names and roles, hotkey-conflict reporting,
clear-history confirmation, protected credential files absent from results,
silent install, run, uninstall and cleanup.

## 5. Performance

| Target | Result |
|---|---|
| Idle private working set < 15 MB | 3.9 MB (7.7 MB after UI use) |
| Launcher visible < 25 MB | 7.8 MB |
| Idle CPU ≈ 0 | 0.00–0.06 % of one core |
| Idle network = 0 | no sockets |
| Activation < 50 ms p95 | 13.5 ms p95 (22.0 ms under 10 % background load) |
| Cold start < 150 ms | 23 ms p50 warm; true cold start not measured |
| Query < 20 ms p95 | 17.7 ms p95 on 1,027,670 real entries; 12.0 ms on 1M synthetic |
| Keystroke → result < 50 ms p95 | 19.4 ms p95 (28.1 ms under load) |
| Executable < 10 MB | 1.53 MB |

The largest optimisation this session was an exact prefilter for the typo
pass plus a branch-free matcher: real 1M-entry p50 fell from 20.4 to 5.3 ms
and p95 from 24.0 to 16.5 ms. Method and raw tables:
[BENCHMARKS.md](BENCHMARKS.md).

The redesign was compared with 0.1.0 under identical conditions (alternating
runs, 50–732 samples per measurement): startup, activation, memory and
search are equal within noise and typing is about 2 ms faster; see the
comparison there.

## 6. Security and privacy

No network code, no telemetry, no elevation, no services. Scanning runs as
the user through normal APIs. Credential stores are excluded by location and,
for browser stores embedded in other apps, by file name; this gap was found
during live testing and closed. All inputs that cross a boundary (file names,
settings, index, window messages) are validated. Threat model and open risks:
[THREAT_MODEL.md](THREAT_MODEL.md).

## 7. Accessibility and localisation

Keyboard operation throughout; accessible names on unlabeled controls
(verified through MSAA); UIA notifications for result counts and selection;
high-contrast palette; WCAG AA contrast checked by test for built-in
palettes. Not done: a real screen-reader pass. Localisation: every string has
an id, English template generated and test-checked, language picker reads
`locales/*.txt`; no translations yet.

## 8. Reliability

Single instance with a whitelisted command channel; atomic writes; index
corruption and configuration changes trigger rebuilds (tested); queries are
cancelled by newer keystrokes; watcher overflow rescans; session end saves
and exits. Unverified: sleep/resume, display changes, Explorer restarts.

## 9. Testing

119 tests: 95 `seek-core` unit tests (including a randomized
soundness test of the typo prefilter over 80,000 cases and the matcher
against a naive reference), 9 ranking tests on a realistic fixture, 4
end-to-end engine tests on real temporary folders, 6 app tests (palette
contrast for every theme and accent, friendly paths), 5 icon-tool tests
(logo background removal, rendering coverage, ICO layout). Not present: UI automation tests and a fuzzing
harness (the parsers have randomized and malformed-input unit tests instead).

## 10. Packaging and release readiness

`scripts/package.ps1` tests, builds and packages into `dist/`:
`Seek-0.1.0-setup-x64.exe` (2.7 MB), `Seek-0.1.0-portable-x64.zip` (0.7 MB),
`SHA256SUMS.txt`. The installer was installed and uninstalled silently with
full cleanup verified. Binaries are **not signed**; CI workflows exist but
have **never run**; nothing has been published.

## 11. Known limitations and risks

See [STATUS.md § Known limitations](STATUS.md#known-limitations). The most
important: unverified high-DPI and multi-monitor behaviour, no screen-reader
pass, light-only settings window, no automatic rescan when a drive returns,
unsigned binaries.

## 12. Quality scores and verdict

Scores are judgement calls against the directive, grounded in the evidence
above; anything unverified counts against them.

| Dimension | Score | Evidence |
|---|---:|---|
| Functionality | 82 | all directive features present; widget details, mode switching, drive reconnect unverified or missing |
| Performance | 92 | every measured target met with margin; cold start unmeasured |
| Security and privacy | 88 | no network, least privilege, protected locations, validated inputs; list-based protection and unsigned binaries remain |
| Reliability | 78 | recovery paths tested; power, display and Explorer events unverified |
| Accessibility | 65 | keyboard and MSAA verified; no screen-reader, high-contrast or IME pass |
| Visual design and UX | 86 | one design across launcher, widget, settings and menus in light, dark and high contrast; example searches for first use; message boxes stay light; no motion |
| Code quality | 88 | two dependencies, zero lint warnings, documented `unsafe`, consistent formatting |
| Tests | 76 | 119 tests incl. randomized soundness; no UI automation or fuzzing |
| Documentation | 88 | user, build, architecture, threat model, benchmarks, status, troubleshooting, contributing |
| Release readiness | 62 | installer verified; unsigned; CI never run |
| **Overall** | **80** | |

**CONDITIONAL GO** for a 0.1 public preview once:

1. CI passes on both toolchains;
2. a second machine at 150 % scaling with two monitors checks launcher
   placement, the widget and DPI changes;
3. Narrator reads the launcher and settings correctly;
4. the interactive installer and uninstaller are clicked through once.

**NO-GO** for a stable 1.0 until those pass and the binaries are signed.
