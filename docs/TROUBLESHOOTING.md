# Troubleshooting

## The shortcut doesn't open Seek

* Another app may own the shortcut. Seek then uses
  <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>Space</kbd> and shows a notification.
  Settings › Launcher shows which shortcut is active; pick another there.
* With *Ignore the shortcut in full-screen apps* on (the default), nothing
  happens while a game or presentation is full screen.
* If Seek isn't running, start it from the Start menu. To start it with
  Windows, turn on Settings › General › *Start with Windows*.

## A file I expect is missing

* Is its folder indexed? Settings › Indexing lists the indexed and excluded
  folders. By default only your user folder is indexed.
* Hidden and system files are skipped unless enabled (Settings › Indexing).
* Folders named `node_modules`, `.git` and a few others are excluded by
  default (Settings › Indexing › *Excluded names*).
* Credential stores are never indexed: browser password, cookie and key
  databases (`Login Data`, `Cookies`, `Local State`, `key4.db`, …), Windows
  credential folders, `.ssh` and similar. This can't be turned off.
* Folders you can't open in Explorer can't be indexed either; the Indexing
  page counts them.
* The first index of a large drive, especially a hard disk, can take a while;
  the Indexing page shows progress. Files already indexed are searchable
  meanwhile.
* A disconnected drive is listed as unavailable. Seek checks again when a
  drive is connected and after the PC wakes from sleep; if it is still
  listed, use *Rebuild* (or restart Seek).
* Seek lets go of an indexed drive as soon as Windows starts to eject it, so
  it should not be the program that keeps a USB drive "in use". If Windows
  still refuses, another program has files open on it; Seek's drive is then
  watched again automatically. Pausing indexing (or quitting Seek) rules
  Seek out. After the drive is removed it is listed as unavailable, and
  indexed again when it is plugged back in.

## Search inside files finds nothing

`content:` needs Settings › Indexing › *Search inside files*. It only reads
indexed files with text extensions, skips files larger than the size limit,
and stops after 1.5 seconds or 256 MB. Narrow it with `ext:` or `in:`.

## Seek uses CPU or disk

A full scan runs at startup (to catch changes made while Seek wasn't
running) and after *Rebuild*. It runs at low priority. On very large or slow
drives you can turn off *Rescan at startup*; live updates continue while
Seek runs. Indexing can be paused from the tray menu.

## The widget is gone

* It hides while a full-screen app covers its monitor (Settings › Widget).
* It may be collapsed to a small button; click it.
* Settings › Widget › *Reset position* moves it back to the top of the
  primary monitor.
* If you chose *Hide widget*, turn it on again in Settings › General or from
  the tray menu.

## Text is blurry or the window is the wrong size

Seek is DPI-aware per monitor. If a window looks wrong after changing
display scaling, close and reopen it (or restart Seek), and report the
display setup in an issue.

## Resetting Seek

* Settings › General › *Restore defaults* resets settings but keeps your
  folders and *Start with Windows*.
* Settings › Privacy › *Clear index and caches* deletes the index; Seek
  builds it again.
* To start completely fresh: quit Seek (tray › Quit) and delete
  `%LOCALAPPDATA%\Seek`.

## Collecting details for a bug report

1. Quit Seek.
2. Start it with timing logs:
   ```powershell
   $env:SEEK_TRACE = "1"; & "$env:LOCALAPPDATA\Programs\Seek\seek.exe"
   ```
3. Reproduce the problem, then attach `%LOCALAPPDATA%\Seek\seek.log`.

The log contains timings and error messages, not your searches. Check it
before attaching: error messages can include file paths.
