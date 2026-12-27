# Changelog

Each release is a `## <version>` section below: the release workflow publishes that section as the release notes
(see *Releasing* in the README).

## 3.4.0 - 2026-12-27

### Added
- **`--compress-bsp` is built in.** It no longer needs `bspzipplusplus.exe` and works on Linux too. It writes the layout of
  `bspzip -repack -compress` (lumps, game lump, files of the pakfile), on several threads (`--threads`) and with a real progress, in the console and
  in the interface. Every block is decompressed and compared before it is kept, and the sounds embedded in the BSP stay uncompressed, because the
  engine sometimes plays ADPCM waves badly from a compressed pakfile.
- **Checks of the compiled map.** The summary and the reports say when the BSP has no lighting and when its cubemaps were never built.
- **Repair of renamed maps.** The game looks for the cubemaps of a map under its current name, so a BSP renamed after `buildcubemaps` can lose its
  reflections. An extraction now copies them under the new name in the BSP of the output, and says so; the source BSP is left as it is.
- The `gmpublish` command that updates an addon already on the workshop is printed next to the one that creates it.
- The summary suggests compressing a BSP of 8 MB or more that is not compressed.

### Changed
- The *watch* entry of the menu does not compress the BSP, even when the saved defaults ask for it: it would add to every compile. `--watch --compress-bsp` still does.

### Fixed
- Linux: the publishing command names `gmpublish_linux`, the tool Garry's Mod ships there, instead of `gmpublish.exe`.
- Adding files to a BSP whose embedded files are not at the end of the file no longer leaves the old copy of them inside it (42 MB wasted on one map).
- `--incremental`: a BSP left uncompressed because no `bspzip` was found is compressed at the next run, instead of being kept as it was.

## 3.3.1 - 2026-12-25

### Fixed
- `--help` lists `--gma-from <folder>`, which only the README mentioned.

## 3.3.0 - 2026-12-23

### Changed
- Graphical interface, redesigned. The accent is the green of the logo (it was an orange unrelated to it) and the logo is in the header. The four
  actions are tiles; the eight options, which the actions already set, are folded under *Options*. A panel stays in view next to the form and says what
  *Start* will do (map, action, options, output folder), then shows the run, then its result: files, size, missing files and warnings, with the log
  folded below the form. The result gives way to the summary as soon as the form changes. The workshop tags are buttons (the list is closed, 2 at most),
  and the recent maps and the file browser tell a VMF from a BSP.

## 3.2.0 - 2026-12-23

### Added
- Graphical interface: the page shows the real progress of the copy, of the texture optimisation and of the `.gma` build (it used to show
  the copy only), has `FR` / `EN` buttons, tells when a newer version exists (same single update check as the console, off with
  `--no-check-updates`), and asks before quitting while a run is in progress.

### Fixed
- Graphical interface: a `config.json` that cannot be read is kept as a copy before the interface saves over it, as the console does (a stray comma
  was enough to lose the recent maps, the workshop details and the game folder at the next language switch or run).
- Graphical interface: the title, description and icon of one map no longer follow the page to the next map, and the workshop fields are ignored
  unless a `.gma` is built (a left-over icon path made a plain extraction fail without any visible field to correct).
- `--gui` next to `--help`, a missing value, two maps or any other option now goes to the console, which answers it, instead of opening the interface.
- The address opened by the interface no longer carries the token (a process list showed it to every user of the machine): it carries a one-time code.
  A request must now arrive complete within 5 seconds and at most 256 are served at once. A panic in a run says what it was.
- Windows: the console window of a double-click stays until the page has opened (it used to close first, hiding the address if the browser could not
  start); "Browse" from a file at the root of a drive lists that drive. The start button is disabled at once and the language switch keeps what was typed.

## 3.1.2 - 2026-12-22

- chore(deps): Bump sha2 from 0.10.9 to 0.11.3 in /rust
- chore(ci): bump actions/checkout from 4.4.0 to 7.0.1

## 3.1.1 - 2026-12-16

- GUI: calmer design, labels cleaned of the console's emoji

## 3.1.0 - 2026-12-16

### Added
- **Graphical interface.** `mapscraper --gui` opens it in the browser: map (recent ones, file browser), action, options, workshop details,
  game and output folders, live log, buttons for the report and the output folder. It runs the code of the console, so the results and
  the remembered settings are the same. A double-click on the exe under Windows opens it (the console window closes), and so do the
  shortcuts and the *Launch MapScraper* step of the installer. Started with an argument or from a terminal, the program stays a console tool.

### Fixed
- An analysis (`--dry-run`) with an `--out` folder that does not exist yet failed with "No such file or directory" when writing the reports.

## 3.0.0 - 2026-12-15

### Changed
- **Rewritten in Rust.** Same options, same messages, same files out (extracted tree, `.gma`, reports and `--json` are byte-for-byte the same as 2.7.0).
  A full run (analyse, copy, optimise textures, `.gma`) of a 14,000-file map takes about a quarter of the time, texture optimisation
  and LZMA decoding are 4 to 5 times faster, and the program no longer needs Node to be built or run. Releases are smaller and start faster.
- The workshop index cache is rebuilt once after the update (its file name changed).

