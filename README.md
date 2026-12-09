# popstar

popstar is a fork of **[larpcity/larp](https://github.com/larpcity/larp)** (LarpCity), a compatibility
layer that runs an Xbox Series title natively on Windows from files the user supplies. It is not an
official LarpCity build. Upstream changes are picked selectively: each one is read and tested before
it lands here.

**This repository contains no game files, code or assets.** You need your own copy of the game. It
is not affiliated with or endorsed by the game's developer or publisher.

The program and its files keep upstream's names: `larp.exe`, the `Larp\` folder, `settings.ini` and
every `LARP_*` variable.

## What this fork changes

- **More frames per second**, mostly from CPU-side work: render and job scheduling, game functions
  rewritten in Rust, cheaper heap, texture and draw handling, faster texture and zlib decoding.
- **Smoother audio** under CPU load: sound decoding and reverb run on their own threads.
- **Crash fixes** picked from upstream.
- **Frame-rate caps** of 120, 240 and unlimited.
- **A drive benchmark** and a screenshot mode for checking the picture between builds.

The full list, with where each change came from: [CHANGELOG.md](CHANGELOG.md).

## Performance

Intel i9-9900K, NVIDIA RTX 5070 12 GB, 2560x1440, DLSS Balanced, frame generation off, 60 fps cap,
the same scripted drive route:

| build | average fps | median frame | p99 frame |
|---|---|---|---|
| LarpCity main, unmodified (9b3d8db) | 19.4 | — | — |
| popstar 2026.12.09 | 26.9–27.2 | 35.8 ms | 53–60 ms |

One PC, runs vary by about ±1 fps, and the LarpCity figure is from a day earlier on another upstream
commit. Details: the release notes of each release.

## Install

1. Download the zip of the latest [release](https://github.com/popstarwithp/popstar/releases) and
   extract it to a new folder (not inside the game's folder). You get a `Larp` folder.
2. Coming from LarpCity: run `update-from-old-folder.cmd` and pick **Copy**. It brings your saves,
   settings and shader cache over and leaves the old folder working.
   New install: run `configure.cmd` and pick the game's folder.
3. NVIDIA cards: raise the driver's shader heap once, from an Administrator PowerShell in `Larp\bin`:
   `.\larp.exe nv-profile --mb 2048`
4. Start with `series-x.cmd`, or `series-s.cmd` for 6–12 GB cards. A first start without a shader
   cache builds it, which takes 30–60 minutes once.

Frame rate and texture budget: `options.ini`. Everything else: F10 in the game.

More: [setup](docs/setup-and-quickstart.md), [troubleshooting](docs/troubleshooting-and-crashes.md),
[controls](docs/controls-and-input.md), [commands and `LARP_*` switches](docs/environment-variables.md).

## Known issues

- Rare freezes of several seconds the first time the game needs a new shader pipeline, worse on the
  first runs after a new exe.
- Still CPU-limited at DLSS Balanced on the test PC.

## Building from source

Requirements: Windows 10/11 x64, Rust (the version in `rust-toolchain.toml`), Visual Studio 2022 C++
Build Tools, and the Windows 10/11 SDK (`dxc.exe`).

```powershell
cargo test --workspace
cargo build --release -p larp
```

This makes `target\release\larp.exe` and compiles the replacement shaders into
`target\shader-replace\`. To run it, copy `larp.exe` into a release package's `Larp\bin\`: the
package has the runtime pieces that aren't in this repository (Agility SDK, DLSS, FSR, Visual C++
runtime).

**Release zip:** `packaging\make-release.ps1` assembles it from the repository's package files, the
build, and those runtime pieces taken from an existing package. See
[packaging/README.md](packaging/README.md).

## Credits and licence

- **REA, [LarpCeption](https://github.com/larpalpatin/LarpCeption)** (`GPL-3.0-or-later`): the original
  author of most of the performance work ported here, each such commit co-authored by REA. By
  LarpCeption's own notes, parts of that work came to it from **Gimzzy** (GimzzyLarp), **Lowtide**,
  **bandaid** and **larp-xmem-gfx1031**.
- **[bandaid](https://github.com/dasidk/bandaid):** the idea of recording a title call's equal global
  barriers once.
- **larp-dilih:** the DLSS NaN guard. **MackarelGhost:** the unattended drive benchmark.
- **[LarpCity](https://github.com/larpcity/larp)** and its contributors: everything this fork builds
  on. Fixes picked from upstream keep their original authors in the history.
- LarpCity's own foundations (`GPL-3.0-or-later` unless noted): **CNF**'s original `larp`;
  **[VIctory](https://github.com/Marvisak/VIctory)** by Marvisak and contributors;
  **[Darner](https://github.com/tyr0nsur/Darner)** and contributors; **[XCL](https://github.com/ivall/xcl)**
  by ivall and contributors (`GPL-2.0-only`, as a behavioural reference).

**Licence:** GPL-3.0-or-later, as upstream; see [LICENSE](LICENSE). Third-party code keeps its own
licence: **libdeflate 1.27** by Eric Biggers (MIT, notice in
[`third-party/libdeflate-1.27/COPYING`](third-party/libdeflate-1.27/COPYING)), built from source by
`crates/larp-deflate`.
