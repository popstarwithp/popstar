# popstar 2026.12.09

The first release of **popstar**, Popstar's fork of [LarpCity](https://github.com/larpcity/larp).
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
| LarpCity main 4cca837 with Popstar's audio and heap fixes | 20.1 | 47.2 ms | 86.8 ms |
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
[LarpCeption](https://github.com/larpalpatin/LarpCeption). The audio and heap fixes are Popstar's own,
first written in Popstar's earlier fork. Fixes from LarpCity's contributors keep their authors. Full
list: `CHANGELOG.md` and `README.md`.

Licence: GPL-3.0-or-later. Source: https://github.com/popstarwithp/popstar