### Added
- `--gma-from <dir>`: packs an output folder as it is, so a file replaced after the extraction is the one that goes into the `.gma`.
- **Windows installer.** Releases carry `MapScraper-Setup.exe` (Inno Setup, English / French, no administrator rights): Start menu entry,
  optional Desktop shortcut and Explorer right-click entry, uninstall from *Installed apps*. Settings and cache are kept on uninstall.

## 2.7.0 - 2026-11-22

### Added
- **Publication details.** The "Prepare the publication" menu entry (and any interactive run that builds a `.gma`) asks for
  title, description, tags and icon, and remembers them per map in `config.json`. New `--description` and `--icon`
  (a 512x512 JPEG, checked at start; its path is used in the printed `gmpublish` command).
- **Workshop duplicates.** The summary and both reports list the installed workshop items that already hold files the addon
  ships (same path, same size) and suggest `--exclude-workshop <id>` with the size it would save. Required items now show
  the size they stand for instead of nothing.
- **Size limit.** A `.gma` above the workshop limit (around 4 GB, Garry's Mod wiki) is flagged, with advice to make it smaller
  (`--optimize-textures`, `--compress-bsp`, `--exclude-workshop`): the wiki asks not to upload multi-part addons.
- **For scripts.** `--strict` (exit code 2 when files are missing or a warning was raised) and `--json <file>` (the full result).
- **Menus.** The Settings menu edits every default. After an analysis the tool offers to extract right away. The map list also
  proposes the newest compiled maps of the game folder, so a map that only exists as a `.bsp` is one choice away.
- The output folder is printed before anything is written. `--no-check-updates` / `checkUpdates` switch the version check off.
- `--watch` prints only what changed between two compiles: files that just became missing and files found again.
- A rewritten README with a logo and screenshots (`assets/`), grouped options and a security and privacy section.
- **A Linux version.** Releases now carry `mapscraper-linux-x64.tar.gz` next to `MapScraper.exe`, each with its SHA-256. On Linux the
  settings live in `~/.config/MapScraper` and the workshop cache in `~/.cache/MapScraper` (`XDG_CONFIG_HOME` / `XDG_CACHE_HOME`
  honoured); the Explorer menu and `--compress-bsp` (a Windows tool) stay Windows-only. An analysis made by the Linux binary gives the
  same result as the Windows one.
- **Automatic releases and versions.** CI: the tests run on Windows and Linux for every push to `main` and every pull request. A push
  that changes the program is released by itself: the version follows the commit messages (`feat:` minor, `type!:` or `BREAKING CHANGE:`
  major, otherwise patch), the changelog section and the release commit are made by the workflow, both binaries are started once as a
  smoke test, and the release is published with the notes. No tag to push. "Run workflow" releases by hand with a chosen bump.
  Rules: *Releasing* in the README.

### Changed
- A second `.vmf` (or `.bsp`) given on the command line, or dropped on the exe, is an error instead of silently replacing the first.
- The update check and its link follow the releases of this repository (they pointed to the upstream project).
- Running from source needs Node 22 or later (`engines`): it is the version the tests, the CI and the binaries use.

### Fixed
- An unreadable `config.json` is no longer overwritten without a word: it is kept as `config.json.broken-<time>` and the
  tool says so. A config that is valid JSON but not an object (`null`, `[]`) no longer crashes the start.
- Output files and the BSP are written under a temporary name and renamed once complete: an interrupted run can no longer
  leave a truncated file that a later `--incremental` run keeps. A full disk stops every copy worker. The `.gma` is written
  the same way.
- BSP packing and compression and `.gma` writing no longer block the event loop: the status line keeps moving.
- Unknown `--flags` and value options without a value are errors; `--opt=value` is accepted. `--watch` is refused together with `--gma`.
- Material and model names with spaces, accents or `#` are extracted; names Windows forbids are reported instead of dropped.
- The update check runs in the background and its notice comes at the end.
- Answers piped in advance are still served after the input has ended: after a long analysis the next question used to die
  with `ERR_USE_AFTER_CLOSE` (for instance the "extract this map now?" offer in a scripted run).
- `"tags": "fun"` (a string) in a hand-edited `config.json` no longer crashes the start; a JPEG icon made of endless tiny segments
  is refused instead of being read to its end; `--json` creates the folder of its file instead of failing after the run.

### Performance
- File lookup walks one cached listing per folder level instead of listing the target folder in each of 100+ search paths
  (about 99,000 failing `readdir` calls less): 5 to 9 times faster on real maps.
- The texture optimiser and the `.gma` writer open files through a small parallel prefetch: a full extraction went from 20.5 s to 9.1 s.

### Security
- `reg.exe` and `explorer.exe` are started by absolute path (Windows looks in the current folder first, which is the map's
  folder when started from the Explorer).
- Soundscape, effect and instance names no longer reach the console and the reports with terminal escape sequences.
- The asset-path patterns are bounded (80 KB of path characters took 6.6 s). Decompression is capped at 512 MiB. A damaged BSP
  pakfile entry is skipped and reported instead of aborting the analysis.
- The release workflow no longer leaves its token in `.git/config` while `npm ci` runs, and builds the shipped exe without a cache.
  Its actions are pinned to a commit, and Dependabot proposes the updates every week.
- The HTML report carries a Content-Security-Policy: only its own script (matched by its SHA-256) can run, and it can neither load
  nor submit anything. A test recomputes the hash and checks that nothing in the page needs more than the policy allows.

## 2.6.0

First version of this changelog: see the git history before 2.7.0.
