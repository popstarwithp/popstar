# Packaging

What a popstar release zip holds beside `larp.exe`, and the script that assembles it.

## Building a release zip

```powershell
.\packaging\make-release.ps1 -Runtime '<a Larp\bin folder of a LarpCity FULL package>' -Out '<folder>' [-Version 2026.12.09.1]
```

The script builds `cargo build --release -p larp` into `target\package\` (which also compiles the
replacement shaders), with the builder's folders (user profile, cargo and rustup homes, the
repository) remapped out of `larp.exe`, and refuses an exe that still holds the user profile's path or
the user name. The pdb is not packaged: the linker writes those folders into it. It writes
`popstar-<version>-<short commit>.zip` and prints its SHA-256 and file count, and refuses a working
tree with uncommitted changes to tracked files, so the zip is exactly its commit.

## What goes in, and from where

| in the zip | taken from | licence |
|---|---|---|
| `Larp\README.txt` | `packaging/Larp/README.txt`, with the version and commit filled in | GPL-3.0-or-later |
| `Larp\BUILD.txt` | written by the script: version, commit, build profile, exe SHA-256 | GPL-3.0-or-later |
| `Larp\options.ini`, `configure.cmd`, `series-x.cmd`, `series-s.cmd`, `update-from-old-folder.cmd`, `bin\configure.ps1`, `bin\launch.ps1`, `bin\update-from-old-folder.ps1` | `packaging/Larp/`: LarpCity's FULL distribution (v1.2.4 package scripts). `launch.ps1` and `options.ini` are edited here for the 120, 240 and unlimited frame caps and the fork's source link | GPL-3.0-or-later (LarpCity's licence, which its packages state) |
| `Larp\2b-Optional-Defender-Exclusion-RunAsAdmin.bat` | `docs/launchers/` | GPL-3.0-or-later |
| `Larp\controls.example.ini` | `docs/controls.example.ini` | GPL-3.0-or-later |
| `Larp\README.md`, `Larp\CHANGELOG.md`, `Larp\RELEASE_NOTES.md`, `Larp\LICENSE.txt` | the repository root (`LICENSE`), and `packaging/RELEASE_NOTES.md` | GPL-3.0-or-later |
| `Larp\third-party\libdeflate-COPYING.txt` | `third-party/libdeflate-1.27/COPYING` | MIT |
| `Larp\bin\larp.exe` | `target\package\release\`, built by the script | GPL-3.0-or-later |
| `Larp\bin\shader-replace\` | `target\shader-replace\` (the build writes it there whatever the target folder), compiled from `shaders/replace/` | GPL-3.0-or-later |
| `Larp\bin\D3D12\` (Agility SDK), `dlss\` (NVIDIA DLSS), `fsr\` (AMD FidelityFX), `msvcp140.dll`, `vcruntime140.dll`, `vcruntime140_1.dll` (Microsoft Visual C++ runtime) | `-Runtime`: the `bin` folder of a LarpCity FULL package, copied at packaging time | their vendors' redistribution terms, as LarpCity ships them. **These binaries are not in the repository.** |
