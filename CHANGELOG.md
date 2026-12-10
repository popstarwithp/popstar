# Changelog

popstar is a fork of [larpcity/larp](https://github.com/larpcity/larp). Each release lists what
changed since the one before; the first lists everything since the fork's upstream base.

## popstar 2026.12.10

Patch release.

- **Fixed: memory lost at every launch** (2026.12.09 and 2026.12.09.1). The fed graphics heap's
  copies read in place from the title's memory (295d353) opened the title's sections as heaps of
  the card's (`OpenExistingHeapFromFileMapping`); each run then left the section's commit, about
  190 MB, charged until Windows restarted, however it ended. A standalone program shows the same for
  any section opened so. Reverted: the copies go through upload memory again. About 5 % fewer fps
  in a lap than 2026.12.09.1 (29.1 against 31.2 fps, three laps against one).
- **Fixed: a plain `WM_CLOSE` (Task Manager's End task) left the game running without a window**,
  and the window larp then made could not be closed; it now ends the game like the close button.
  From LarpCity.

## popstar 2026.12.09.1

Patch release.

- **Fixed: audio micro-stutters when many sounds play at once under CPU load** (an engine revving
  with the radio on and a crash, below the frame-rate target). The thread-priority port in 2026.12.09
  had lowered the game's audio mixer from time-critical to normal, below the raised render threads;
  it now keeps time-critical. Found with a 232 s test drive in which the mixer, at normal priority,
  was ready but waiting for a processor in 6.7 % of samples, against 0.1 to 0.4 % for every
  higher-priority thread; with the fix the stutters were no longer heard. (Mixer passes more than
  32 ms apart came at about the same rate before and after, 36 in 232 s and 12 in 75 s, so that
  count does not measure what was heard.)
- **Packaging:** `packaging/make-release.ps1` builds the release itself with the builder's folders
  remapped out of `larp.exe`, and leaves the pdb out of the zip.

## popstar 2026.12.09

First release. Based on larpcity/larp commit 4cca837, with the changes below.

### Changes in this fork

- **Audio stutter fixes:**
  - reverb convolutions run on a thread of their own instead of the audio pass;
  - Opus decoding runs on worker threads;
  - XMA voices take their buffers from a pool, and a voice enabled during a pass joins it.
  Together these stop the crackle and drop-outs when the CPU is busy.
- **Fed-heap writes** are copied outside the feed's lock and joined, and mip textures are made ahead.
- **The index-picked view pass** looks up only the ranges a change touches.
- **Global barriers:** equal global barriers of one title barrier call are recorded once (the idea is
  bandaid's, see below).
- **Freeze logging:** a long wait for a pipeline during play now says whether it waited for a
  worker or for the pipeline's making, and how long each took.
- **Look bench:** a mode of the drive benchmark that saves noon and night screenshots at fixed points,
  for checking the picture between builds.
- **Release packaging:** the package scripts, the launcher's 120, 240 and unlimited frame-rate choices
  in `options.ini`, and a script that builds the release zip (`packaging/`).
- Fixes made while porting (a test helper missing a new field, merged test modules), two build
  warnings removed (`Watches::len` and `Shadow::id` only where used), and the fork's README, licence
  notes and credits.

### Brought in from other projects

Ported and adapted by Popstar, with the original authors credited in each commit (co-author or
author):

- **From REA's [LarpCeption](https://github.com/larpalpatin/LarpCeption)** (each commit co-authored
  by REA):
  - **Rendering:** the parallel render phases run longest first and the lighting phase is recorded
    on three threads;
  - **Threads:** render and job threads are placed and prioritised; idle job workers sleep on their
    wake flags; workers are woken when the main thread joins a task graph;
  - **Rewritten game functions:** the title's locks, queues, allocator, hash lookups, LOD, spatial
    cull, bitsets, task trees, job ring and streaming slot cache run as Rust code;
  - **Heap and textures:** the heap view pass runs ahead of the frame; fed-heap copies come straight
    from title memory; buffer uploads send only written pages; textures are placed best-fit;
    streamed mips are made off the submit thread; heaps of one kind are made one at a time;
  - **Draw:** the bind cache (a draw whose bind is otherwise unchanged sends only its constants);
  - **Streaming:** BCPack textures decode with AVX2 and BMI2; zlib chunks inflate with libdeflate;
  - **CPU compatibility:** clzero and monitorx/mwaitx loops are replaced on Intel CPUs; title
    memory is copied with AVX2;
  - **New:** frame-rate caps of 120, 240 and unlimited;
  - **Fixes:** the borderless window is a pixel taller, not shorter; the culling chain always
    waits for its pipelines.

  By LarpCeption's notes, parts of this came to it from Gimzzy, Lowtide, bandaid and
  larp-xmem-gfx1031.
- **From [larpcity/larp](https://github.com/larpcity/larp) upstream** (picked with their original
  authors): pipeline workers no longer compile the same new shader twice (Dr.Jumbled); XMA voices
  carry their overlap at full precision, fixing a seam click (s3lverd); DirectStorage keeps
  realtime request priority (vanya890) and drains its queue on a failed open (Logan); the game's
  dialogs guard against bad window data (Logan); two crash fixes for table lists carried from the
  list before (jfm1894); the loader's cached next-page answer is refreshed (s3lverd).
- **From [bandaid](https://github.com/dasidk/bandaid):** the idea of recording equal global
  barriers once.
- **From larp-dilih:** no NaN or infinity reaches DLSS.
- **From MackarelGhost:** the unattended drive benchmark.
