popstar {VERSION} ({COMMIT}) - Windows
=======================================

popstar is a fork of LarpCity (https://github.com/larpcity/larp), not an official LarpCity build.
This package contains NO game files: you need your own copy of the game.

INSTALL
-------
1. Extract the zip to a new folder, not inside the game's folder. You get a "Larp" folder.
2. Coming from a LarpCity folder: run update-from-old-folder.cmd, pick the old folder and choose
   Copy. Your saves, settings and shader cache come over; the old folder keeps working.
   New install: run configure.cmd and pick the game's folder (the one with the game's .exe).
3. NVIDIA cards, once: from an Administrator PowerShell in Larp\bin, run
       .\larp.exe nv-profile --mb 2048
4. Play: series-x.cmd, or series-s.cmd for cards with 6-12 GB of video memory.
   Without a shader cache, the first start builds it: 30-60 minutes, once.
   After an update, the first start redoes a short warm-up at the menu.

GOING BACK
----------
Start your old LarpCity folder again. With Copy, nothing in it was changed.

OPTIONS
-------
options.ini: frame rate (30, 40, 60, 120, 240 or unlimited) and texture budget.
Everything else: F10 in the game.

MORE
----
What changed and where it came from: CHANGELOG.md. Highlights and performance: RELEASE_NOTES.md.
Credits: README.md. Source: https://github.com/popstarwithp/popstar/tree/{COMMIT}
Licence: GPL-3.0-or-later (LICENSE.txt). libdeflate: MIT (third-party\libdeflate-COPYING.txt).
