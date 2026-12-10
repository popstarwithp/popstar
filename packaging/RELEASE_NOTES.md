# popstar 2026.12.10

A patch release. Everyone on 2026.12.09 or 2026.12.09.1 should update.

## What it fixes

- **Memory lost at every launch (2026.12.09 and 2026.12.09.1).** Each time the game ran, about
  190 MB of the PC's memory stayed reserved after it closed, however it closed (normally, by a crash
  or from Task Manager). The reserved memory showed in no program and was only freed by restarting
  Windows. After a few dozen launches without a restart this could fill the PC's memory limit, and the
  game, or other programs, then failed to start or crashed with out-of-memory errors. The cause was a
  way of copying the game's graphics memory to the card, added in 2026.12.09; it has been removed and
  the copies go the way they went before. **If you have played those versions since your last restart,
  restart Windows once to get the memory back.**
- **The game could not be closed from Task Manager.** Closing the window the way Task Manager's
  "End task" and some launchers and tools do left the game running without a window, and the window
  could then not be closed any more. Such a close now ends the game like the window's close button.
  (This came from LarpCity and was in every earlier version.)

## Frame rate

The removed copy route was faster. On the same test PC and route (2560x1440, DLSS Balanced), three
benchmark laps of this release measured **29.6, 28.3 and 29.5 fps**, with a median frame of 32–35 ms
and the 1 % slowest frames at 52–54 ms. One lap of 2026.12.09.1, run the same day, measured
**31.2 fps** (31.0 ms and 48.2 ms). That is about 5 % fewer frames per second. It is measured against
that single lap, and a single lap varies by about ±1 fps, so the true cost may be somewhat smaller or
larger. Not losing memory at every launch is worth it.

## Install

Same as 2026.12.09 below. Coming from 2026.12.09 or 2026.12.09.1: extract to a new folder and run
`update-from-old-folder.cmd` with **Copy**, or replace `bin\larp.exe` in your current folder.

## Known issues

Unchanged; see below.

# popstar 2026.12.09.1

A patch release. Everyone on 2026.12.09 should update.

## What it fixes

- **Audio micro-stutters when many sounds play at once.** 2026.12.09 had a regression: with the
  engine revving, the radio on and a crash into bushes or cars, while below the frame-rate target,
  the sound could stutter briefly. A ported thread-priority change had moved the game's audio mixer
  down to normal priority, so the busy render threads could keep it waiting. The mixer now keeps the
  top priority it asks for, as it did before that change. In a test drive with the fix, the
  stutters could no longer be heard.

The 2026.12.09 notes below say "no more crackling or drop-outs when the CPU is busy". That was not true
for 2026.12.09 under heavy load; it is for 2026.12.09.1.

## Frame rate

One benchmark lap on the same test PC and route: **26.7 fps**, median frame 36.8 ms, 1 % slowest
frames 52.7 ms. 2026.12.09 measured 26.9–27.2 fps, 35.8 ms and 53–60 ms. A single lap varies by about
±1 fps, so no change can be seen.

## Install

Same as 2026.12.09 below. Coming from 2026.12.09: extract to a new folder and run
`update-from-old-folder.cmd` with **Copy**, or replace `bin\larp.exe` in your current folder.

## Known issues

Unchanged; see below.

# popstar 2026.12.09

The first release of **popstar**, a fork of [LarpCity](https://github.com/larpcity/larp).
It is not an official LarpCity build. The package contains no game files: you need your own copy of
the game.

## Highlights

- **Higher frame rate.** About a third more frames per second than LarpCity on the test PC, with much
  smaller worst-case frame times, so the game feels steadier as well as faster.
- **Smoother audio.** No more crackling or drop-outs when the CPU is busy: sound decoding and reverb
  now run on their own threads.
- **Fewer crashes.** Fixes for crashes in drawing, DirectStorage loading and the game's dialogs.
- **More frame-rate choices.** `options.ini` now offers 120, 240 and unlimited, beside 30, 40 and 60.
- **Same shader cache.** The translated shaders from a LarpCity folder are reused. Only the short
  pipeline warm-up at the menu runs again on first start.

## Install

1. Extract the zip to a new folder (not inside the game's folder).
2. Coming from LarpCity: run `update-from-old-folder.cmd` and pick **Copy**. It brings your saves,
   settings and shader cache over and leaves the old folder working.
3. New install: run `configure.cmd` and pick the game's folder, then follow `README.txt`.
4. Start with `series-x.cmd` (or `series-s.cmd` for 6–12 GB cards).

**Going back:** start your old LarpCity folder again. Nothing in it was changed when you chose Copy.

## Performance against LarpCity

Test PC: Intel i9-9900K, NVIDIA RTX 5070 12 GB, 2560x1440 with DLSS Balanced, frame generation off,
60 fps cap, the same scripted drive route each time.

| build | average fps | median frame | 1 % slowest frames (p99) |
|---|---|---|---|
| LarpCity main, unmodified (9b3d8db, measured 8 Dec) | 19.4 | — | — |
| LarpCity main 4cca837 with this fork's audio and heap fixes | 20.1 | 47.2 ms | 86.8 ms |
| **popstar 2026.12.09** | **26.9–27.2** | **35.8 ms** | **53–60 ms** |

That is about **+35–40 %** average fps over unmodified LarpCity, with the slowest frames about a third
shorter.

How to read this:
- Each figure is from one PC. Runs of the same build differ by about ±1 fps.
- The unmodified LarpCity figure is from the day before, on an earlier upstream commit and a different
  save state, so compare it loosely.
- The popstar row was measured before the release-day fixes (the crash fixes and the shader-compile
  fix). Those were tested in play afterwards with no change in frame rate seen, but without a new
  benchmark lap.
- Your gain depends on your CPU: the improvement is mostly CPU-side work, and a faster CPU leaves less
  to gain.

## Known issues

- **Rare freezes of several seconds** the first time the game needs a new shader pipeline, for
  example right after a teleport. They're worse on the first runs after installing a new exe.
- **Still CPU-limited at DLSS Balanced** on the test PC: the GPU waits for the CPU, so lowering
  graphics settings gains little.
- The picture was checked by eye on 16 screenshots (noon and night) against the previous build; no
  automated image comparison yet.

## Credits

The performance work was mostly ported from REA's
[LarpCeption](https://github.com/larpalpatin/LarpCeption). The audio and heap fixes are this fork's own.
Fixes from LarpCity's contributors keep their authors. Full list: `CHANGELOG.md` and `README.md`.

Licence: GPL-3.0-or-later. Source: https://github.com/popstarwithp/popstar
