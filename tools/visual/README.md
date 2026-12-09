# Visual regression check: the look bench

A short run that takes the same pictures with two builds, and a script that compares them. It's for
changes to the graphics path, such as barriers, copies or descriptors, where a mistake shows as
missing geometry, wrong colours, flicker, or black or garbage areas.

## Taking the pictures

`LARP_DRIVE_BENCH=look` is a mode of the drive bench (`crates/larp-hle/src/benchfly.rs`, `benchfly/look.rs`).
It starts the same way as the drive bench: menus, the clock frozen at 12:00, the warp to the route's
start, and `LARP_DRIVE_SETTLE` seconds of settle. Then, instead of the fly:

1. It warps to the first four points of the route, facing along the route. At each one it waits
   10 s, then saves the screen's picture of the game window as `look-noon-<0..3>.bmp` in `LARP_DRIVE_DIR`.
   (Turning the player in place does not turn the game's camera, so the views are places, not headings.)
2. It sets the clock to 00:00 and does the same again, saving `look-night-<0..3>.bmp`.
3. It ends the run, as the drive bench does (`LARP_EXIT_WHEN`).

The pictures come from the desktop, so the game window must be in front and not covered. An overlay
on the window (an fps counter, for example) is in the pictures too: the script leaves out the top 5 %
of each picture by default (`-SkipTop`).
Everything else is set up the same way as for a drive-bench run (save, cache, settings).

## Comparing two runs

```powershell
powershell -File tools\visual\Compare-Shots.ps1 -A <folder of run A> -B <folder of run B> -Out <folder>
```

For each pair of pictures, the script writes these scores to `scores.csv`:
- `mad`: mean absolute luma difference, from 0 to 255.
- `ssim`: structural similarity over 8x8 blocks, where 1 means the same.
- `far_pct`: the percent of pixels whose luma differs by more than 48.
- `luma_a` and `luma_b`: the mean luma of each picture.

It also writes `side-<name>.png`, which shows A, B and the difference ×4 next to each other.

Traffic, pedestrians and the upscaler's history change from run to run, so no pair matches exactly.
Two runs of the same build give the noise floor. A build's pair is suspect if it falls outside that floor,
for example if `far_pct` is much higher, `ssim` is lower, or a mean luma is near 0.
