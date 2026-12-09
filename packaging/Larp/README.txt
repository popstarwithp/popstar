popstar {VERSION} ({COMMIT}) - Windows - GPL-3.0-or-later
==========================================================

popstar is Popstar's fork of LarpCity (https://github.com/larpcity/larp).
It is NOT an official LarpCity build. Source: https://github.com/popstarwithp/popstar/tree/{COMMIT}
What changed: CHANGELOG.md. Highlights and performance: RELEASE_NOTES.md. Credits: README.md.

This package contains NO game files. You need your own copy of the game.

INSTALL
-------
1. Extract the zip anywhere (not inside the game's folder). You get a "Larp" folder.
2. Run  configure.cmd  once and pick your game folder (the folder with the game's .exe).
3. NVIDIA cards: raise the driver's shader heap once. From an Administrator PowerShell in Larp\bin:
       .\larp.exe nv-profile --mb 2048
4. Run  series-x.cmd  (Xbox Series X) or  series-s.cmd  (Series S, for 6-12 GB VRAM cards).
5. The first start builds the shader cache (slow, up to 30-60 minutes). Let it finish once.

UPDATING FROM A LARPCITY FOLDER
-------------------------------
Run update-from-old-folder.cmd from the new folder and pick the old one: it copies your saves
and settings and moves (or, if you pick Copy, copies) the shader cache. The old folder keeps its saves.
The translated shaders are reused; the first start redoes the pipeline warm-up at the menu.
Choose Copy if you want to keep the old folder working: going back is then just starting the old one.

Frame rate (30, 40, 60, 120, 240 or unlimited) and texture budget: options.ini. Everything else: F10 in game.
